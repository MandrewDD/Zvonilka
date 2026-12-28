use crate::{Preferences, paint::*};
use eframe::egui::*;
use std::{
    io,
    path::PathBuf,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use zvonilka_net::account::{Reply, Request};

fn path() -> io::Result<PathBuf> {
    Preferences::path()
        .map(|p| p.with_file_name("session.dat"))
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}
#[cfg(windows)]
pub(super) fn protect(data: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads the input and allocates its own output using LocalAlloc.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
#[cfg(not(windows))]
pub(super) fn protect(_: &[u8], _: bool) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}
fn store(token: &str) -> io::Result<()> {
    let p = path()?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(p, protect(token.as_bytes(), true)?)
}
fn read() -> Option<String> {
    let bytes = std::fs::read(path().ok()?).ok()?;
    let token = String::from_utf8(protect(&bytes, false).ok()?).ok()?;
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}
fn clear() -> io::Result<()> {
    match std::fs::remove_file(path()?) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub data: zvonilka_net::account::Snapshot,
    pub remove: Option<zvonilka_net::account::Person>,
    pub menu: Option<zvonilka_net::account::Person>,
    started: bool,
    pub next: Option<Instant>,
    pub chats: crate::chat::Chats,
    pub picker: crate::pictures::Picker,
    pub queued: Option<serde_json::Value>,
    last_room: String,
    saved_menu: Option<String>,
    room_edit: String,
    room_confirm: bool,
    last_live: String,
    live_failed: Option<String>,
    last_slot: Vec<u32>,
    last_invite: String,
    pub alert: Option<Instant>,
    pub joined: Option<String>,
    pub message: Option<String>,
    pub selection: Option<String>,
    pub expanded: bool,
    sync_action: bool,
    renew_until: Option<Instant>,
    nickname: String,
    stale: Option<Instant>,
    email: String,
    code: String,
    challenge: String,
    token: Option<String>,
    busy: Option<JoinHandle<Reply>>,
    note: String,
    retry: Option<Instant>,
}
impl Panel {
    pub fn show(&mut self) {
        self.open = true;
        self.nickname = self.data.name.clone();
        if self.busy.is_some() {
            return;
        }
        self.note.clear();
        if self.token.is_none() {
            self.token = read();
        }
        if let Some(token) = self.token.clone() {
            self.request(Request::Me { token });
        }
    }
    fn request(&mut self, req: Request) {
        self.note = "Подождите…".into();
        self.busy = Some(std::thread::spawn(move || req.run()));
    }
    pub fn poll(&mut self, ctx: &Context, prefs: &Preferences) {
        if self.queued.is_none()
            && let Some((peer, result)) = self.picker.poll(ctx)
        {
            match result {
                Ok(Some(value)) => {
                    if let Some(id) = peer {
                        if let Some(old) = self.chats.photos.insert(id, value) {
                            zvonilka_net::photo::remove(&old)
                        }
                    } else {
                        self.send(json!({"action":"avatar","avatar":value}));
                        self.note = "Обновляем аватарку…".into();
                    }
                }
                Err(e) => {
                    self.note = e.into();
                    self.message = Some(e.into());
                    self.chats.error = Some(e.into())
                }
                _ => {}
            }
        }
        let Some(job) = self.busy.as_ref() else {
            return;
        };
        if !job.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Ok(reply) = self.busy.take().unwrap().join() else {
            self.note = "Не удалось выполнить запрос".into();
            return;
        };
        let action = std::mem::take(&mut self.sync_action);
        match reply {
            Reply::Synced { mut data } => {
                if data.more_avatars {
                    self.next = None;
                }
                self.note.clear();
                self.joined = data.joined.take();
                if !data.live_error.is_empty() {
                    self.live_failed = Some(data.live_error.clone());
                }
                match self.chats.sync(&data.me, &data.chat) {
                    Ok(true) => self.next = None,
                    Ok(false) => {}
                    Err(_) => self.chats.error = Some("Не удалось открыть историю чата".into()),
                }
                data.chat = serde_json::Value::Null;
                self.stale = Some(Instant::now() + Duration::from_secs(27));
                if !data.invites.is_empty() {
                    self.next = self
                        .next
                        .map(|t| t.min(Instant::now() + Duration::from_secs(10)));
                }
                self.data = data;
                if let Some(invite) = self
                    .data
                    .invites
                    .iter()
                    .find(|v| prefs.notify_invites && !prefs.quiet.contains(&v.sender))
                {
                    if invite.id != self.last_invite {
                        self.last_invite = invite.id.clone();
                        self.alert = Some(Instant::now() + Duration::from_secs(9));
                        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                            eframe::egui::UserAttentionType::Informational,
                        ));
                    }
                } else {
                    self.alert = None;
                }
                if action && self.joined.is_none() {
                    self.message = Some("Готово".into());
                }
            }
            Reply::Sent { challenge } => {
                self.challenge = challenge;
                self.code.clear();
                self.retry = Some(Instant::now() + Duration::from_secs(60));
                self.note = "Код отправлен. Он действует 5 минут".into();
            }
            Reply::SignedIn { token, .. } => {
                self.email.clear();
                self.code.clear();
                self.challenge.clear();
                self.note = if store(&token).is_ok() {
                    "Вы вошли в аккаунт"
                } else {
                    "Не удалось запомнить это устройство"
                }
                .into();
                self.token = Some(token);
                self.open = false;
                self.next = None;
                self.message = Some(self.note.clone());
            }
            Reply::Active { .. } => self.note = "Вы вошли в аккаунт".into(),
            Reply::SignedOut => {
                zvonilka_net::events::stop();
                self.token = None;
                self.data = Default::default();
                self.chats = Default::default();
                self.picker = Default::default();
                self.queued = None;
                self.menu = None;
                self.remove = None;
                self.alert = None;
                self.selection = None;
                self.open = false;
                self.note = if clear().is_ok() {
                    "Вы вышли из аккаунта"
                } else {
                    "Не удалось удалить локальные данные"
                }
                .into();
            }
            Reply::Error { message } => {
                if action {
                    self.message = Some(message.clone());
                }
                self.next = Some(Instant::now() + Duration::from_secs(10));
                self.note = message;
            }
        }
    }
    pub fn ui(&mut self, ui: &mut Ui, r: Rect) {
        let (x, w) = (r.left(), r.width());
        let y = r.top() + ((r.height() - 280.) / 2.).max(0.);
        text(ui, pos2(x, y + 15.), "Аккаунт", TITLE, true, INK);
        let busy = self.busy.is_some();
        if let Some(token) = self.token.clone() {
            ui.put(
                rect(x, y + 48., w - 128., CONTROL),
                TextEdit::singleline(&mut self.nickname)
                    .char_limit(24)
                    .hint_text("Ник"),
            );
            if label_button(
                ui,
                rect(x + w - 120., y + 48., 120., CONTROL),
                "Сохранить",
                "",
                PANEL,
                14.,
            )
            .clicked()
                && !busy
            {
                self.send(json!({"action":"rename","name":self.nickname}));
                self.open = false;
            }
            let current = self.data.avatars.get(&self.data.me);
            crate::pictures::avatar(ui, current, 0, x, y + 130., 44.);
            if label_button(
                ui,
                rect(x + 56., y + 108., w - 112., 44.),
                if current.is_some() {
                    "Изменить аватарку"
                } else {
                    "Выбрать аватарку"
                },
                "",
                PANEL,
                BODY,
            )
            .clicked()
                && !busy
            {
                self.picker.start(None, ui.ctx());
            }
            if current.is_some() {
                let clear = rect(x + w - 44., y + 108., 44., 44.);
                icon(ui, "close", clear.center(), 14., DIM);
                if hit(ui, "remove-avatar", clear)
                    .on_hover_text("Удалить аватарку")
                    .clicked()
                    && !busy
                {
                    self.send(json!({"action":"avatar","avatar":""}));
                }
            }
            if label_button(
                ui,
                rect(x, y + 168., w, LARGE),
                "Выйти на этом устройстве",
                "",
                PANEL,
                SUBTITLE,
            )
            .clicked()
                && !busy
            {
                self.request(Request::Logout { token });
            }
        } else {
            let sent = !self.challenge.is_empty();
            text(
                ui,
                pos2(x, y + 49.),
                if sent {
                    "Код из письма"
                } else {
                    "Почта для входа или регистрации"
                },
                14.,
                false,
                DIM,
            );
            let area = rect(x, y + 64., w, LARGE);
            fill(ui, area, PANEL);
            let field = if sent {
                &mut self.code
            } else {
                &mut self.email
            };
            let response = ui.put(
                area.shrink2(vec2(M, S)),
                TextEdit::singleline(field)
                    .interactive(!busy)
                    .font(font(BODY, false))
                    .text_color(INK)
                    .frame(false)
                    .vertical_align(Align::Center)
                    .char_limit(if sent { 6 } else { 254 })
                    .desired_width(w - L),
            );
            if (label_button(
                ui,
                rect(x, y + 120., w, LARGE),
                if sent {
                    "Войти"
                } else {
                    "Получить код"
                },
                "",
                PANEL,
                SUBTITLE,
            )
            .clicked()
                || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
                && !busy
            {
                if sent {
                    let code = std::mem::take(&mut self.code);
                    self.request(Request::Verify {
                        challenge: self.challenge.clone(),
                        code,
                    });
                } else if self.retry.is_some_and(|t| t > Instant::now()) {
                    self.note = "Подождите минуту перед повтором".into();
                } else {
                    self.request(Request::Code {
                        email: self.email.trim().into(),
                    });
                }
            }
            if sent
                && label_button(
                    ui,
                    rect(x, y + 176., w, COMPACT),
                    "Изменить почту или запросить код ещё раз",
                    "",
                    Color32::TRANSPARENT,
                    SMALL,
                )
                .clicked()
                && !busy
            {
                self.challenge.clear();
                self.note.clear();
                self.code.clear();
            }
        }
        limited(ui, rect(x, y + 212., w, 24.), &self.note, SMALL, false, DIM);
        if label_button(ui, rect(x, y + 240., w, CONTROL), "Назад", "", PANEL, 14.).clicked()
            || ui.input(|i| i.key_pressed(Key::Escape))
        {
            self.open = false;
            if !busy {
                self.email.clear();
                self.code.clear();
                self.challenge.clear();
            }
        }
    }
}
#[cfg(windows)]
#[test]
fn remember_session() {
    let token = b"test-session";
    let encrypted = protect(token, true).unwrap();
    assert_ne!(encrypted, token);
    assert_eq!(protect(&encrypted, false).unwrap(), token);
}

use crate::App;
use serde_json::json;
use zvonilka_net::account::{Person, room_id};
impl Panel {
    pub fn signed(&self) -> bool {
        self.token.is_some()
    }
    pub(crate) fn send(&mut self, job: serde_json::Value) {
        if self.queued.is_none() {
            self.queued = Some(job);
        }
    }
    fn answer(&mut self, id: &str, accept: bool) {
        self.alert = None;
        self.send(json!({"action":if accept{"accept"}else{"decline"},"id":id}));
    }
}
fn dialog(ctx: &Context, id: &str, content: impl FnOnce(&mut Ui)) -> bool {
    Modal::new(Id::new(id))
        .area(Modal::default_area(Id::new(id)).fade_in(false))
        .frame(Frame::NONE.fill(SIDE).inner_margin(L))
        .show(ctx, |ui| {
            ui.set_width(288.);
            ui.spacing_mut().item_spacing = Vec2::splat(M);
            ui.spacing_mut().interact_size.y = CONTROL;
            ui.with_layout(Layout::top_down_justified(Align::Min), content);
        })
        .should_close()
}
fn line_area(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}
fn section(ui: &mut Ui, title: &str, primary: bool) {
    ui.add_space(if primary { L } else { M });
    let row = line_area(ui, L);
    text(
        ui,
        row.left_center() + vec2(M, 0.),
        title,
        SMALL,
        false,
        if primary { INK } else { DIM },
    );
    ui.add_space(S);
}
fn side_row(
    ui: &Ui,
    row: Rect,
    id: &str,
    selected: bool,
    hint: &str,
) -> (Response, Response, Rect) {
    let split = row.right() - COMPACT;
    let bounds = row.with_max_x(split);
    let name = hit(ui, ("row", id), bounds);
    let more = hit(ui, ("more", id), row.with_min_x(split)).on_hover_text(hint);
    if selected || name.hovered() || more.hovered() || name.has_focus() || more.has_focus() {
        fill(ui, row, if selected { HOVER } else { PANEL });
    }
    icon(
        ui,
        "more",
        row.right_center() - vec2(L, 0.),
        L,
        if more.hovered() { INK } else { DIM },
    );
    (name, more, bounds.shrink2(vec2(M, 0.)))
}

impl App {
    pub fn social_tick(&mut self, ctx: &Context) {
        if self.demo || !zvonilka_net::account::enabled() {
            return;
        }
        let a = &mut self.account;
        if !a.started {
            a.started = true;
            a.token = read();
        }
        if a.signed() && !a.data.name.is_empty() {
            self.prefs.name.clone_from(&a.data.name);
        }
        if a.signed() != a.expanded {
            a.expanded = a.signed();
            let size = if a.expanded {
                vec2(688., 592.)
            } else {
                vec2(416., 592.)
            };
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(if a.expanded {
                vec2(370., 424.)
            } else {
                vec2(370., 390.)
            }));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        if let Some(link) = a.joined.take() {
            if self.room.is_none() || link.starts_with("zvonilka://room/") {
                self.account.open = false;
                self.drawer = false;
                self.settings = false;
                #[cfg(windows)]
                self.tray.show();
                self.online(Some(&link));
            }
            return;
        }
        if let Some(msg) = a.message.take() {
            self.message(msg);
            return;
        }
        let Some(token) = a.token.clone() else {
            if self
                .room
                .as_ref()
                .and_then(|r| r.net.as_ref())
                .is_some_and(|n| n.saved_id.is_some())
            {
                self.room = None;
            }
            return;
        };
        if a.stale.is_some_and(|t| t < Instant::now()) {
            a.data.invites.clear();
            a.data.people.clear();
            a.alert = None;
        }
        if let Some(n) = self.room.as_mut().and_then(|r| r.net.as_mut())
            && let Some(id) = &n.saved_id
            && let Some(s) = a.data.rooms.iter().find(|r| &r.id == id)
            && n.link != s.link
        {
            n.link.clone_from(&s.link);
        }
        let net = self.room.as_ref().and_then(|r| r.net.as_ref());
        let live = net.and_then(|n| n.presence());
        let live_key = net
            .filter(|n| n.saved_id.is_some())
            .map(|n| n.public_key.clone())
            .unwrap_or_default();
        if let Some(n) = net
            && let Some(id) = &n.saved_id
        {
            if a.live_failed.take().as_ref() == Some(id) {
                self.room = None;
                self.message("Комната заполнена или доступ закрыт");
                return;
            }
            if let Some(saved) = a.data.rooms.iter().find(|r| r.id == *id) {
                n.update_directory(saved);
            }
        }
        let room = net
            .filter(|n| n.host || n.saved_id.is_some())
            .map(|n| room_id(&n.link))
            .unwrap_or_default();
        let slots: Vec<_> = net
            .map(|n| {
                n.participants()
                    .iter()
                    .filter(|p| p.state.path.is_some())
                    .map(|p| p.id)
                    .collect()
            })
            .unwrap_or_default();
        ctx.request_repaint_after(Duration::from_millis(450));
        if a.last_slot != slots || a.last_room != room {
            a.data.people.clear();
        }
        if a.busy.is_some() {
            return;
        }
        if zvonilka_net::events::changed() {
            a.next = None;
        }
        if a.queued.is_none()
            && a.last_room == room
            && a.last_live == live_key
            && a.last_slot == slots
            && a.next.is_some_and(|t| t > Instant::now())
        {
            return;
        }
        a.sync_action = a.queued.is_some();
        let mut data = a.queued.take().unwrap_or_else(|| json!({}));
        if data["action"] == "invite" {
            let Some(net) = net.filter(|n| n.host || n.saved_id.is_some()) else {
                return;
            };
            data["link"] = json!(net.link);
            a.renew_until = Some(Instant::now() + Duration::from_secs(120));
        }
        if data["name"].is_null() {
            data["name"] = json!(self.prefs.name);
        }
        data["pairs"] = json!(net.map(|n| n.encounters()).unwrap_or_default());
        data["room"] = json!(room);
        data["directory"] = json!(true);
        data["live"] = json!(live);
        a.last_live = live_key;
        if let Some(chat) = &a.chats.state {
            data["chat"] = chat.wire();
            if let Some(key) = data["chat"]["key"].as_str() {
                zvonilka_net::events::start(&token, key);
            }
        }
        a.last_slot = slots;
        a.last_room = room;
        let recent = a.chats.state.as_ref().is_some_and(|c| c.recent());
        let busy = !a.last_slot.is_empty()
            || !a.data.invites.is_empty()
            || !a.last_room.is_empty() && a.renew_until.is_some_and(|d| d > Instant::now());
        let mut secs = zvonilka_net::events::interval(recent, busy, zvonilka_net::events::online());
        if a.chats.state.as_ref().is_some_and(|c| c.pending()) {
            secs = secs.min(45);
        }
        a.next = Some(
            Instant::now() + Duration::from_secs(if live.is_some() { secs.min(45) } else { secs }),
        );
        a.request(Request::Sync { token, data });
    }
    pub fn call_contact(&mut self, id: String) {
        if self.room.is_none() {
            self.online(None);
        }
        if self
            .room
            .as_ref()
            .and_then(|r| r.net.as_ref())
            .is_some_and(|n| n.host || n.saved_id.is_some())
        {
            self.account.send(json!({"action":"invite","target":id}));
        } else {
            self.message("Приглашать может создатель комнаты");
        }
    }
    pub fn sidebar(&mut self, ui: &mut Ui, r: Rect) -> Rect {
        let side = r.with_max_x(r.left() + RAIL);
        fill(ui, side, SIDE);
        let a = &mut self.account;
        ui.scope_builder(UiBuilder::new().max_rect(side.shrink(M)), |ui| {
            ScrollArea::vertical()
                .id_salt("book")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let profile = line_area(ui, CONTROL);
                    let profile_resp = hit(ui, "profile", profile).on_hover_text("Профиль");
                    if profile_resp.hovered() {
                        fill(ui, profile, HOVER)
                    }
                    if profile_resp.clicked() {
                        a.show()
                    }
                    crate::pictures::avatar(
                        ui,
                        a.data.avatars.get(&a.data.me),
                        0,
                        profile.left() + M,
                        profile.center().y,
                        24.,
                    );
                    limited(
                        ui,
                        profile
                            .with_min_x(profile.left() + CONTROL)
                            .with_max_x(profile.right() - COMPACT),
                        &zvonilka_net::display_name(&self.prefs.name),
                        SUBTITLE,
                        true,
                        INK,
                    );
                    icon(ui, "down", profile.right_center() - vec2(L, 0.), L, INK);

                    if let Some(room) = &self.room {
                        section(ui, "Текущая комната", false);
                        let row = line_area(ui, COMPACT);
                        if button(ui, "current-room", row, Color32::TRANSPARENT).clicked() {
                            self.drawer = false;
                            a.selection = None
                        }
                        limited(
                            ui,
                            row.shrink2(vec2(M, 0.)),
                            &room.title(&a.data),
                            BODY,
                            false,
                            INK,
                        );
                    }
                    section(ui, "Контакты", true);
                    let mut book: Vec<_> = a
                        .data
                        .contacts
                        .iter()
                        .filter(|p| p.contact != 0)
                        .cloned()
                        .collect();
                    let n = book.len();
                    book.extend(a.chats.others(&a.data.contacts));
                    for (i, p) in book.into_iter().enumerate() {
                        if i == n {
                            section(ui, "Сообщения", false)
                        }
                        let row = line_area(ui, COMPACT);
                        let (name, more, mut bounds) = side_row(
                            ui,
                            row,
                            &p.id,
                            a.selection.as_ref() == Some(&p.id),
                            "Меню контакта",
                        );
                        let index =
                            usize::from_str_radix(p.id.get(..2).unwrap_or(""), 16).unwrap_or(1);
                        crate::pictures::avatar(
                            ui,
                            a.data.avatars.get(&p.id),
                            index,
                            row.left() + M,
                            row.center().y,
                            24.,
                        );
                        if a.chats.unread(&p.id) {
                            ui.painter()
                                .circle_filled(bounds.right_center() - vec2(M, 0.), S, INK);
                            bounds.max.x -= L;
                        }
                        limited(
                            ui,
                            bounds.with_min_x(row.left() + CONTROL),
                            &p.name,
                            BODY,
                            false,
                            INK,
                        );
                        if name.clicked() {
                            self.drawer = false;
                            a.selection = Some(p.id.clone())
                        }
                        if name.secondary_clicked() || more.clicked() || more.secondary_clicked() {
                            self.drawer = false;
                            a.menu = Some(p)
                        }
                    }
                    ui.add_space(L);
                    let heading = line_area(ui, COMPACT);
                    if button(ui, "rooms", heading, Color32::TRANSPARENT)
                        .on_hover_text("Создать комнату или войти по ссылке")
                        .clicked()
                    {
                        a.selection = None;
                        self.drawer = false;
                        a.saved_menu = Some("new".into());
                    }
                    text(
                        ui,
                        heading.left_center() + vec2(M, 0.),
                        "Комнаты",
                        SMALL,
                        false,
                        INK,
                    );
                    icon(ui, "plus", heading.right_center() - vec2(L, 0.), L, INK);
                    if !a.data.invites.is_empty() {
                        section(ui, "Приглашения", false)
                    }
                    for inv in a.data.invites.clone() {
                        let row = line_area(ui, CONTROL);
                        self.invitation.paint(ui, row);
                        let decline = row.with_max_x(row.left() + CONTROL);
                        let accept = row.with_min_x(decline.right());
                        let cancel =
                            hit(ui, ("decline", &inv.id), decline).on_hover_text("Отклонить");
                        let join = hit(ui, ("accept", &inv.id), accept);
                        icon(
                            ui,
                            "close",
                            decline.center(),
                            12.,
                            if cancel.hovered() || cancel.has_focus() {
                                RED
                            } else {
                                INK
                            },
                        );
                        limited(
                            ui,
                            accept.with_max_x(accept.right() - CONTROL),
                            &inv.name,
                            BODY,
                            false,
                            INK,
                        );
                        if join.hovered() || join.has_focus() {
                            icon(ui, "enter", row.right_center() - vec2(24., 0.), L, INK);
                        }
                        if cancel.clicked() {
                            a.answer(&inv.id, false)
                        }
                        if join.clicked() {
                            if self.room.is_none() {
                                self.drawer = false;
                                a.answer(&inv.id, true)
                            } else {
                                a.message = Some("Сначала выйдите из текущей комнаты".into())
                            }
                        }
                        if cancel.secondary_clicked() || join.secondary_clicked() {
                            self.drawer = false;
                            a.menu = Some(Person {
                                id: inv.sender,
                                name: inv.name,
                                ..Default::default()
                            });
                        }
                        ui.add_space(S);
                    }
                    for own in [true, false] {
                        let mut first = true;
                        for saved in a.data.rooms.clone() {
                            if (saved.owner == a.data.me) != own {
                                continue;
                            }
                            if first {
                                section(ui, if own { "Мои" } else { "Другие" }, false);
                                first = false
                            }
                            let active = self
                                .room
                                .as_ref()
                                .and_then(|r| r.net.as_ref())
                                .and_then(|n| n.saved_id.as_ref())
                                == Some(&saved.id);
                            let row = line_area(ui, COMPACT);
                            let (name, more, bounds) =
                                side_row(ui, row, &saved.id, active, "Управление комнатой");
                            limited(
                                ui,
                                bounds.with_max_x(bounds.right() - 24.),
                                &saved.title,
                                BODY,
                                active,
                                INK,
                            );
                            ui.painter().text(
                                bounds.right_center(),
                                Align2::RIGHT_CENTER,
                                saved.count,
                                font(SMALL, false),
                                DIM,
                            );
                            if name.clicked() {
                                self.drawer = false;
                                a.selection = None;
                                if !active {
                                    a.send(json!({"action":"room_enter","id":saved.id}));
                                }
                            }
                            if name.secondary_clicked()
                                || more.clicked()
                                || more.secondary_clicked()
                            {
                                self.drawer = false;
                                a.room_edit = saved.title;
                                a.room_confirm = false;
                                a.saved_menu = Some(saved.id);
                            }
                        }
                    }
                    if a.data.contacts.iter().any(|c| c.blocked == 1) {
                        ui.collapsing("Заблокированные", |ui| {
                            for p in a
                                .data
                                .contacts
                                .clone()
                                .into_iter()
                                .filter(|p| p.blocked == 1)
                            {
                                if ui.button(format!("Снять · {}", p.name)).clicked() {
                                    a.send(json!({"action":"unblock","target":p.id}));
                                }
                            }
                        });
                    }
                });
        });

        r.with_min_x(side.right())
    }
    pub fn lobby(&mut self, ui: &mut Ui, r: Rect) {
        let x = r.left();
        let w = r.width();
        let y = r.center().y - LARGE - S;
        {
            if label_button(
                ui,
                rect(x, y, w, LARGE),
                "Создать комнату",
                "plus",
                HOVER,
                SUBTITLE,
            )
            .clicked()
            {
                self.host();
            }
            if label_button(
                ui,
                rect(x, y + LARGE + M, w, LARGE),
                "Войти в комнату",
                "enter",
                PANEL,
                SUBTITLE,
            )
            .clicked()
            {
                self.join();
            }
        }
        limited(
            ui,
            rect(x, r.bottom() - COMPACT, w, COMPACT),
            self.status(),
            SMALL,
            false,
            DIM,
        );
    }
    pub fn social_dialogs(&mut self, ctx: &Context) {
        let a = &mut self.account;
        if !a.signed() {
            return;
        }
        if let Some(menu) = a.saved_menu.clone() {
            let mut action = None;
            let mut close = false;
            let mut host = false;
            let mut join = false;
            let mut copy = None;
            let dismissed = dialog(ctx, "saved-rooms", |ui| {
                if menu == "new" {
                    ui.heading("Комнаты");
                    if ui.button("Создать временную комнату").clicked() {
                        host = true;
                    }
                    if ui.button("Создать постоянную комнату").clicked() {
                        a.room_edit.clear();
                        a.saved_menu = Some("create".into());
                    }
                    if ui.button("Войти по ссылке").clicked() {
                        join = true;
                    }
                } else if menu == "create" {
                    ui.heading("Постоянная комната");
                    ui.add(
                        TextEdit::singleline(&mut a.room_edit)
                            .hint_text("Название комнаты")
                            .char_limit(32),
                    );
                    if ui
                        .add_enabled(
                            !a.room_edit.trim().is_empty(),
                            Button::new("Создать комнату"),
                        )
                        .clicked()
                    {
                        action = Some(json!({"action":"room_create","title":a.room_edit.trim()}));
                    }
                } else if let Some(s) = a.data.rooms.iter().find(|s| s.id == menu) {
                    let own = s.owner == a.data.me;
                    ui.add(Label::new(RichText::new(&s.title).heading()).truncate())
                        .on_hover_text(&s.title);
                    if ui.button("Скопировать ссылку").clicked() {
                        copy = Some(s.link.clone());
                    }
                    if own || s.admin == 1 {
                        ui.add(TextEdit::singleline(&mut a.room_edit).char_limit(32));
                        if ui
                            .add_enabled(
                                !a.room_edit.trim().is_empty() && a.room_edit != s.title,
                                Button::new("Переименовать"),
                            )
                            .clicked()
                        {
                            action =
                                Some(json!({"action":"room_rename","id":s.id,"title":a.room_edit}));
                        }
                        if ui.button("Заменить ссылку").clicked() {
                            action = Some(json!({"action":"room_rotate","id":s.id}));
                        }
                    }
                    if own {
                        ScrollArea::vertical().max_height((ctx.screen_rect().height()-372.).clamp(40.,144.)).show(ui,|ui|{
                            for m in s.members.iter().filter(|m|m.id!=a.data.me){
                                let label=if m.admin==1 {"Снять администратора"}else{"Назначить администратором"};
                                if ui.button(format!("{} · {label}",m.name)).clicked(){
                                    action=Some(json!({"action":"room_admin","id":s.id,"target":m.id,"enabled":m.admin==0}));
                                }
                            }
                        });
                    }
                    if ui
                        .button(if a.room_confirm {
                            "Подтвердить"
                        } else if own {
                            "Удалить комнату для всех"
                        } else {
                            "Покинуть комнату навсегда"
                        })
                        .clicked()
                    {
                        if a.room_confirm {
                            action = Some(
                                json!({"action":if own{"room_delete"}else{"room_forget"},"id":s.id}),
                            );
                        } else {
                            a.room_confirm = true;
                        }
                    }
                } else {
                    close = true;
                }
                if ui.button("Отмена").clicked() {
                    close = true;
                }
            });
            if dismissed || close || action.is_some() || host || join || copy.is_some() {
                a.saved_menu = None;
            }
            if let Some(link) = copy {
                ctx.copy_text(link);
            }
            if let Some(cmd) = action {
                a.send(cmd);
            }
            if host {
                self.host();
            }
            if join {
                self.join();
            }
            return;
        }
        if let Some(person) = a.remove.clone() {
            let dismissed = dialog(ctx, "delete", |ui| {
                ui.label(format!("Удалить «{}» из контактов?", person.name));

                ui.horizontal(|ui| {
                    if ui
                        .add_sized([140., CONTROL], Button::new("Отмена"))
                        .clicked()
                    {
                        a.remove = None;
                    }
                    if ui
                        .add_sized(
                            [140., CONTROL],
                            Button::new(RichText::new("Удалить").color(RED)).fill(OFF),
                        )
                        .clicked()
                    {
                        a.send(json!({"action":"remove","target":person.id}));
                        a.remove = None;
                        a.selection = None;
                    }
                });
            });
            if dismissed {
                a.remove = None;
            }
            return;
        }
        if let Some(p) = a.menu.clone() {
            let existing = a.data.contacts.iter().find(|v| v.id == p.id);
            let added = existing.is_some_and(|v| v.contact == 1);
            let blocked = existing.is_some_and(|v| v.blocked == 1);
            let mut invite = false;
            let dismissed = dialog(ctx, "contact", |ui| {
                ui.add(Label::new(RichText::new(&p.name).heading()).truncate())
                    .on_hover_text(&p.name);
                let quiet = self.prefs.quiet.contains(&p.id);
                if ui
                    .button(if quiet {
                        "Включить уведомления"
                    } else {
                        "Отключить уведомления"
                    })
                    .clicked()
                {
                    if quiet {
                        self.prefs.quiet.remove(&p.id);
                    } else {
                        self.prefs.quiet.insert(p.id.clone());
                    }
                    a.menu = None;
                }
                if added {
                    if (self.room.is_none()
                        || self
                            .room
                            .as_ref()
                            .and_then(|r| r.net.as_ref())
                            .is_some_and(|n| n.host || n.saved_id.is_some()))
                        && ui
                            .button(if self.room.is_none() {
                                "Создать комнату"
                            } else {
                                "Пригласить в комнату"
                            })
                            .clicked()
                    {
                        invite = true;
                        a.menu = None;
                    }
                    if ui
                        .button(RichText::new("Удалить контакт").color(RED))
                        .clicked()
                    {
                        a.remove = Some(p.clone());
                        a.menu = None;
                    }
                } else if p.slot > 0 && ui.button("Добавить контакт").clicked() {
                    a.send(json!({"action":"add","target":p.id,"slot":p.slot}));
                    a.menu = None;
                }
                if ui
                    .button(if blocked {
                        "Разблокировать"
                    } else {
                        "Заблокировать контакт"
                    })
                    .clicked()
                {
                    a.send(json!({"action":if blocked{"unblock"}else{"block"},"target":p.id}));
                    a.menu = None;
                }
                if ui.button("Закрыть").clicked() {
                    a.menu = None;
                }
            });
            if dismissed {
                a.menu = None;
            }
            if invite {
                self.call_contact(p.id);
            }
            return;
        }
        if let Some(inv) = a
            .data
            .invites
            .iter()
            .find(|v| {
                v.id == a.last_invite
                    && self.prefs.notify_invites
                    && !self.prefs.quiet.contains(&v.sender)
            })
            .cloned()
            && a.alert.is_some_and(|t| t > Instant::now())
        {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("invitation"),
                ViewportBuilder::default()
                    .with_title("Звонилка · Приглашение")
                    .with_inner_size([352., 96.])
                    .with_always_on_top()
                    .with_active(false)
                    .with_resizable(false),
                |ctx, _| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        a.alert = None;
                    }
                    CentralPanel::default()
                        .frame(Frame::NONE.fill(BG).inner_margin(M))
                        .show(ctx, |ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(M);
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{} приглашает в комнату", inv.name))
                                        .font(font(SUBTITLE, true)),
                                )
                                .truncate(),
                            );
                            ui.horizontal(|ui| {
                                if ui
                                    .add_sized([104., CONTROL], Button::new("Отклонить"))
                                    .clicked()
                                {
                                    a.answer(&inv.id, false);
                                }
                                if ui
                                    .add_enabled(
                                        self.room.is_none(),
                                        Button::new("Войти")
                                            .min_size(vec2(96., CONTROL))
                                            .fill(GREEN_BG),
                                    )
                                    .clicked()
                                {
                                    a.answer(&inv.id, true);
                                }
                                if ui
                                    .add_sized([120., CONTROL], Button::new("Блокировать"))
                                    .clicked()
                                {
                                    a.send(json!({"action":"block","target":inv.sender}));
                                }
                            });
                        });
                },
            );
        }
    }
}

#[cfg(test)]
impl Panel {
    pub fn fixture(&mut self) {
        self.token = Some("test".into());
        let mut history = zvonilka_net::chat::Chat::new(&"c".repeat(32)).unwrap();
        history.send(&"a".repeat(32), "Alex", "Собираемся сегодня вечером?");
        history.lines[0].mine = false;
        history.lines[0].pending = false;
        history.send(
            &"a".repeat(32),
            "Alex",
            "Да, давайте в восемь. Сейчас создам комнату.",
        );
        history.lines[1].pending = false;
        self.chats.state = Some(history);
        self.data.contacts.push(Person {
            id: "a".repeat(32),
            name: "Alex".into(),
            contact: 1,
            ..Default::default()
        });
        self.data.invites.push(zvonilka_net::account::Invitation {
            id: "b".repeat(32),
            sender: "a".repeat(32),
            name: "Alex".into(),
            ttl: 28,
        });
    }
}
