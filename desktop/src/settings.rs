use crate::{App, audio, paint::*};
use eframe::egui::*;

fn switch(ui: &Ui, r: Rect, title: &str, note: &str, value: &mut bool, enabled: bool) {
    let response = if enabled {
        Some(hit(ui, title, r))
    } else {
        None
    };
    if response.is_some_and(|s| s.clicked()) {
        *value = !*value;
    }
    let y = r.center().y;
    limited(
        ui,
        rect(r.left(), y - 20., r.width() - LARGE, 20.),
        title,
        BODY,
        false,
        if enabled { INK } else { DIM },
    );
    limited(
        ui,
        rect(r.left(), y + S, r.width() - LARGE, L),
        note,
        SMALL,
        false,
        DIM,
    );
    let track = rect(r.right() - CONTROL, y - 12., CONTROL, 24.);
    fill(ui, track, if *value { INK } else { HOVER });
    fill(
        ui,
        rect(track.left() + if *value { 20. } else { S }, y - M, L, L),
        if *value { PANEL } else { DIM },
    );
}
impl App {
    pub fn options(&mut self, ui: &mut Ui, r: Rect) {
        let mut close = false;
        let area = r.with_max_y(r.bottom() - if self.status().is_empty() { 56. } else { 80. });
        let mut popup = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .id_salt("sound-settings")
                .show(ui, |ui| {
                    let w = ui.available_width();
                    let (box_, _) = ui.allocate_exact_size(
                        vec2(w, if self.prefs.internet { 1040. } else { 912. }),
                        Sense::hover(),
                    );
                    let (x, y) = (box_.left(), box_.top());
                    let ny = y + if self.prefs.internet { 792. } else { 664. };
                    text(ui, pos2(x, ny), "Уведомления", SUBTITLE, true, INK);
                    switch(
                        ui,
                        rect(x, ny + 16., w, LARGE),
                        "Сообщения",
                        "Всплывающее окно без звука",
                        &mut self.prefs.notify_chat,
                        true,
                    );
                    switch(
                        ui,
                        rect(x, ny + 72., w, LARGE),
                        "Показывать текст сообщений",
                        "До двух строк в уведомлении",
                        &mut self.prefs.preview_chat,
                        self.prefs.notify_chat,
                    );
                    switch(
                        ui,
                        rect(x, ny + 128., w, LARGE),
                        "Приглашения",
                        "Всплывающее окно без звука",
                        &mut self.prefs.notify_invites,
                        true,
                    );
                    switch(
                        ui,
                        rect(x, ny + 184., w, LARGE),
                        "Сворачивать в трей",
                        "Крестик закрывает приложение",
                        &mut self.prefs.to_tray,
                        true,
                    );
                    let back = rect(x, y, 120., CONTROL);
                    if button(ui, "back", back, Color32::TRANSPARENT).clicked() {
                        close = true;
                    }
                    icon(ui, "back", pos2(x + 8., y + 20.), 16., INK);
                    text(ui, pos2(x + 24., y + 20.), "Настройки", SMALL, false, INK);
                    text(ui, pos2(x, y + 56.), "Звук", TITLE, true, INK);
                    for (idx, (kind, title)) in [
                        ("mic", "Устройство ввода"),
                        ("speaker", "Устройство вывода"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let ty = y + 88. + 72. * idx as f32;
                        icon(ui, kind, pos2(x + M, ty), 14., INK);
                        text(ui, pos2(x + 24., ty), title, SMALL, false, DIM);
                        let field = rect(x, ty + L, w - 104., CONTROL);
                        let active = if idx == 0 {
                            &self.prefs.input
                        } else {
                            &self.prefs.output
                        };
                        if button(ui, title, field, PANEL).clicked() {
                            self.picker = if self.picker == Some(idx) {
                                None
                            } else {
                                Some(idx)
                            };
                        }
                        if self.picker == Some(idx) {
                            popup = Some((idx, field));
                        }
                        let value = if active.is_empty() {
                            default_label()
                        } else {
                            active
                        };
                        limited(
                            ui,
                            rect(x + M, field.top(), field.width() - CONTROL, CONTROL),
                            value,
                            SMALL,
                            false,
                            INK,
                        );
                        icon(ui, "down", field.right_center() - vec2(L, 0.), L, INK);
                        let test = rect(field.right() + M, field.top(), 96., CONTROL);
                        let running = self.test.as_ref().is_some_and(|t| t.input == (idx == 0));
                        if button(ui, kind, test, PANEL)
                            .on_hover_text(if idx == 0 {
                                "Проверить микрофон"
                            } else {
                                "Проверить звук"
                            })
                            .clicked()
                        {
                            if running {
                                self.test = None;
                            } else {
                                self.test = audio::Test::start(idx == 0, active);
                                if self.test.is_none() {
                                    self.message("Не удалось открыть устройство");
                                }
                            }
                        }
                        let (symbol, caption) = if running {
                            ("stop", "Стоп")
                        } else {
                            ("play", "Проверить")
                        };
                        let offset = if running { 24. } else { 32. };
                        icon(ui, symbol, test.center() - vec2(offset, 0.), 12., INK);
                        center(ui, test.translate(vec2(8., 0.)), caption, 12., true, INK);
                        if idx == 0 && running {
                            let level = self.test.as_ref().map_or(0., audio::Test::peak);
                            fill(
                                ui,
                                rect(x, field.bottom() + S, field.width() * level, S),
                                if level > 0.95 { RED } else { INK },
                            );
                        }
                    }
                    switch(
                        ui,
                        rect(x, y + 224., w, LARGE),
                        "Шумоподавление",
                        "RNNoise · убирает фоновый шум",
                        &mut self.prefs.filters,
                        true,
                    );
                    switch(
                        ui,
                        rect(x, y + 272., w, LARGE),
                        "Усиление микрофона",
                        "Делает тихую речь громче",
                        &mut self.prefs.gain,
                        true,
                    );
                    text(ui, pos2(x, y + 340.), "Клавиша рации", BODY, false, INK);
                    text(
                        ui,
                        pos2(x, y + 360.),
                        "Удерживайте, чтобы говорить",
                        SMALL,
                        false,
                        DIM,
                    );
                    let key = rect(x + w - CALL, y + 328., CALL, CONTROL);
                    if button(ui, "hotkey", key, PANEL).clicked() {
                        self.editing_key = !self.editing_key;
                    }
                    center(
                        ui,
                        key,
                        if self.editing_key {
                            "…"
                        } else {
                            &self.prefs.hotkey
                        },
                        14.,
                        true,
                        INK,
                    );
                    text(
                        ui,
                        pos2(x, y + 384.),
                        if self.editing_key {
                            "Нажмите клавишу или Esc для отмены."
                        } else {
                            "Для замены нажмите на клавишу справа."
                        },
                        12.,
                        false,
                        DIM,
                    );
                    switch(
                        ui,
                        rect(x, y + 400., w, LARGE),
                        "Интернет",
                        "При отключении — только на этом ПК",
                        &mut self.prefs.internet,
                        self.room.is_none(),
                    );
                    let mode = self
                        .room
                        .as_ref()
                        .and_then(|r| r.net.as_ref())
                        .map_or(self.prefs.connection, |n| n.status().mode);
                    let editable = self.room.is_none() && self.prefs.internet;
                    {
                        use zvonilka_net::Mode;
                        for (idx, m) in [Mode::Auto, Mode::NoTurn, Mode::DirectOnly]
                            .into_iter()
                            .enumerate()
                        {
                            let width = (w - 8.) / 3.;
                            let name = if m == Mode::Auto {
                                "Авто"
                            } else {
                                m.label()
                            };
                            let bg = if m == mode { HOVER } else { PANEL };
                            if label_button(
                                ui,
                                rect(x + idx as f32 * (width + 4.), y + 456., width, COMPACT),
                                name,
                                "",
                                bg,
                                12.,
                            )
                            .clicked()
                                && editable
                            {
                                self.prefs.connection = m;
                            }
                        }
                    }
                    let hint = if self.room.is_some() {
                        "Для смены режима выйдите из комнаты"
                    } else {
                        match mode {
                            zvonilka_net::Mode::Auto => "Приоритет у прямого соединения",
                            zvonilka_net::Mode::NoTurn => "Резервный канал — WebSocket",
                            zvonilka_net::Mode::DirectOnly => "Без передачи звука через серверы",
                        }
                    };
                    text(ui, pos2(x, y + 500.), hint, 12., false, DIM);
                    text(
                        ui,
                        pos2(x, y + 528.),
                        "Диагностика связи",
                        SUBTITLE,
                        true,
                        INK,
                    );
                    text(
                        ui,
                        pos2(x, y + 552.),
                        if self.prefs.internet {
                            "Канал и счётчики звука во время звонка."
                        } else {
                            "Проверка локального соединения."
                        },
                        SMALL,
                        false,
                        DIM,
                    );
                    text(
                        ui,
                        pos2(x, y + 568.),
                        "Без звука, имён, IP-адресов и ссылок.",
                        SMALL,
                        false,
                        DIM,
                    );
                    let half = (w - 8.) / 2.;
                    if label_button(
                        ui,
                        rect(x, y + 592., half, 40.),
                        "Проверить сеть",
                        "",
                        PANEL,
                        SMALL,
                    )
                    .clicked()
                    {
                        if let Some(net) = self.room.as_ref().and_then(|r| r.net.as_ref()) {
                            let s = net.status();
                            self.report = net.report();
                            self.message(format!(
                                "{} · отправлено {} · принято {}",
                                s.label(),
                                s.sent,
                                s.received
                            ));
                        } else if self.prefs.internet {
                            self.message("Для проверки войдите в комнату");
                        } else {
                            self.report = crate::room::check();
                            self.message(self.report.clone());
                        }
                    }
                    if label_button(
                        ui,
                        rect(x + half + 8., y + 592., half, 40.),
                        "Копировать отчёт",
                        "",
                        PANEL,
                        SMALL,
                    )
                    .clicked()
                    {
                        if let Some(net) = self.room.as_ref().and_then(|r| r.net.as_ref()) {
                            self.report = net.report();
                        }
                        if self.report.is_empty() {
                            self.message("Сначала выполните проверку");
                        } else {
                            ui.ctx().copy_text(self.report.clone());
                            self.message("Отчёт скопирован");
                        }
                    }
                    if self.prefs.internet {
                        switch(
                            ui,
                            rect(x, y + 640., w, LARGE),
                            "Делиться данными аналитики",
                            "С участниками в этом и будущих звонках",
                            &mut self.prefs.analytics,
                            true,
                        );
                        let journal = self
                            .room
                            .as_ref()
                            .and_then(|r| r.net.as_ref())
                            .map(|n| n.journal.clone());
                        let info = if let Some(log) = &journal {
                            log.share(self.prefs.analytics);
                            match log.peer_count() {
                                0 => "Пока доступны только ваши данные".to_owned(),
                                count => format!("Событий от участников · {count}"),
                            }
                        } else {
                            "Сохранение доступно во время звонка".to_owned()
                        };
                        limited(ui, rect(x, y + 696., w, 20.), &info, SMALL, false, DIM);
                        if label_button(
                            ui,
                            rect(x, y + 720., w, 40.),
                            "Сохранить журнал",
                            "",
                            PANEL,
                            14.,
                        )
                        .clicked()
                            && self.saving.is_none()
                        {
                            if let Some(log) = journal {
                                self.saving = Some(std::thread::spawn(move || {
                                    let dir = downloads()?;
                                    save(&dir, &log.export())
                                }));
                            } else {
                                self.message("Сначала войдите в комнату");
                            }
                        }
                    }
                });
        });
        if let Some((idx, field)) = popup {
            let above = field.bottom() + 154. > r.bottom();
            let pop = Area::new(Id::new("devices"))
                .order(Order::Foreground)
                .fixed_pos(if above {
                    field.left_top()
                } else {
                    field.left_bottom()
                })
                .pivot(if above {
                    Align2::LEFT_BOTTOM
                } else {
                    Align2::LEFT_TOP
                })
                .show(ui.ctx(), |ui| {
                    Frame::NONE.fill(PANEL).show(ui, |ui| {
                        ui.set_width(field.width());
                        ScrollArea::vertical().max_height(150.).show(ui, |ui| {
                            for (i, name) in std::iter::once("")
                                .chain(self.devices[idx].iter().map(String::as_str))
                                .enumerate()
                            {
                                let (r, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), COMPACT),
                                    Sense::hover(),
                                );
                                let response = hit(ui, ("choice", i), r);
                                if response.hovered() {
                                    fill(ui, r, HOVER);
                                }
                                limited(
                                    ui,
                                    r.shrink2(vec2(M, 0.)),
                                    if name.is_empty() {
                                        default_label()
                                    } else {
                                        name
                                    },
                                    SMALL,
                                    false,
                                    INK,
                                );
                                if response.clicked() {
                                    if idx == 0 {
                                        self.prefs.input = name.into();
                                    } else {
                                        self.prefs.output = name.into();
                                    }
                                    self.picker = None;
                                    self.test = None;
                                }
                            }
                        });
                    });
                });
            if pop.response.clicked_elsewhere() && !ui.rect_contains_pointer(field) {
                self.picker = None;
            }
        }
        limited(
            ui,
            rect(r.left(), r.bottom() - 80., r.width(), 24.),
            self.status(),
            12.,
            false,
            DIM,
        );
        if label_button(
            ui,
            rect(r.left(), r.bottom() - LARGE, r.width(), LARGE),
            "Готово",
            "",
            HOVER,
            SUBTITLE,
        )
        .clicked()
        {
            close = true;
        }
        if close {
            self.switch_settings();
        }
    }
}
fn default_label() -> &'static str {
    if cfg!(windows) {
        "По умолчанию в Windows"
    } else {
        "По умолчанию"
    }
}

#[cfg(windows)]
fn downloads() -> std::io::Result<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
    };
    let mut path = null_mut();
    // The shell allocates a terminated wide string even for redirected folders.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut path);
        if hr < 0 || path.is_null() {
            CoTaskMemFree(path.cast());
            return Err(std::io::Error::from_raw_os_error(hr));
        }
        let mut len = 0;
        while *path.add(len) != 0 {
            len += 1;
        }
        let dir = OsString::from_wide(std::slice::from_raw_parts(path, len));
        CoTaskMemFree(path.cast());
        Ok(dir.into())
    }
}
#[cfg(not(windows))]
fn downloads() -> std::io::Result<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(|p| std::path::PathBuf::from(p).join("Downloads"))
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
}
fn save(dir: &std::path::Path, json: &str) -> std::io::Result<()> {
    use std::{
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut file = std::fs::File::create_new(dir.join(format!("Zvonilka-{stamp}.json")))?;
    file.write_all(json.as_bytes())?;
    file.sync_all()
}
#[test]
fn saves_call_json() {
    assert!(downloads().unwrap().is_absolute());
    let dir = std::env::temp_dir().join(format!("zvonilka-log-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    save(&dir, "{}").unwrap();
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
