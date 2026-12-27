use crate::{
    App,
    audio::voice::{Block, Capture, Playback},
    wire::{Local, display_name},
};
use eframe::egui::{Context, Key};
use std::time::{Duration, Instant};
use zvonilka_net::Internet;

pub struct Member {
    pub id: u32,
    pub name: String,
    pub route: String,
    pub symbol: &'static str,
    pub me: bool,
    pub muted: bool,
    pub level: f32,
    pub bars: [f32; 5],
    pub volume: i32,
}
impl Member {
    fn new(name: &str, me: bool, owner: bool) -> Self {
        Self {
            id: 0,
            name: display_name(name),
            route: if owner {
                "Создатель"
            } else {
                "Напрямую · UDP"
            }
            .into(),
            symbol: if owner { "" } else { "direct" },
            me,
            muted: true,
            level: 0.,
            bars: [0.; 5],
            volume: 100,
        }
    }
    fn signal(&mut self, bytes: &Block) {
        for (bar, chunk) in self
            .bars
            .iter_mut()
            .zip(bytes.chunks_exact(zvonilka_net::SIZE / 5))
        {
            *bar = chunk
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| (i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.).abs())
                .fold(0f32, f32::max)
                .sqrt();
        }
        self.level = self.bars.iter().copied().fold(0f32, f32::max).powi(2);
    }
}
pub struct Room {
    pub start: Instant,
    pub owner: String,
    pub members: Vec<Member>,
    pub mute: bool,
    pub deaf: bool,
    pub talking: bool,
    pub spectrum: crate::spectrum::Spectrum,
    pub demo: bool,
    pub net: Option<Internet>,
    local: Option<Local>,
    mic: Option<Capture>,
    speaker: Option<Playback>,
    device_names: (String, String, bool, bool),
    last_output: Instant,
    play_error: bool,
}
impl Room {
    pub fn saved<'a>(
        &self,
        s: &'a zvonilka_net::account::Snapshot,
    ) -> Option<&'a zvonilka_net::account::SavedRoom> {
        let id = self.net.as_ref()?.saved_id.as_ref()?;
        s.rooms.iter().find(|r| &r.id == id)
    }
    pub fn title(&self, s: &zvonilka_net::account::Snapshot) -> String {
        self.saved(s)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| format!("{} Room", self.owner))
    }
    fn new(owner: String, members: Vec<Member>, local: Option<Local>) -> Self {
        Self {
            start: Instant::now(),
            owner,
            members,
            mute: local.is_some(),
            deaf: false,
            talking: false,
            spectrum: Default::default(),
            demo: local.is_none(),
            mic: None,
            speaker: None,
            net: None,
            local,
            device_names: Default::default(),
            last_output: Instant::now(),
            play_error: false,
        }
    }
    pub fn example() -> Self {
        let mut members = vec![];
        for (i, (name, symbol, route, level)) in [
            ("MandrewDD", "", "Создатель", 0.63),
            ("valamannn", "direct", "Напрямую · ICE UDP", 1.),
            ("loading...", "peer", "Через вас", 0.),
            ("Ноу нейм", "cloud", "TURN · TLS", 0.57),
            ("Raven", "ws", "WebSocket", 0.),
            ("Александр", "direct", "Напрямую · TCP", 0.),
        ]
        .into_iter()
        .enumerate()
        {
            let mut m = Member::new(name, i == 1, i == 0);
            m.route = route.into();
            m.symbol = symbol;
            m.level = level;
            m.muted = i == 4;
            m.bars = if i == 1 {
                [0.54, 0.79, 1., 0.91, 0.6]
            } else {
                [0.77, 0.56, 0.4, 0.27, 0.16]
            };
            members.push(m);
        }
        Self::new("MandrewDD".into(), members, None)
    }
}

pub fn check() -> String {
    let ok = (|| {
        let a = std::net::UdpSocket::bind("127.0.0.1:0").ok()?;
        a.set_read_timeout(Some(Duration::from_millis(100))).ok()?;
        a.send_to(b"zv", a.local_addr().ok()?).ok()?;
        let mut data = [0; 2];
        let (n, _) = a.recv_from(&mut data).ok()?;
        (n == 2 && &data == b"zv").then_some(())
    })();
    if ok.is_some() {
        "UDP на этом ПК работает"
    } else {
        "Нет ответа UDP на этом ПК"
    }
    .into()
}

fn held(ctx: &Context, key: &str) -> bool {
    #[cfg(windows)]
    {
        let code = match key {
            "Ё" => 192,
            "Пробел" => 32,
            _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
                key.as_bytes()[0].to_ascii_uppercase() as i32
            }
            _ => 0,
        };
        // Query only the configured push-to-talk key. No keyboard hook.
        if code != 0 {
            return unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(code)
            } < 0;
        }
    }
    let k = match key {
        "Ё" => Some(Key::Backtick),
        "Пробел" => Some(Key::Space),
        _ => Key::from_name(key),
    };
    k.is_some_and(|v| ctx.input(|i| i.key_down(v)))
}

impl App {
    pub(crate) fn online(&mut self, invite: Option<&str>) {
        let name = zvonilka_net::display_name(&self.prefs.name);
        match Internet::start_with_mode(invite, &name, self.prefs.connection) {
            Ok(net) => {
                self.account.selection = None;
                net.journal.share(self.prefs.analytics);
                let host = net.host;
                let mut me = Member::new(&name, true, host);
                if !host {
                    me.route.clear();
                    me.symbol = "";
                }
                let mut room = Room::new(if host { name } else { "…".into() }, vec![me], None);
                room.demo = false;
                room.mute = true;
                room.net = Some(net);
                self.room = Some(room);
                self.notice = None;
                if host {
                    self.copy_invite();
                }
            }
            Err(msg) => self.message(msg),
        }
    }
    pub fn host(&mut self) {
        if self.demo {
            self.room = Some(Room::example());
            return;
        }
        if self.prefs.internet {
            return self.online(None);
        }
        match Local::new(None) {
            Ok(local) => {
                let name = display_name(&self.prefs.name);
                self.room = Some(Room::new(
                    name.clone(),
                    vec![Member::new(&name, true, true)],
                    Some(local),
                ));
                self.copy_invite();
            }
            Err(msg) => self.message(msg),
        }
    }
    pub fn join(&mut self) {
        if self.demo {
            self.room = Some(Room::example());
            return;
        }
        let Ok(link) = arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) else {
            self.message("Скопируйте ссылку на комнату");
            return;
        };
        if link.trim().starts_with("zvonilka://room/") {
            if self.account.signed() {
                self.account
                    .send(serde_json::json!({"action":"room_join","link":link.trim()}));
            } else {
                self.message("Для постоянной комнаты войдите в аккаунт");
            }
            return;
        }
        if self.prefs.internet {
            return self.online(Some(&link));
        }
        match Local::new(Some(&link)) {
            Ok(local) => {
                self.room = Some(Room::new(
                    "…".into(),
                    vec![Member::new(&self.prefs.name, true, false)],
                    Some(local),
                ));
                self.message("Подключение…");
            }
            Err(msg) => self.message(msg),
        }
    }
    pub fn copy_invite(&mut self) {
        let Some(link) = self.room.as_ref().and_then(|r| {
            if let Some(s) = r.saved(&self.account.data) {
                return Some(&s.link);
            }
            r.net
                .as_ref()
                .map(|n| &n.link)
                .or_else(|| r.local.as_ref().map(|l| &l.link))
        }) else {
            self.message("Демонстрационная комната");
            return;
        };
        let success = arboard::Clipboard::new()
            .and_then(|mut cb| cb.set_text(link.clone()))
            .is_ok();
        self.message(if success {
            "Ссылка скопирована"
        } else {
            "Буфер обмена занят"
        });
    }
    pub fn tick_room(&mut self, ctx: &Context) {
        let Some(room) = &mut self.room else {
            return;
        };
        let radio = self.prefs.radio;
        room.talking =
            !room.mute && (!radio || (!self.editing_key && held(ctx, &self.prefs.hotkey)));
        let now = ctx.input(|i| i.time);
        if room.demo {
            if !room.mute {
                room.spectrum.feed(
                    crate::spectrum::Levels::demo(if self.shot == 4 { 0.5 } else { now as f32 }),
                    now,
                    !room.talking,
                );
            }
            if let Some(me) = room.members.iter_mut().find(|m| m.me) {
                me.muted = room.mute;
                me.level = if room.talking { 0.6 } else { 0. };
            }
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        };
        if let Some(net) = &room.net {
            let state = net.status();
            if state.ended {
                self.room = None;
                self.message(state.reason);
                return;
            }
            if let Some(r) = room.saved(&self.account.data) {
                if let Some(me) = room.members.iter_mut().find(|m| m.me) {
                    me.route = match (net.is_host(), r.owner == self.account.data.me) {
                        (true, true) => "Владелец · Хост комнаты",
                        (true, false) => "Хост комнаты",
                        (false, true) => "Владелец",
                        _ => "",
                    }
                    .into();
                }
            }
            let ps = net.participants();
            if ps.is_empty() && room.members.len() > 1 {
                room.mute = true;
                room.talking = false;
            } else if !ps.is_empty() && room.members.len() == 1 {
                self.notice = None;
            }
            room.members
                .retain(|m| m.me || ps.iter().any(|p| p.id == m.id));
            for p in ps {
                let idx = room
                    .members
                    .iter()
                    .position(|m| m.id == p.id)
                    .unwrap_or_else(|| {
                        let mut m = Member::new(&p.name, false, p.owner);
                        m.id = p.id;
                        m.volume = p.volume as i32;
                        let idx = if p.owner {
                            room.owner = p.name.clone();
                            0
                        } else {
                            room.members.len()
                        };
                        room.members.insert(idx, m);
                        idx
                    });
                let peer = &mut room.members[idx];
                peer.muted = p.muted;
                peer.route = if net.saved_id.is_some() && p.owner {
                    format!("Хост комнаты · {}", p.state.label())
                } else {
                    p.state.label().into()
                };
                peer.symbol = match p.state.path {
                    Some(zvonilka_core::Path::Direct | zvonilka_core::Path::Iroh) => "direct",
                    Some(zvonilka_core::Path::Turn) => "cloud",
                    Some(zvonilka_core::Path::WebSocket) => "ws",
                    _ => "",
                };
                if peer.volume != p.volume as i32 {
                    net.set_volume(p.id, peer.volume as u32);
                }
                peer.bars = p.bars;
                peer.level = if p.muted {
                    0.
                } else {
                    p.bars.into_iter().fold(0f32, f32::max).powi(2)
                };
            }
        }
        let names = (
            self.prefs.input.clone(),
            self.prefs.output.clone(),
            self.prefs.filters,
            self.prefs.gain,
        );
        if names != room.device_names {
            room.mic = None;
            room.speaker = None;
            room.play_error = false;
            room.device_names = names;
        }
        let mut problem = None;
        let connected = room.members.len() > 1;
        if !connected || room.mute {
            room.mic = None;
        } else if room.mic.is_none() {
            room.mic = Capture::new(
                &self.prefs.input,
                self.prefs.filters,
                self.prefs.gain,
                room.net.as_ref().map(Internet::input),
            );
            if room.mic.is_none() {
                room.mute = true;
                room.talking = false;
                problem = Some("Микрофон недоступен");
            }
        }
        if room.mute || !connected {
            room.spectrum = Default::default();
        }
        if let Some(mic) = &room.mic {
            while let Ok(levels) = mic.preview.try_recv() {
                room.spectrum.feed(levels, now, !room.talking)
            }
            mic.enabled
                .store(room.talking, std::sync::atomic::Ordering::Release);
        }
        if !connected || room.deaf {
            room.speaker = None;
            room.play_error = false;
        } else if room.speaker.is_none() && !room.play_error {
            room.speaker =
                Playback::new(&self.prefs.output, room.net.as_ref().map(Internet::output));
            if room.speaker.is_none() {
                room.play_error = true;
                problem = Some("Выход звука недоступен");
            }
        }
        if let Some(net) = &room.net {
            net.set_microphone(room.mute || !connected, !room.talking);
            let me = room.members.iter_mut().find(|m| m.me).unwrap();
            me.muted = room.mute;
            if !room.talking {
                me.level = 0.;
                me.bars = [0.; 5]
            }
            if let Some(mic) = &room.mic {
                while let Ok(block) = mic.frames.try_recv() {
                    if room.talking {
                        me.signal(&block);
                    }
                }
            }
            if connected && room.speaker.is_none() {
                let out = net.output();
                while out.pop().is_some() {}
            }
            ctx.request_repaint_after(Duration::from_millis(if connected { 16 } else { 100 }));
            if let Some(msg) = problem {
                self.message(msg);
            }
            return;
        }
        let Some(local) = &mut room.local else { return };
        let mine = usize::from(!local.host && connected);
        let me = &mut room.members[mine];
        me.muted = room.mute;
        if !room.talking {
            me.level = 0.;
            me.bars = [0.; 5]
        }
        if let Some(mic) = &room.mic {
            while let Ok(block) = mic.frames.try_recv() {
                if room.talking {
                    me.signal(&block);
                    local.send(&block);
                }
            }
        }
        let name = me.name.clone();
        let other = usize::from(local.host);
        local.update(&name, room.mute, |bytes| {
            let Ok(data) = Block::try_from(bytes) else {
                return;
            };
            if !connected {
                return;
            }
            let peer = &mut room.members[other];
            peer.signal(&data);
            room.last_output = Instant::now();
            if let Some(play) = &room.speaker {
                let _ = play.frames.try_send((data, peer.volume as f32 / 100.));
            }
        });
        if local.closed {
            self.room = None;
            self.message("Комната закрыта или недоступна");
            return;
        }
        if let Some((peer, muted)) = &local.remote {
            if !connected {
                room.members
                    .insert(other, Member::new(peer, false, !local.host));
                room.owner = room.members[0].name.clone();
                self.notice = None;
            }
            let m = &mut room.members[other];
            m.muted = *muted;
            if room.last_output.elapsed() > Duration::from_millis(250) {
                m.level = 0.;
            }
        } else if connected {
            room.members.retain(|m| m.me);
            room.mute = true;
            room.mic = None;
            room.speaker = None;
        }
        ctx.request_repaint_after(Duration::from_millis(if connected { 12 } else { 70 }));
        if let Some(msg) = problem {
            self.message(msg);
        }
    }
}
