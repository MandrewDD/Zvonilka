use crate::{
    App,
    paint::*,
    room::{Member, Room},
};
use eframe::egui::*;

impl App {
    pub fn header(&mut self, ui: &mut Ui, r: Rect) {
        let right = r.right() - M;
        let drag = ui.interact(
            rect(S, S, right - 3. * COMPACT - S, CONTROL),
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
        let compact =
            self.account.signed() && !self.settings && !self.account.open && r.width() <= 610.;
        if compact {
            let toggle = rect(M, M, COMPACT, COMPACT);
            if button(ui, "navigation", toggle, Color32::TRANSPARENT)
                .on_hover_text("Контакты и комнаты")
                .clicked()
            {
                self.drawer = !self.drawer;
            }
            if self.drawer {
                icon(ui, "close", toggle.center(), L, INK)
            } else {
                for y in [18., 24., 30.] {
                    line(ui, &[pos2(L, y), pos2(COMPACT, y)], 1.5, INK)
                }
                if !self.account.data.invites.is_empty() {
                    ui.painter().circle_filled(pos2(36., 12.), S, GREEN);
                }
            }
        } else {
            icon(ui, "logo", pos2(28., 24.), 24., INK);
        }
        text(ui, pos2(48., 24.), "Звонилка", SUBTITLE, true, INK);
        let gear = rect(120., M, COMPACT, COMPACT);
        if button(ui, "gear", gear, Color32::TRANSPARENT)
            .on_hover_text("Настройки")
            .clicked()
        {
            self.drawer = false;
            self.switch_settings();
        }
        icon(ui, "gear", gear.center(), L, INK);
        for (i, (kind, command, desc)) in [
            ("close", ViewportCommand::Close, "Закрыть"),
            ("max", ViewportCommand::Maximized(!max), "Развернуть"),
            ("min", ViewportCommand::Minimized(true), "Свернуть"),
        ]
        .iter()
        .enumerate()
        {
            let area = rect(right - COMPACT * (i + 1) as f32, M, COMPACT, COMPACT);
            if button(ui, kind, area, Color32::TRANSPARENT)
                .on_hover_text(*desc)
                .clicked()
            {
                #[cfg(windows)]
                if *kind == "min" && self.prefs.to_tray && self.tray.hide() {
                    continue;
                }
                ui.ctx().send_viewport_cmd(command.clone());
            }
            icon(ui, kind, area.center(), L, INK);
        }
        if !self.demo
            && (self.account.signed() || self.room.is_some() || self.settings)
            && r.width() >= 416.
        {
            text(
                ui,
                pos2(160., 24.),
                concat!("v", env!("CARGO_PKG_VERSION")),
                12.,
                false,
                DIM,
            );
            if label_button(
                ui,
                rect(208., M, 96., COMPACT),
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
        let top = r.top() + ((r.height() - 200.) / 2.).min(r.height() - 264.).max(S);
        if zvonilka_net::account::enabled() && (!self.demo || self.capture.is_some()) {
            text(ui, pos2(x, top + L), "Временный ник", BODY, false, INK);
            center(ui, rect(x, top, w, COMPACT), "или", SMALL, false, DIM);
            if label_button(
                ui,
                rect(r.right() - 120., top, 120., COMPACT),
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
            text(ui, pos2(x, top + L), "Имя пользователя", 14., false, INK);
        }
        let name_area = rect(x, top + COMPACT, w, LARGE);
        fill(ui, name_area, PANEL);
        icon(
            ui,
            "person",
            name_area.left_center() + vec2(L, 0.),
            16.,
            DIM,
        );
        let edit = ui.put(
            name_area
                .shrink2(vec2(0., S))
                .with_min_x(x + COMPACT)
                .with_max_x(x + w - M),
            TextEdit::singleline(&mut self.prefs.name)
                .font(font(BODY, false))
                .text_color(INK)
                .hint_text(RichText::new("Ноу нейм").color(DIM).font(font(14., false)))
                .desired_width(w - CONTROL)
                .frame(false)
                .vertical_align(Align::Center)
                .char_limit(24),
        );
        if ui.rect_contains_pointer(name_area) && ui.input(|i| i.pointer.primary_clicked()) {
            edit.request_focus();
        }
        if label_button(
            ui,
            rect(x, top + 96., w, LARGE),
            "Создать комнату",
            "plus",
            HOVER,
            SUBTITLE,
        )
        .clicked()
            || (edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            self.host();
        }
        if label_button(
            ui,
            rect(x, top + 152., w, LARGE),
            "Войти в комнату",
            "enter",
            PANEL,
            SUBTITLE,
        )
        .clicked()
        {
            self.join();
        }
        let footer = r.bottom() - L;
        let status = self.status();
        if !status.is_empty() {
            limited(
                ui,
                rect(x, footer - 48., w, COMPACT),
                status,
                SMALL,
                false,
                DIM,
            );
        }
        let build = rect(x, footer - L, 136., COMPACT);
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
            SMALL,
            false,
            DIM,
        );
        let update = rect(r.right() - 88., footer - L, 88., COMPACT);
        if button(ui, "update", update, Color32::TRANSPARENT).clicked() {
            self.check_update();
        }
        icon(ui, "update", update.left_center() + vec2(M, 0.), 14., INK);
        text(
            ui,
            update.left_center() + vec2(24., 0.),
            "Обновить",
            SMALL,
            false,
            INK,
        );
    }
    pub fn call_ui(&mut self, ui: &mut Ui, r: Rect) {
        let (x, y, w) = (r.left(), r.top(), r.width());
        let copy = rect(x, y, w, CONTROL);
        let response = hit(ui, "copy", copy).on_hover_text("Скопировать ссылку на комнату");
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
        let space = if copied { 104. } else { 72. };
        let name = room.title(&self.account.data);
        let saved = room.saved(&self.account.data).cloned();
        limited(
            ui,
            rect(x, y, w - space - M, CONTROL),
            &name,
            20.,
            true,
            INK,
        );
        icon(ui, "link", pos2(r.right() - space + 8., y + 20.), 16., INK);
        ui.painter().text(
            pos2(r.right(), y + 20.),
            Align2::RIGHT_CENTER,
            action,
            font(SMALL, false),
            INK,
        );
        let sy = y + LARGE;
        let state = room.net.as_ref().map(|net| net.status());
        icon(
            ui,
            "signal",
            pos2(x + 7., sy),
            SUBTITLE,
            if state
                .as_ref()
                .map_or(room.members.len() > 1, |s| s.path.is_some())
            {
                GREEN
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
            font(SMALL, false),
            DIM,
        );
        limited(
            ui,
            rect(x + 24., sy - M, w - 88., L),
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
            SMALL,
            false,
            DIM,
        );
        let mut leave = false;
        let top = y + 72.;
        let area = rect(
            x - M,
            top,
            w + L,
            r.bottom() - top - CALL - M - if self.prefs.radio { CONTROL } else { 0. },
        );
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            ScrollArea::vertical()
                .id_salt("members")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (i, m) in room.members.iter_mut().enumerate() {
                        if i > 0 {
                            ui.add_space(S)
                        }
                        let (rect, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), LARGE), Sense::hover());
                        let interactive = !m.me && self.account.signed() && m.id > 0;
                        let data = &self.account.data;
                        let profile = if m.me {
                            Some(&data.me)
                        } else {
                            data.people.iter().find(|p| p.slot == m.id).map(|p| &p.id)
                        };
                        if member(
                            ui,
                            rect,
                            m,
                            i,
                            self.shot == 3 && i == 0,
                            interactive,
                            profile.and_then(|id| data.avatars.get(id)),
                        ) {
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
                    if let Some(s) = &saved {
                        let mut first = true;
                        for p in s
                            .members
                            .iter()
                            .filter(|m| m.key.is_empty() && m.id != self.account.data.me)
                        {
                            if first {
                                ui.add_space(L);
                                ui.label(RichText::new("Вне звонка").color(DIM));
                                first = false;
                            }
                            let (row, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), COMPACT),
                                Sense::hover(),
                            );
                            let label = if p.id == s.owner {
                                format!("{} · Владелец", p.name)
                            } else {
                                p.name.clone()
                            };
                            limited(
                                ui,
                                row.with_min_x(row.left() + CONTROL),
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
                SMALL,
                false,
                DIM,
            );
        }
        let side = if ui.max_rect().width() <= 420. {
            LARGE
        } else {
            CALL
        };
        let bottom = r.bottom() - CALL;
        let panel = rect(x, bottom, w - 2. * (side + M), CALL);
        let now = ui.input(|i| i.time);
        let key = &self.prefs.hotkey;
        let caption = if self.prefs.radio {
            format!("Режим рации — {key}")
        } else {
            "Режим рации".into()
        };
        let width = ui
            .painter()
            .layout_no_wrap(caption.clone(), font(SMALL, false), INK)
            .size()
            .x
            .min(panel.width() - CALL);
        let label = rect(panel.center().x - width / 2., bottom + 28., width, 24.);
        let check = Rect::from_center_size(label.left_center() - vec2(10., 0.), Vec2::splat(12.));
        let mic = hit(ui, "mic", panel);
        let radio = hit(ui, "radio", label.union(check).expand(S));
        if radio.clicked() {
            self.prefs.radio = !self.prefs.radio;
        } else if mic.clicked() {
            room.mute = !room.mute;
        }
        let waiting = self.prefs.radio && !room.talking;
        let rim = if room.mute || waiting {
            RED_LINE
        } else {
            GREEN_LINE
        };
        let col = if room.mute { RED } else { GREEN };
        fill(
            ui,
            panel,
            if room.mute {
                OFF
            } else if mic.is_pointer_button_down_on() {
                SIDE
            } else if mic.hovered() || radio.hovered() {
                HOVER
            } else {
                PANEL
            },
        );
        if !room.mute {
            room.spectrum.paint(ui, panel.shrink(1.), now)
        }
        ui.painter()
            .rect_stroke(panel, 0, Stroke::new(1_f32, rim), StrokeKind::Inside);
        let title = if room.mute {
            "Микрофон выкл."
        } else if !self.prefs.radio {
            "Микрофон вкл."
        } else if waiting {
            "Микрофон"
        } else {
            "Вы говорите"
        };
        let narrow = panel.width() <= 224.;
        microphone(
            ui,
            if narrow {
                pos2(x + 12., bottom + 18.)
            } else {
                pos2(x + 24., bottom + COMPACT)
            },
            room.mute,
            col,
        );
        center(
            ui,
            rect(x, bottom + M, panel.width(), 20.),
            title,
            BODY,
            false,
            col,
        );
        let caption_color = if !self.prefs.radio {
            INK
        } else if room.mute || waiting {
            RED
        } else {
            GREEN
        };
        limited(ui, label, &caption, SMALL, false, caption_color);
        if radio.hovered() || radio.has_focus() {
            line(
                ui,
                &[
                    label.left_bottom() - vec2(0., S),
                    label.right_bottom() - vec2(0., S),
                ],
                1.,
                caption_color,
            )
        }
        if self.prefs.radio {
            fill(ui, check, INK);
            line(
                ui,
                &[
                    check.min + vec2(2., 6.),
                    check.min + vec2(5., 9.),
                    check.min + vec2(10., 3.),
                ],
                1.5,
                BG,
            );
        } else {
            ui.painter()
                .rect_stroke(check, 0, Stroke::new(1_f32, DIM), StrokeKind::Inside);
        }
        if waiting && !room.mute && room.spectrum.hint(now) {
            let mut hint = rect(panel.left(), bottom - M - COMPACT, panel.width(), COMPACT);
            let prompt = format!("Удерживайте {key}, чтобы говорить.");
            if hint.width() < 240.
                || ui
                    .painter()
                    .layout_no_wrap(prompt.clone(), font(SMALL, false), INK)
                    .size()
                    .x
                    > hint.width()
            {
                hint.max.x = r.right()
            }
            center(
                ui,
                hint.with_max_y(hint.top() + L),
                "Вас не слышно в режиме рации.",
                SMALL,
                false,
                RED,
            );
            center(
                ui,
                hint.with_min_y(hint.top() + L),
                &prompt,
                SMALL,
                false,
                DIM,
            );
        }
        let sound = rect(panel.right() + M, bottom, side, CALL);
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
        let exit = rect(r.right() - side, bottom, side, CALL);
        if button(ui, "exit", exit, OFF)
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

fn member(
    ui: &mut Ui,
    r: Rect,
    m: &mut Member,
    i: usize,
    show_slider: bool,
    interactive: bool,
    portrait: Option<&String>,
) -> bool {
    let y = r.center().y;
    let row = r.shrink2(vec2(M, 0.));
    let right = row.right();
    let compact = r.width() <= 368.;
    let reserve = if m.me {
        0.
    } else if compact {
        CALL + M
    } else {
        2. * CALL + M
    };
    let who = row.with_max_x(right - COMPACT - reserve);
    let response = if interactive {
        Some(hit(ui, ("person", m.id), who))
    } else {
        None
    };
    let slider_id = ui.make_persistent_id(("volume", m.id, i));
    let visible = !m.me
        && (show_slider
            || ui.rect_contains_pointer(r)
            || ui.ctx().is_being_dragged(slider_id)
            || response.as_ref().is_some_and(Response::has_focus));
    if visible {
        fill(ui, r, PANEL)
    }
    let mut x = row.left();
    let peer = m.symbol == "peer";
    if peer {
        line(
            ui,
            &[pos2(x + 12., y - 36.), pos2(x + 12., y), pos2(x + 28., y)],
            1.,
            PEER,
        );
        x += COMPACT;
    }
    crate::pictures::avatar(ui, portrait, i, x, y, 24.);
    let speaking = !m.muted && m.level > 0.015;
    let name_area = rect(x + COMPACT, y - 20., who.right() - x - COMPACT, 20.);
    let name = limited(
        ui,
        name_area.with_max_x(name_area.right() - if m.me { 24. } else { 0. }),
        &m.name,
        SUBTITLE,
        true,
        INK,
    );
    if m.me {
        text(ui, pos2(name.right() + M, y - 9.), "вы", SMALL, false, DIM);
    }
    let color = if peer { PEER } else { DIM };
    let mut route = rect(x + COMPACT, y + S, name_area.width(), L);
    if !m.symbol.is_empty() {
        icon(ui, m.symbol, route.left_center() + vec2(M, 0.), L, color);
        route.min.x += L + S;
    }
    limited(ui, route, &m.route, SMALL, false, color);
    if visible {
        let slot = rect(who.right() + M, r.top(), reserve - M, LARGE);
        let (track, number) = if compact {
            (
                slot.with_min_y(slot.top() + L),
                slot.with_max_y(slot.top() + L),
            )
        } else {
            (
                slot.with_max_x(slot.right() - LARGE),
                slot.with_min_x(slot.right() - CONTROL),
            )
        };
        let res = ui
            .interact(track, slider_id, Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        let start = track.left() + S;
        let span = track.width() - M;
        if let Some(p) = res.interact_pointer_pos() {
            m.volume = (((p.x - start) / span * 150.).round() as i32).clamp(0, 150);
        }
        if res.double_clicked() {
            m.volume = 100
        }
        let dy = track.center().y;
        let dx = S + span * m.volume as f32 / 150.;
        fill(ui, rect(track.left(), dy - 2., track.width(), S), HOVER);
        fill(ui, rect(track.left(), dy - 2., dx, S), INK);
        fill(ui, rect(track.left() + dx - S, dy - 6., M, 12.), INK);
        center(ui, number, &format!("{}%", m.volume), SMALL, false, DIM);
    }
    let at = pos2(right - 12., y);
    if speaking {
        for (n, bar) in m.bars.iter().enumerate() {
            let h = (bar * 22.).clamp(S, 22.);
            fill(ui, rect(at.x - 9. + S * n as f32, y - h / 2., 2., h), INK);
        }
    } else {
        microphone(ui, at, m.muted, if m.muted { RED } else { DIM })
    }
    response.is_some_and(|r| r.clicked() || r.secondary_clicked())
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
                x + (n % 10) as f32 * scale,
                y - scale * 4.5 + (n / 10) as f32 * scale,
                scale,
                scale,
            ),
            if b == b'1' { c(color) } else { INK },
        );
    }
}
