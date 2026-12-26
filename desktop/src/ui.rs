use crate::{
    App,
    paint::*,
    room::{Member, Room},
};
use eframe::egui::*;

impl App {
    pub fn header(&mut self, ui: &mut Ui, r: Rect) {
        let right = r.right() - 6.;
        let drag = ui.interact(
            rect(5., 5., right - 119., 41.),
            Id::new("caption"),
            Sense::click_and_drag(),
        );
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
        icon(ui, "logo", pos2(28., 24.), 22., c(0xdfdfe2));
        text(ui, pos2(49., 24.), "Звонилка", 14., true, INK);
        let gear = rect(114., 6., 38., 36.);
        if button(ui, "gear", gear, Color32::TRANSPARENT)
            .on_hover_text("Настройки")
            .clicked()
        {
            self.switch_settings();
        }
        icon(ui, "gear", gear.center(), 17., LIGHT);
        for (i, (kind, command, desc)) in [
            ("close", ViewportCommand::Close, "Закрыть"),
            ("max", ViewportCommand::Maximized(!max), "Развернуть"),
            ("min", ViewportCommand::Minimized(true), "Свернуть"),
        ]
        .iter()
        .enumerate()
        {
            let area = rect(right - 38. * (i + 1) as f32, 6., 38., 36.);
            if button(ui, kind, area, Color32::TRANSPARENT)
                .on_hover_text(*desc)
                .clicked()
            {
                ui.ctx().send_viewport_cmd(command.clone());
            }
            icon(ui, kind, area.center(), 13., LIGHT);
        }
        if !self.demo && r.width() >= 409. {
            text(
                ui,
                pos2(154., 24.),
                concat!("v", env!("CARGO_PKG_VERSION")),
                12.,
                false,
                DIM,
            );
            if label_button(
                ui,
                rect(201., 6., 88., 36.),
                "Обновить",
                "update",
                Color32::TRANSPARENT,
                12.,
            )
            .clicked()
                && self.room.is_none()
            {
                self.check_update();
            }
        }
        if !max {
            resize(ui, r);
        }
    }
    pub fn home(&mut self, ui: &mut Ui, r: Rect) {
        if self.updater.is_some() {
            ui.disable();
        }
        let (x, w) = (r.left(), r.width());
        let top = r.top() + ((r.height() - 272.) / 2.).max(4.);
        if zvonilka_net::account::enabled() && !self.demo {
            text(ui, pos2(x, top + 10.), "Временный ник", 14., false, INK);
            text(ui, pos2(x + 121., top + 10.), "или", 13., false, DIM);
            if label_button(
                ui,
                rect(x + 153., top - 6., w - 153., 31.),
                "Войти в аккаунт",
                "",
                Color32::TRANSPARENT,
                14.,
            )
            .clicked()
            {
                self.account.show();
            }
        } else {
            text(ui, pos2(x, top + 10.), "Имя пользователя", 14., false, INK);
        }
        let name_area = rect(x, top + 27., w, 49.);
        face(ui, name_area, c(0x18181b));
        icon(
            ui,
            "person",
            name_area.left_center() + vec2(22., 0.),
            16.,
            DIM,
        );
        let edit = ui.put(
            name_area
                .shrink2(vec2(0., 5.))
                .with_min_x(x + 41.)
                .with_max_x(x + w - 10.),
            TextEdit::singleline(&mut self.prefs.name)
                .font(font(16., false))
                .text_color(INK)
                .hint_text(RichText::new("Ноу нейм").color(DIM).font(font(14., false)))
                .desired_width(w - 51.)
                .frame(false)
                .vertical_align(Align::Center)
                .char_limit(24),
        );
        if ui.rect_contains_pointer(name_area) && ui.input(|i| i.pointer.primary_clicked()) {
            edit.request_focus();
        }
        if label_button(
            ui,
            rect(x, top + 102., w, 48.),
            "Создать комнату",
            "plus",
            c(0x333337),
            15.,
        )
        .clicked()
            || (edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            self.host();
        }
        if label_button(
            ui,
            rect(x, top + 160., w, 48.),
            "Войти в комнату",
            "enter",
            PANEL,
            15.,
        )
        .clicked()
        {
            self.join();
        }
        let footer = r.bottom() - 18.;
        let status = self.status();
        if !status.is_empty() {
            limited(ui, rect(x, footer - 53., w, 30.), status, 12.5, false, DIM);
        }
        if !self.demo && ui.max_rect().width() >= 409. {
            return;
        }
        let build = rect(x, footer - 18., 131., 36.);
        if self.demo
            && hit(ui, "version", build)
                .on_hover_text("Показать демо комнаты с шестью участниками")
                .clicked()
        {
            self.notice = None;
            self.room = Some(Room::example());
        }
        text(
            ui,
            build.left_center(),
            if self.demo {
                concat!("v", env!("CARGO_PKG_VERSION"), " · Демо")
            } else {
                if self.prefs.internet {
                    concat!("v", env!("CARGO_PKG_VERSION"), " · Rust")
                } else {
                    "Локально"
                }
            },
            13.,
            false,
            DIM,
        );
        let update = rect(r.right() - 84., footer - 18., 84., 36.);
        if button(ui, "update", update, Color32::TRANSPARENT).clicked() {
            self.check_update();
        }
        icon(
            ui,
            "update",
            update.left_center() + vec2(10., 0.),
            14.,
            LIGHT,
        );
        text(
            ui,
            update.left_center() + vec2(25., 0.),
            "Обновить",
            13.,
            false,
            LIGHT,
        );
    }
    pub fn call_ui(&mut self, ui: &mut Ui, r: Rect) {
        let (x, y, w) = (r.left(), r.top(), r.width());
        let copy = rect(x, y, w, 46.);
        let response = button(ui, "copy", copy, Color32::TRANSPARENT)
            .on_hover_text("Скопировать ссылку на комнату");
        if response.clicked() {
            self.copy_invite();
        }
        let status = self.status().to_string();
        let room = self.room.as_mut().unwrap();
        let copied = status == "Ссылка скопирована";
        let action = if copied {
            "Скопировано"
        } else {
            "Ссылка"
        };
        let space = if copied { 115. } else { 75. };
        let name = room.title(&self.account.data);
        let saved = room.saved(&self.account.data).cloned();
        limited(
            ui,
            rect(x, y + 7., w - space - 8., 42.),
            &name,
            20.,
            true,
            INK,
        );
        icon(
            ui,
            "link",
            pos2(r.right() - space + 8., y + 28.),
            16.,
            LIGHT,
        );
        ui.painter().text(
            pos2(r.right(), y + 28.),
            Align2::RIGHT_CENTER,
            action,
            font(13., false),
            LIGHT,
        );
        let sy = y + 58.;
        let state = room.net.as_ref().map(|net| net.status());
        icon(
            ui,
            "signal",
            pos2(x + 7., sy),
            15.,
            if state
                .as_ref()
                .map_or(room.members.len() > 1, |s| s.path.is_some())
            {
                c(0xacd66e)
            } else {
                DIM
            },
        );
        let secs = if room.demo {
            866
        } else {
            room.start.elapsed().as_secs()
        };
        ui.painter().text(
            pos2(r.right(), sy),
            Align2::RIGHT_CENTER,
            format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60),
            font(13., false),
            DIM,
        );
        limited(
            ui,
            rect(x + 22., sy - 11., w - 85., 22.),
            if !status.is_empty() {
                &status
            } else if room.demo {
                "Демо · Напрямую · ICE UDP"
            } else if let Some(s) = &state {
                if s.path.is_some() {
                    "На связи"
                } else {
                    s.reason
                }
            } else if room.members.len() > 1 {
                "На связи · Локально"
            } else {
                "Комната открыта · Локально"
            },
            13.,
            false,
            DIM,
        );
        let mut leave = false;
        let area = rect(x, y + 87., w, (r.height() - 153.).max(0.));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            ScrollArea::vertical()
                .id_salt("members")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (i, m) in room.members.iter_mut().enumerate() {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
                        member(ui, rect, m, i, self.shot == 3 && i == 0);
                        if !m.me && self.account.signed() && m.id > 0 {
                            let name =
                                rect.with_max_x((rect.right() - 158.).max(rect.left() + 34.));
                            let res = ui
                                .interact(name, Id::new(("person", m.id)), Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if res.clicked() || res.secondary_clicked() {
                                self.account.menu = self
                                    .account
                                    .data
                                    .people
                                    .iter()
                                    .find(|p| p.slot == m.id)
                                    .cloned();
                                if self.account.menu.is_none() {
                                    self.account.message =
                                        Some("Аккаунт пока не подтверждён в комнате".into());
                                }
                            }
                        }
                    }
                    if let Some(s) = &saved {
                        let mut first = true;
                        for p in s
                            .members
                            .iter()
                            .filter(|m| m.key.is_empty() && m.id != self.account.data.me)
                        {
                            if first {
                                ui.add_space(12.);
                                ui.label(RichText::new("Вне звонка").color(DIM));
                                first = false;
                            }
                            let (row, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 34.),
                                Sense::hover(),
                            );
                            let label = if p.id == s.owner {
                                format!("{} · Владелец", p.name)
                            } else {
                                p.name.clone()
                            };
                            limited(
                                ui,
                                row.with_min_x(row.left() + 38.),
                                &label,
                                14.,
                                false,
                                DIM,
                            );
                        }
                    }
                });
        });
        if saved.is_none() && room.members.len() == 1 && area.height() > 100. {
            center(
                ui,
                area.translate(vec2(0., 22.)),
                if room.net.as_ref().is_some_and(|n| !n.host) {
                    "Подключение…"
                } else {
                    "Ждём собеседника"
                },
                13.,
                false,
                DIM,
            );
        }
        let bottom = r.bottom() - 60.;
        let panel = rect(x, bottom, w - 128., 60.);
        face(ui, panel, if room.mute { OFF } else { PANEL });
        let mic = rect(x, bottom, panel.width(), 33.);
        if hit(ui, "mic", mic).clicked() {
            room.mute = !room.mute;
        }
        let title = if room.mute {
            "Микрофон выкл."
        } else if self.prefs.radio && room.talking {
            "Вы говорите"
        } else if self.prefs.radio {
            "Микрофон"
        } else {
            "Микрофон вкл."
        };
        let col = if room.mute { RED } else { LIGHT };
        let wide = ui
            .painter()
            .layout_no_wrap(title.into(), font(14., true), col)
            .size()
            .x;
        let p = mic.center() - vec2((wide + 24.) / 2., -3.);
        microphone(ui, p + vec2(8., 0.), room.mute, col);
        text(ui, p + vec2(24., 0.), title, 14., true, col);
        let radio = rect(x, bottom + 33., panel.width(), 27.);
        if hit(ui, "radio", radio).clicked() {
            self.prefs.radio = !self.prefs.radio;
        }
        let caption = if self.prefs.radio {
            format!("Режим рации · {}", self.prefs.hotkey)
        } else {
            "Режим рации".into()
        };
        let wide = ui
            .painter()
            .layout_no_wrap(caption.clone(), font(11., false), LIGHT)
            .size()
            .x;
        let p = radio.center() - vec2((wide + 17.) / 2., 2.);
        fill(
            ui,
            rect(p.x, p.y - 5.5, 11., 11.),
            if self.prefs.radio { INK } else { c(0x606068) },
        );
        if self.prefs.radio {
            line(
                ui,
                &[p + vec2(2., 0.), p + vec2(5., 3.), p + vec2(9., -3.)],
                1.35,
                BG,
            );
        }
        text(ui, p + vec2(17., 0.), &caption, 11., false, LIGHT);
        let sound = rect(r.right() - 120., bottom, 54., 60.);
        if button(ui, "speaker", sound, if room.deaf { OFF } else { PANEL })
            .on_hover_text(if room.deaf {
                "Включить звук"
            } else {
                "Выключить звук"
            })
            .clicked()
        {
            room.deaf = !room.deaf;
        }
        icon(
            ui,
            if room.deaf { "quiet" } else { "speaker" },
            sound.center(),
            20.,
            if room.deaf { RED } else { INK },
        );
        let exit = rect(r.right() - 58., bottom, 58., 60.);
        if button(ui, "exit", exit, c(0x482327))
            .on_hover_text("Выйти из комнаты")
            .clicked()
        {
            leave = true;
        }
        icon(ui, "exit", exit.center(), 20., RED);
        if leave {
            self.room = None;
            self.notice = None;
        }
    }
}

fn microphone(ui: &Ui, at: Pos2, muted: bool, col: Color32) {
    icon(ui, "mic", at, 16., col);
    if muted {
        line(ui, &[at - vec2(8., 8.), at + vec2(8., 8.)], 1.6, RED);
    }
}

fn member(ui: &mut Ui, r: Rect, m: &mut Member, i: usize, show_slider: bool) {
    let y = r.center().y;
    let mut x = r.left();
    if m.symbol == "peer" {
        line(
            ui,
            &[pos2(x + 16., y - 39.), pos2(x + 16., y), pos2(x + 26., y)],
            1.25,
            c(0x9080a3),
        );
        x += 27.;
    }
    avatar(ui, i, x, y, 2.5);
    let right = r.right();
    let px = right - 12.;
    let speaking = !m.muted && m.level > 0.015;
    if speaking {
        for n in 0..5 {
            let h = (m.bars[n] * 22.).clamp(4., 23.);
            fill(
                ui,
                rect(px - 9. + 4. * n as f32, y - h / 2., 2., h),
                if m.level > 0.94 { c(0xff6347) } else { INK },
            );
        }
    } else {
        microphone(ui, pos2(px, y), m.muted, if m.muted { RED } else { DIM });
    }
    let track = rect(right - 156., y - 12., 76., 24.);
    let slider_id = ui.make_persistent_id(("volume", i));
    let visible = !m.me
        && (show_slider || ui.rect_contains_pointer(r) || ui.ctx().is_being_dragged(slider_id));
    if visible {
        let resp = ui
            .interact(track, slider_id, Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        if let Some(p) = resp.interact_pointer_pos() {
            m.volume = (((p.x - track.left() - 4.) / (track.width() - 8.) * 150.).round() as i32)
                .clamp(0, 150);
        }
        if resp.double_clicked() {
            m.volume = 100;
        }
        let dx = 4. + (track.width() - 8.) * m.volume as f32 / 150.;
        fill(
            ui,
            rect(track.left(), y - 1.5, track.width(), 3.),
            c(0x39393f),
        );
        fill(ui, rect(track.left(), y - 1.5, dx, 3.), c(0xdddde2));
        fill(ui, rect(track.left() + dx - 4., y - 6.5, 8., 13.), INK);
        text(
            ui,
            pos2(track.right() + 6., y),
            &format!("{}%", m.volume),
            12.,
            false,
            LIGHT,
        );
    }
    let avail = (if visible {
        track.left() - 8.
    } else {
        right - 27.
    }) - x
        - 45.;
    let area = rect(x + 45., y - 19., avail, 21.);
    let name = limited(
        ui,
        area.with_max_x(area.right() - if m.me { 28. } else { 0. }),
        &m.name,
        15.,
        speaking,
        if speaking { INK } else { c(0xd3d3d3) },
    );
    if m.me {
        text(ui, pos2(name.right() + 8., y - 8.), "вы", 13., false, DIM);
    }
    let muted = if m.symbol == "peer" {
        c(0x9d8db4)
    } else {
        c(0x86868c)
    };
    let gap = if m.symbol.is_empty() { 0. } else { 18. };
    icon(ui, m.symbol, pos2(x + 51., y + 10.), 13., muted);
    limited(
        ui,
        rect(x + 45. + gap, y, avail - gap, 20.),
        &m.route,
        12.,
        false,
        muted,
    );
}

fn resize(ui: &Ui, r: Rect) {
    use ResizeDirection::*;
    let Some(p) = ui.ctx().pointer_hover_pos() else {
        return;
    };
    let dir = match (
        p.x < 5.,
        p.x > r.width() - 5.,
        p.y < 5.,
        p.y > r.height() - 5.,
    ) {
        (true, _, true, _) => NorthWest,
        (_, true, true, _) => NorthEast,
        (true, _, _, true) => SouthWest,
        (_, true, _, true) => SouthEast,
        (true, _, _, _) => West,
        (_, true, _, _) => East,
        (_, _, true, _) => North,
        (_, _, _, true) => South,
        _ => return,
    };
    ui.ctx().set_cursor_icon(match dir {
        North | South => CursorIcon::ResizeVertical,
        East | West => CursorIcon::ResizeHorizontal,
        NorthWest | SouthEast => CursorIcon::ResizeNwSe,
        _ => CursorIcon::ResizeNeSw,
    });
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

pub(crate) fn avatar(ui: &Ui, i: usize, x: f32, y: f32, scale: f32) {
    let (color, bits) = crate::avatars::ART[i % 6];
    for (n, &b) in bits.iter().enumerate() {
        if b == b'0' {
            continue;
        }
        fill(
            ui,
            rect(
                x + 4. + (n % 10) as f32 * scale,
                y - scale * 4.5 + (n / 10) as f32 * scale,
                scale,
                scale,
            ),
            if b == b'1' { c(color) } else { c(0xf5f5f5) },
        );
    }
}
