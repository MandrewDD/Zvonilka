#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod account;
mod audio;
mod avatars;
mod chat;
mod invitation;
mod paint;
mod room;
mod settings;
mod spectrum;
#[cfg(windows)]
mod tray;
mod ui;
mod wire;
use eframe::egui::*;
use room::Room;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
struct Preferences {
    name: String,
    input: String,
    output: String,
    filters: bool,
    gain: bool,
    analytics: bool,
    notify_chat: bool,
    notify_invites: bool,
    to_tray: bool,
    quiet: std::collections::BTreeSet<String>,
    radio: bool,
    hotkey: String,
    internet: bool,
    connection: zvonilka_net::Mode,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            name: String::new(),
            input: String::new(),
            output: String::new(),
            filters: true,
            gain: true,
            analytics: false,
            notify_chat: true,
            notify_invites: true,
            to_tray: true,
            quiet: Default::default(),
            radio: false,
            hotkey: "Ё".into(),
            internet: true,
            connection: zvonilka_net::Mode::Auto,
        }
    }
}
impl Preferences {
    fn path() -> Option<PathBuf> {
        let root = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?;
        Some(root.join("Zvonilka-Rust").join("settings.json"))
    }
    fn load() -> Self {
        Self::path()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_else(|| Self::legacy().unwrap_or_default())
    }
    fn legacy() -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Zvonilka/settings.json");
        let old: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let mut p = Self::default();
        if let Some(s) = old["Name"].as_str() {
            p.name = s.chars().take(24).collect();
        }
        p.filters = old["Filters"].as_bool().unwrap_or(true);
        p.gain = old["Gain"].as_bool().unwrap_or(true);
        p.radio = old["Radio"].as_bool().unwrap_or(false);
        p.internet = old["Internet"].as_bool().unwrap_or(true);
        p.hotkey = match old["KeyCode"].as_u64() {
            Some(32) => "Пробел".into(),
            Some(v @ (48..=57 | 65..=90)) => (v as u8 as char).to_string(),
            _ => "Ё".into(),
        };
        let devices = audio::devices();
        for (name, key, list) in [
            (&mut p.input, "Input", &devices[0]),
            (&mut p.output, "Output", &devices[1]),
        ] {
            if let Some(s) = old[key].as_str().filter(|v| !v.is_empty()) {
                let mut found = list.iter().filter(|x| x.starts_with(s));
                if let Some(one) = found.next()
                    && found.next().is_none()
                {
                    name.clone_from(one);
                }
            }
        }
        Some(p)
    }
    fn save(&self) -> std::io::Result<()> {
        let file = Self::path().ok_or_else(|| std::io::Error::other("settings path"))?;
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, serde_json::to_vec(self)?)
    }
}

#[derive(Default)]
struct App {
    account: account::Panel,
    invitation: invitation::Ripple,
    #[cfg(windows)]
    tray: tray::Tray,
    prefs: Preferences,
    room: Option<Room>,
    settings: bool,
    drawer: bool,
    editing_key: bool,
    notice: Option<(String, Instant)>,
    devices: [Vec<String>; 2],
    test: Option<audio::Test>,
    picker: Option<usize>,
    report: String,
    saving: Option<std::thread::JoinHandle<std::io::Result<()>>>,
    demo: bool,
    capture: Option<PathBuf>,
    updater: Option<std::process::Child>,
    shot: u8,
    frames: u8,
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        paint::fonts(&cc.egui_ctx);
        let capture = std::env::var_os("ZVONILKA_RENDER_DIR").map(PathBuf::from);
        let demo = std::env::args().any(|arg| arg == "--demo") || capture.is_some();
        let mut prefs = if demo {
            Preferences::default()
        } else {
            Preferences::load()
        };
        if demo {
            prefs.name = "MandrewDD".into();
        }
        let room = if demo && capture.is_none() {
            Some(Room::example())
        } else {
            None
        };
        let mut app = Self {
            prefs,
            room,
            demo,
            capture,
            ..Default::default()
        };
        #[cfg(windows)]
        if !app.demo {
            app.tray.init(cc);
        }
        #[cfg(test)]
        let app = if app.capture.is_some() {
            let mut app = app;
            #[cfg(windows)]
            app.tray.init(cc);
            app.account.fixture();
            app.account.selection = Some("a".repeat(32));
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::InnerSize(vec2(688., 592.)));
            app
        } else {
            app
        };
        app
    }
    fn check_update(&mut self) {
        if self.updater.is_some() || self.demo {
            return;
        }
        let Some(exe) = std::env::var_os("ZVONILKA_LAUNCHER") else {
            self.message("Откройте Zvonilka.exe для обновления");
            return;
        };
        match std::process::Command::new(exe)
            .arg("--check-update")
            .spawn()
        {
            Ok(child) => {
                self.updater = Some(child);
                self.message("Проверяем обновления…");
            }
            Err(_) => self.message("Не удалось запустить обновление"),
        }
    }
    fn message(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + Duration::from_secs(4)));
    }
    fn status(&self) -> &str {
        self.notice
            .as_ref()
            .filter(|(_, end)| *end > Instant::now())
            .map_or("", |(s, _)| s)
    }
    fn switch_settings(&mut self) {
        self.settings = !self.settings;
        self.editing_key = false;
        self.test = None;
        self.picker = None;
        self.notice = None;
        if self.settings && !self.demo {
            self.devices = audio::devices();
        }
    }
    fn key(&mut self, ctx: &Context) {
        if !self.editing_key {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.editing_key = false;
            return;
        }
        let key = ctx.input(|i| {
            i.events.iter().find_map(|evt| match evt {
                Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    ..
                } => Some(physical_key.unwrap_or(*key)),
                Event::Text(s) if matches!(s.as_str(), "ё" | "Ё" | "~" | "\x60") => {
                    Some(Key::Backtick)
                }
                _ => None,
            })
        });
        if let Some(k) = key {
            self.prefs.hotkey = match k {
                Key::Backtick => "Ё".into(),
                Key::Space => "Пробел".into(),
                _ => k.name().into(),
            };
            self.editing_key = false;
        }
    }
    fn render_test(&mut self, ctx: &Context, out: PathBuf) {
        let captured = ctx.input(|i| {
            i.events.iter().find_map(|evt| {
                if let Event::Screenshot { image, .. } = evt {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(img) = captured {
            let path = out.join(
                [
                    "home.png",
                    "room.png",
                    "settings.png",
                    "volume.png",
                    "radio.png",
                    "menu.png",
                    "compact.png",
                    "guest.png",
                    "account.png",
                ][self.shot as usize],
            );
            let pixels: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            image::save_buffer(
                path,
                &pixels,
                img.width() as u32,
                img.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.shot += 1;
            self.frames = 0;
            match self.shot {
                1 => {
                    #[cfg(all(test, windows))]
                    self.tray.test_hide_restore();
                    self.account.selection = None;
                    self.room = Some(Room::example());
                }
                2 => self.settings = true,
                3 => self.settings = false,
                #[cfg(test)]
                4 => self.prefs.radio = true,
                #[cfg(test)]
                5 => {
                    self.account.menu = self.account.data.contacts.first().cloned();
                }
                #[cfg(test)]
                6 => {
                    self.account.menu = None;
                    self.drawer = true;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(416., 592.)));
                }
                #[cfg(test)]
                7 => {
                    self.room = None;
                    self.account = Default::default();
                }
                #[cfg(test)]
                8 => self.account.open = true,
                _ => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }
        self.frames = self.frames.saturating_add(1);
        if self.frames == if self.shot == 4 { 32 } else { 5 } {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}
impl App {
    fn draw(&mut self, ctx: &Context) {
        self.account.poll(ctx, &self.prefs);
        #[cfg(windows)]
        {
            if let Some(peer) = self.tray.clicked()
                && self.account.signed()
                && self.account.chats.unread(&peer)
            {
                self.account.selection = Some(peer);
                self.drawer = false;
                self.settings = false;
                self.account.open = false;
            }
            for (peer, name) in self.account.chats.alerts.drain(..) {
                if self.prefs.notify_chat
                    && !self.prefs.quiet.contains(&peer)
                    && !(self.account.selection.as_ref() == Some(&peer)
                        && !self.settings
                        && !self.account.open
                        && !self.drawer
                        && ctx.input(|i| i.focused))
                {
                    self.tray.notice(&peer, &name);
                }
            }
        }
        let prev = self.prefs.clone();
        let was_capturing = self.editing_key;
        self.key(ctx);
        if !was_capturing && ctx.input(|i| i.key_pressed(Key::Escape)) && self.settings {
            if self.picker.is_some() {
                self.picker = None;
            } else {
                self.switch_settings();
            }
        }
        if let Some((_, until)) = &self.notice {
            if *until <= Instant::now() {
                self.notice = None;
            } else {
                ctx.request_repaint_after(until.saturating_duration_since(Instant::now()));
            }
        }
        if let Some(test) = &self.test {
            if test.expired() {
                self.test = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(45));
            }
        }
        if let Some(task) = self.saving.as_ref() {
            if task.is_finished() {
                let result = self.saving.take().unwrap().join();
                self.message(if matches!(result, Ok(Ok(()))) {
                    "Журнал сохранён в «Загрузки»"
                } else {
                    "Не удалось сохранить журнал"
                });
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(child) = &mut self.updater {
            match child.try_wait() {
                Ok(None) => ctx.request_repaint_after(Duration::from_millis(150)),
                result => {
                    self.updater = None;
                    match result.ok().flatten().and_then(|s| s.code()) {
                        Some(0) => self.message("Уже установлена последняя версия"),
                        Some(10) => ctx.send_viewport_cmd(ViewportCommand::Close),
                        _ => self.message("Не удалось обновиться. Проверьте доступ к GitHub"),
                    }
                }
            }
        }
        self.tick_room(ctx);
        self.social_tick(ctx);
        CentralPanel::default()
            .frame(Frame::NONE.fill(paint::BG))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let signed = self.account.signed() && !self.settings && !self.account.open;
                let compact = signed && r.width() <= 610.;
                if !compact || ctx.input(|i| i.key_pressed(Key::Escape)) {
                    self.drawer = false
                }
                self.header(ui, r);
                let mut body = r.with_min_y(r.top() + paint::LARGE);
                let content = body;
                if signed && !compact {
                    body = self.sidebar(ui, body);
                }
                body = Rect::from_min_max(
                    body.min + vec2(paint::L, paint::M),
                    body.max - Vec2::splat(paint::L),
                );
                ui.scope(|ui| {
                    if self.drawer {
                        ui.disable()
                    }
                    if self.settings {
                        self.options(ui, body)
                    } else if self.account.open {
                        self.account.ui(ui, body)
                    } else if self.account.signed() && self.account.selection.is_some() {
                        self.conversation(ui, body)
                    } else if self.room.is_some() {
                        self.call_ui(ui, body)
                    } else if self.account.signed() {
                        self.lobby(ui, body)
                    } else {
                        self.home(ui, body)
                    }
                });
                if self.drawer {
                    paint::fill(ui, content, Color32::from_black_alpha(120));
                    let outside = content.with_min_x(content.left() + paint::RAIL);
                    if ui
                        .interact(outside, Id::new("dismiss-navigation"), Sense::click())
                        .clicked()
                    {
                        self.drawer = false
                    }
                    self.sidebar(ui, content);
                }
            });
        self.social_dialogs(ctx);
        if prev != self.prefs && !self.demo && self.prefs.save().is_err() {
            self.message("Не удалось сохранить настройки");
        }
        if let Some(out) = self.capture.clone() {
            self.render_test(ctx, out);
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}
#[cfg(test)]
mod tests;

fn main() -> eframe::Result {
    let icon = image::load_from_memory_with_format(
        include_bytes!("../../app.ico"),
        image::ImageFormat::Ico,
    )
    .expect("app.ico")
    .into_rgba8();
    let viewport = ViewportBuilder::default()
        .with_title("Звонилка · Rust")
        .with_decorations(false)
        .with_inner_size([416., 592.])
        .with_min_inner_size([370., 390.])
        .with_icon(IconData {
            width: icon.width(),
            height: icon.height(),
            rgba: icon.into_raw(),
        });
    eframe::run_native(
        "Zvonilka-Rust",
        eframe::NativeOptions {
            viewport,
            centered: true,
            #[cfg(all(test, windows))]
            event_loop_builder: Some(Box::new(|builder| {
                use winit::platform::windows::EventLoopBuilderExtWindows;
                builder.with_any_thread(true);
            })),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
