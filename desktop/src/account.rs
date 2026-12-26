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
    pub fn poll(&mut self, ctx: &Context) {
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
                if let Some(invite) = self.data.invites.first() {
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
        let y = r.top() + ((r.height() - 285.) / 2.).max(5.);
        text(ui, pos2(x, y + 15.), "Аккаунт", 22., true, INK);
        let busy = self.busy.is_some();
        if let Some(token) = self.token.clone() {
            ui.put(
                rect(x, y + 53., w - 126., 38.),
                TextEdit::singleline(&mut self.nickname)
                    .char_limit(24)
                    .hint_text("Ник"),
            );
            if label_button(
                ui,
                rect(x + w - 120., y + 53., 120., 38.),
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
            if label_button(
                ui,
                rect(x, y + 138., w, 45.),
                "Выйти на этом устройстве",
                "",
                PANEL,
                15.,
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
            let area = rect(x, y + 70., w, 42.);
            face(ui, area, c(0x18181b));
            let field = if sent {
                &mut self.code
            } else {
                &mut self.email
            };
            let response = ui.put(
                area.shrink2(vec2(12., 3.)),
                TextEdit::singleline(field)
                    .interactive(!busy)
                    .font(font(16., false))
                    .text_color(INK)
                    .frame(false)
                    .vertical_align(Align::Center)
                    .char_limit(if sent { 6 } else { 254 })
                    .desired_width(w - 24.),
            );
            if (label_button(
                ui,
                rect(x, y + 124., w, 44.),
                if sent {
                    "Войти"
                } else {
                    "Получить код"
                },
                "",
                PANEL,
                15.,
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
                    rect(x, y + 175., w, 34.),
                    "Изменить почту или запросить код ещё раз",
                    "",
                    Color32::TRANSPARENT,
                    13.,
                )
                .clicked()
                && !busy
            {
                self.challenge.clear();
                self.note.clear();
                self.code.clear();
            }
        }
        limited(ui, rect(x, y + 212., w, 24.), &self.note, 13., false, DIM);
        if label_button(ui, rect(x, y + 242., w, 40.), "Назад", "", PANEL, 14.).clicked()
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
fn side_button(ui: &mut Ui, kind: &str, hint: &str) -> Response {
    let (bounds, response) = ui.allocate_exact_size(vec2(37., 30.), Sense::click());
    if response.hovered() {
        fill(ui, bounds, HOVER);
    }
    icon(
        ui,
        kind,
        bounds.center(),
        16.,
        if response.hovered() { INK } else { LIGHT },
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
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
                vec2(685., 590.)
            } else {
                vec2(414., 580.)
            };
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(if a.expanded {
                vec2(612., 425.)
            } else {
                vec2(370., 390.)
            }));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        if let Some(link) = a.joined.take() {
            if self.room.is_none() || link.starts_with("zvonilka://room/") {
                self.account.open = false;
                self.settings = false;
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
        let secs = zvonilka_net::events::interval(recent, busy, zvonilka_net::events::online());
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
        let side = rect(0., r.top(), 190., r.height() + 20.);
        fill(ui, side, c(0x131315));
        let a = &mut self.account;

        ui.scope_builder(
            UiBuilder::new().max_rect(side.shrink2(vec2(10., 12.))),
            |ui| {
                ScrollArea::vertical().id_salt("book").show(ui, |ui| {
                    ui.set_min_width(162.);
                    let (profile, response) =
                        ui.allocate_exact_size(vec2(163., 35.), Sense::click());
                    if response.hovered() {
                        fill(ui, profile, PANEL);
                    }
                    crate::ui::avatar(ui, 0, profile.left(), profile.center().y, 2.4);
                    limited(
                        ui,
                        profile
                            .with_min_x(profile.left() + 37.)
                            .with_max_x(profile.right() - 27.),
                        &zvonilka_net::display_name(&self.prefs.name),
                        16.,
                        true,
                        INK,
                    );
                    icon(
                        ui,
                        "down",
                        profile.right_center() - vec2(14., 0.),
                        14.,
                        LIGHT,
                    );
                    let response = response
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Профиль");
                    if response.clicked() {
                        a.show();
                    }
                    if let Some(room) = &self.room {
                        ui.add_space(12.);
                        ui.label(RichText::new("Текущая комната").color(DIM));
                        if ui
                            .add(Button::new(room.title(&a.data)).frame(false).truncate())
                            .clicked()
                        {
                            a.selection = None;
                        }
                    }
                    ui.add_space(15.);
                    ui.label(RichText::new("Контакты").color(DIM));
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
                            ui.add_space(10.);
                            ui.label(RichText::new("Сообщения").color(DIM));
                        }
                        ui.push_id(&p.id, |ui| {
                            ui.horizontal(|ui| {
                                let selected = a.selection.as_ref() == Some(&p.id);
                                let (row, name) =
                                    ui.allocate_exact_size(vec2(126., 30.), Sense::click());
                                if selected || name.hovered() {
                                    fill(ui, row, PANEL);
                                }
                                let index = usize::from_str_radix(p.id.get(..2).unwrap_or(""), 16)
                                    .unwrap_or(1);
                                crate::ui::avatar(ui, index, row.left(), row.center().y, 1.9);
                                limited(
                                    ui,
                                    row.with_min_x(row.left() + 30.),
                                    &p.name,
                                    14.,
                                    false,
                                    INK,
                                );
                                if a.chats.unread(&p.id) {
                                    ui.painter().circle_filled(
                                        row.right_center() - vec2(4., 0.),
                                        3.,
                                        INK,
                                    );
                                }
                                if name
                                    .clone()
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    a.selection = Some(p.id.clone());
                                }
                                let more = side_button(ui, "more", "Меню контакта");
                                if name.secondary_clicked()
                                    || more.clicked()
                                    || more.secondary_clicked()
                                {
                                    a.menu = Some(p.clone());
                                }
                            })
                        });
                    }
                    ui.add_space(12.);
                    ui.horizontal(|ui| {
                        let (heading, _) = ui.allocate_exact_size(vec2(126., 30.), Sense::hover());
                        text(ui, heading.left_center(), "Комнаты", 14., false, DIM);
                        if side_button(ui, "plus", "Создать комнату или войти по ссылке").clicked()
                        {
                            a.selection = None;
                            a.saved_menu = Some("new".into());
                        }
                    });
                    if !a.data.invites.is_empty() {
                        ui.small("Приглашения");
                    }
                    for inv in a.data.invites.clone() {
                        let wave = ui.input(|i| (i.time * 2.7).sin() * 0.5 + 0.5) as f32;
                        let (r, _) = ui.allocate_exact_size(vec2(164., 38.), Sense::hover());
                        let mut mesh = Mesh::default();
                        for (pos, amount) in [
                            (r.left_top(), 1.),
                            (r.right_top(), 0.25),
                            (r.right_bottom(), 0.25),
                            (r.left_bottom(), 1.),
                        ] {
                            mesh.colored_vertex(
                                pos,
                                Color32::from_rgb(
                                    27,
                                    (48. + amount * (30. + wave * 39.)) as u8,
                                    46,
                                ),
                            );
                        }
                        mesh.add_triangle(0, 1, 2);
                        mesh.add_triangle(2, 3, 0);
                        ui.painter().add(mesh);
                        limited(
                            ui,
                            rect(r.left() + 6., r.top() + 7., 92., 24.),
                            &inv.name,
                            14.,
                            false,
                            INK,
                        );
                        for (idx, accept) in [false, true].into_iter().enumerate() {
                            let b =
                                rect(r.right() - 63. + 31. * idx as f32, r.top() + 2., 31., 34.);
                            icon(
                                ui,
                                if accept { "enter" } else { "close" },
                                b.center(),
                                14.,
                                INK,
                            );
                            let resp = hit(ui, ("inv", &inv.id, idx), b).on_hover_text(if accept {
                                "Войти"
                            } else {
                                "Отклонить"
                            });
                            if resp.clicked() && (!accept || self.room.is_none()) {
                                a.answer(&inv.id, accept);
                            }
                            if resp.secondary_clicked() {
                                a.menu = Some(Person {
                                    id: inv.sender.clone(),
                                    name: inv.name.clone(),
                                    ..Default::default()
                                })
                            }
                        }
                        ui.ctx().request_repaint_after(Duration::from_millis(64));
                    }
                    for own in [true, false] {
                        let mut first = true;
                        let rooms = a.data.rooms.clone();
                        for saved in rooms {
                            if (saved.owner == a.data.me) != own {
                                continue;
                            }
                            if first {
                                ui.small(if own { "Мои" } else { "Другие" });
                                first = false;
                            }
                            ui.push_id(&saved.id, |ui| {
                                ui.horizontal(|ui| {
                                    let active = self
                                        .room
                                        .as_ref()
                                        .and_then(|r| r.net.as_ref())
                                        .and_then(|n| n.saved_id.as_ref())
                                        == Some(&saved.id);
                                    let (bounds, row) =
                                        ui.allocate_exact_size(vec2(126., 30.), Sense::click());
                                    if active || row.hovered() {
                                        fill(ui, bounds, PANEL);
                                    }
                                    limited(
                                        ui,
                                        bounds.with_max_x(bounds.right() - 24.),
                                        &saved.title,
                                        14.,
                                        active,
                                        INK,
                                    );
                                    text(
                                        ui,
                                        bounds.right_center() - vec2(17., 0.),
                                        &saved.count.to_string(),
                                        12.,
                                        false,
                                        DIM,
                                    );
                                    if row.clicked() {
                                        a.selection = None;
                                        if !active {
                                            a.send(json!({"action":"room_enter","id":saved.id}));
                                        }
                                    }
                                    if row.secondary_clicked()
                                        || side_button(ui, "more", "Управление комнатой").clicked()
                                    {
                                        a.room_edit = saved.title.clone();
                                        a.room_confirm = false;
                                        a.saved_menu = Some(saved.id.clone());
                                    }
                                });
                            });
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
            },
        );

        r.with_min_x(208.)
    }
    pub fn lobby(&mut self, ui: &mut Ui, r: Rect) {
        let x = r.left();
        let w = r.width();
        let y = r.center().y - 60.;
        {
            if label_button(
                ui,
                rect(x, y, w, 48.),
                "Создать комнату",
                "plus",
                c(0x333337),
                15.,
            )
            .clicked()
            {
                self.host();
            }
            if label_button(
                ui,
                rect(x, y + 58., w, 48.),
                "Войти в комнату",
                "enter",
                PANEL,
                15.,
            )
            .clicked()
            {
                self.join();
            }
        }
        limited(
            ui,
            rect(x, r.bottom() - 35., w, 30.),
            self.status(),
            13.,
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
            let response=Modal::new(Id::new("saved-rooms")).show(ctx,|ui|{
                ui.set_width(268.);
                if menu=="new"{
                    ui.strong("Комнаты");
                    if ui.button("Создать временную комнату").clicked(){host=true;}
                    if ui.button("Создать постоянную комнату").clicked(){a.room_edit.clear();a.saved_menu=Some("create".into());}
                    if ui.button("Войти по ссылке").clicked(){join=true;}
                }else if menu=="create"{
                    ui.strong("Постоянная комната");
                    ui.add(TextEdit::singleline(&mut a.room_edit).hint_text("Название комнаты").char_limit(32));
                    if ui.add_enabled(!a.room_edit.trim().is_empty(),Button::new("Создать комнату")).clicked(){
                        action=Some(json!({"action":"room_create","title":a.room_edit.trim()}));
                    }
                }else if let Some(s)=a.data.rooms.iter().find(|s|s.id==menu){
                    let own=s.owner==a.data.me;
                    ui.strong(&s.title);
                    if ui.button("Скопировать ссылку").clicked(){copy=Some(s.link.clone());}
                    if own||s.admin==1{
                        ui.add(TextEdit::singleline(&mut a.room_edit).char_limit(32));
                        if ui.add_enabled(!a.room_edit.trim().is_empty()&&a.room_edit!=s.title,Button::new("Переименовать")).clicked(){action=Some(json!({"action":"room_rename","id":s.id,"title":a.room_edit}));}
                        if ui.button("Заменить ссылку").clicked(){action=Some(json!({"action":"room_rotate","id":s.id}));}
                    }
                    if own{
                        ScrollArea::vertical().max_height(142.).show(ui,|ui|{
                        for m in &s.members{
                            if m.id!=a.data.me&&ui.button(format!("{} · {}",m.name,if m.admin==1{"Снять администратора"}else{"Назначить администратором"})).clicked(){action=Some(json!({"action":"room_admin","id":s.id,"target":m.id,"enabled":m.admin==0}));}
                        }});
                    }
                    if ui.button(if a.room_confirm{"Подтвердить"}else if own{"Удалить комнату для всех"}else{"Покинуть комнату навсегда"}).clicked(){
                        if a.room_confirm{action=Some(json!({"action":if own{"room_delete"}else{"room_forget"},"id":s.id}));}else{a.room_confirm=true;}
                    }
                }else{close=true;}
                if ui.button("Отмена").clicked(){close=true;}
            });
            if response.should_close()
                || close
                || action.is_some()
                || host
                || join
                || copy.is_some()
            {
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
            Modal::new(Id::new("delete")).show(ctx, |ui| {
                ui.label(format!("Удалить «{}» из контактов?", person.name));
                ui.horizontal(|ui| {
                    if ui.button("Отмена").clicked() {
                        a.remove = None;
                    }
                    if ui.button("Удалить").clicked() {
                        a.send(json!({"action":"remove","target":person.id}));
                        a.remove = None;
                        a.selection = None;
                    }
                });
            });
            return;
        }
        if let Some(p) = a.menu.clone() {
            let existing = a.data.contacts.iter().find(|v| v.id == p.id);
            let added = existing.is_some_and(|v| v.contact == 1);
            let blocked = existing.is_some_and(|v| v.blocked == 1);
            let mut invite = false;
            let response = Modal::new(Id::new("contact")).show(ctx, |ui| {
                ui.strong(&p.name);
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
                    if ui.button("Удалить контакт").clicked() {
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
            if response.should_close() {
                a.menu = None;
            }
            if invite {
                self.call_contact(p.id);
            }
            return;
        }
        if let Some(inv) = a.data.invites.first().cloned()
            && a.alert.is_some_and(|t| t > Instant::now())
        {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("invitation"),
                ViewportBuilder::default()
                    .with_title("Звонилка · Приглашение")
                    .with_inner_size([316., 96.])
                    .with_always_on_top()
                    .with_active(false)
                    .with_resizable(false),
                |ctx, _| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        a.alert = None;
                    }
                    CentralPanel::default()
                        .frame(Frame::NONE.fill(BG).inner_margin(12.))
                        .show(ctx, |ui| {
                            ui.label(
                                RichText::new(format!("{} приглашает в комнату", inv.name))
                                    .size(15.),
                            );
                            ui.add_space(8.);
                            ui.horizontal(|ui| {
                                if ui.button("Отклонить").clicked() {
                                    a.answer(&inv.id, false);
                                }
                                if ui
                                    .add_enabled(self.room.is_none(), Button::new("Войти"))
                                    .clicked()
                                {
                                    a.answer(&inv.id, true);
                                }
                                if ui.button("Блокировать").clicked() {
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
