use crate::{App, account::protect, paint::*};
use eframe::egui::*;
use std::{collections::HashMap, io, path::PathBuf, time::Instant};
use zvonilka_net::{account::Person, chat::Chat};

fn path(id: &str) -> io::Result<PathBuf> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(test)]
    return Ok(std::env::temp_dir().join(format!("zvonilka-test-{}-{id}.dat", std::process::id())));
    #[cfg(not(test))]
    Ok(crate::Preferences::path()
        .ok_or(io::ErrorKind::NotFound)?
        .with_file_name(format!("chat-{id}.dat")))
}
fn save(chat: &Chat) -> io::Result<()> {
    let file = path(&chat.me)?;
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(&tmp, protect(&serde_json::to_vec(chat)?, true)?)?;
    std::fs::rename(tmp, file)
}
fn load(id: &str) -> io::Result<Chat> {
    match std::fs::read(path(id)?) {
        Ok(bytes) => {
            let chat: Chat = serde_json::from_slice(&protect(&bytes, false)?)?;
            if chat.me != id {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(chat)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let chat = Chat::new(id).ok_or(io::ErrorKind::InvalidInput)?;
            save(&chat)?;
            Ok(chat)
        }
        Err(e) => Err(e),
    }
}

#[derive(Default)]
pub struct Chats {
    pub photos: HashMap<String, String>,
    showing: Option<String>,
    pub state: Option<Chat>,
    #[cfg(windows)]
    pub alerts: crate::message_notice::Queue,
    search: Option<(String, String)>,
    context: HashMap<String, (&'static str, String, String)>,
    confirm: Option<(&'static str, String, String, bool)>,
    drafts: HashMap<String, String>,
    pub error: Option<String>,
}
impl Chats {
    pub fn sync(&mut self, me: &str, response: &serde_json::Value) -> io::Result<bool> {
        let fresh = self.state.as_ref().is_none_or(|c| c.me != me);
        if fresh {
            self.state = None;
            self.drafts.clear();
            self.photos.clear();
            self.showing = None;
            self.context.clear();
            self.confirm = None;
            self.search = None;
            #[cfg(windows)]
            self.alerts.clear();
            self.state = Some(load(me)?);
        }
        if !response.is_object() {
            if !fresh {
                self.error = Some("Чат временно недоступен".into());
            }
            return Ok(fresh);
        }
        if self.error.as_deref() == Some("Чат временно недоступен") {
            self.error = None;
        }
        let state = self.state.as_mut().unwrap();
        let sending = state.pending();
        if !sending && response["inbox"].as_array().is_some_and(|x| x.is_empty()) {
            return Ok(false);
        }
        let mut next = state.clone();
        let changed = next.merge(response);
        if changed {
            save(&next)?;
            cleanup(state, &next);
            #[cfg(windows)]
            for l in next.lines.iter().filter(|l| l.unread && !l.deleted) {
                if !state
                    .lines
                    .iter()
                    .any(|old| old.id == l.id && old.peer == l.peer && !old.mine)
                {
                    self.alerts.enqueue(&l.peer, &l.id);
                }
            }
        }
        *state = next;
        Ok(changed)
    }
    pub fn unread(&self, id: &str) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.lines.iter().any(|l| l.peer == id && l.unread))
    }
    pub fn others(&self, book: &[Person]) -> Vec<Person> {
        let mut peers = vec![];
        if let Some(state) = &self.state {
            for l in state.lines.iter().rev() {
                if !l.deleted && !l.mine && !book.iter().chain(peers.iter()).any(|p| p.id == l.peer)
                {
                    peers.push(Person {
                        id: l.peer.clone(),
                        name: l.name.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        peers
    }
}
fn cleanup(old: &Chat, new: &Chat) {
    for l in old.lines.iter().filter(|l| !l.photo.is_empty()) {
        if !new.lines.iter().any(|v| v.photo == l.photo) {
            zvonilka_net::photo::remove(&l.photo)
        }
    }
}
impl App {
    pub fn conversation(&mut self, ui: &mut Ui, r: Rect, paste: Option<u32>) {
        let Some(id) = self.account.selection.clone() else {
            return;
        };
        let person = self
            .account
            .data
            .contacts
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .or_else(|| {
                self.account
                    .chats
                    .others(&self.account.data.contacts)
                    .into_iter()
                    .find(|p| p.id == id)
            });
        let Some(p) = person else {
            self.account.selection = None;
            return;
        };
        let x = r.left();
        let w = r.width();
        let back = rect(x, r.top(), CONTROL, CONTROL);
        if button(ui, "close-chat", back, Color32::TRANSPARENT)
            .on_hover_text("Назад")
            .clicked()
        {
            self.account.selection = None;
            return;
        }
        icon(ui, "back", back.center(), 16., INK);
        let can_call = p.contact == 1 && self.room.is_none();
        let width = if can_call { 176. } else { 0. };
        limited(
            ui,
            rect(x + LARGE, back.top(), w - 92. - width, CONTROL),
            &p.name,
            TITLE,
            true,
            INK,
        );
        if can_call
            && label_button(
                ui,
                rect(r.right() - width, back.top(), width, CONTROL),
                "Создать комнату",
                "plus",
                PANEL,
                14.,
            )
            .clicked()
        {
            self.call_contact(id);
            return;
        }
        let find = rect(r.right() - width - 40., back.top(), 36., CONTROL);
        let ctr = find.center() - vec2(2., 2.);
        ui.painter()
            .circle_stroke(ctr, 6., Stroke::new(1.5_f32, DIM));
        line(ui, &[ctr + vec2(4., 4.), ctr + vec2(10., 10.)], 1.5, DIM);
        let toggle = hit(ui, "search-chat", find)
            .on_hover_text("Найти в чате · Ctrl+F")
            .clicked()
            || ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F));
        let status = self.status().to_owned();
        let a = &mut self.account;
        let chats = &mut a.chats;
        let Some(state) = chats.state.as_mut() else {
            center(ui, r, "История пока недоступна", 14., false, DIM);
            return;
        };
        if chats.search.as_ref().is_some_and(|(peer, _)| peer != &id) {
            chats.search = None;
        }
        if toggle {
            chats.search = if chats.search.is_some() {
                None
            } else {
                Some((id.clone(), String::new()))
            };
        }
        let mut top = back.bottom() + L;
        let mut filter = String::new();
        if let Some((_, query)) = &mut chats.search {
            let bar = rect(x, top, w, 32.);
            fill(ui, bar, SIDE);
            let edit = ui.put(
                bar.shrink2(vec2(M, 4.)),
                TextEdit::singleline(query)
                    .hint_text("Поиск по сообщениям…")
                    .frame(false)
                    .desired_width(w - M * 2.),
            );
            if toggle {
                edit.request_focus();
            }
            filter = query.trim().to_lowercase();
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                chats.search = None;
            }
            top += 40.;
        }
        #[cfg(windows)]
        let focused = self.tray.focused(ui.ctx());
        #[cfg(not(windows))]
        let focused = ui.input(|i| i.focused);
        if filter.is_empty() && !self.drawer && focused && state.read(&id) {
            let _ = save(state);
        }
        let context = chats.context.get(&id).cloned();
        let editing = matches!(context, Some(("edit", _, _)));
        let attached = if editing {
            None
        } else {
            chats.photos.get(&id).cloned()
        };
        let rows = chats
            .drafts
            .get(&id)
            .map(|s| {
                if s.is_empty() {
                    return 1;
                }
                ui.painter()
                    .layout(s.clone(), font(BODY, false), INK, w - 112.)
                    .rows
                    .len()
                    .clamp(1, 4)
            })
            .unwrap_or(1);
        let input = rect(
            x,
            r.bottom() - 72. - (rows - 1) as f32 * 19.,
            w,
            LARGE + (rows - 1) as f32 * 19.,
        );
        let mut cancel = false;
        if let Some((op, reference, _)) = &context {
            let bar = rect(x, input.top() - 36., w, 32.);
            fill(ui, bar, SIDE);
            let quote = state
                .lines
                .iter()
                .find(|l| l.peer == id && !l.deleted && l.reference() == *reference);
            let title = if *op == "edit" {
                "Изменение"
            } else {
                "Ответ"
            };
            limited(
                ui,
                bar.shrink2(vec2(M, 0.)).with_max_x(bar.right() - 36.),
                &format!(
                    "{title} · {}",
                    quote
                        .map(|l| if l.caption().is_empty() {
                            "Фото"
                        } else {
                            l.caption()
                        })
                        .unwrap_or("Сообщение удалено")
                        .replace('\n', " ")
                ),
                SMALL,
                false,
                DIM,
            );
            let close = bar.with_min_x(bar.right() - 32.);
            cancel = hit(ui, "cancel-compose", close).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape));
            icon(ui, "close", close.center(), 14., INK);
        }
        let mut bottom = input.top() - M - if context.is_some() { 36. } else { 0. };
        if let Some(photo) = &attached {
            bottom -= 60.;
            let bar = rect(x, bottom, w, 56.);
            fill(ui, bar, SIDE);
            if crate::pictures::thumbnail(ui, rect(x + 4., bottom + 4., 64., 48.), photo) {
                chats.showing = Some(photo.clone());
            }
            text(
                ui,
                pos2(x + 80., bottom + 28.),
                "Оригинал",
                BODY,
                false,
                INK,
            );
            let close = bar.with_min_x(bar.right() - 40.);
            icon(ui, "close", close.center(), 14., DIM);
            if hit(ui, "detach", close)
                .on_hover_text("Убрать изображение")
                .clicked()
            {
                chats.photos.remove(&id);
                zvonilka_net::photo::remove(photo);
            }
        }
        let history = Rect::from_min_max(pos2(x, top), pos2(r.right(), bottom));
        let mut action = None;
        let quotes: HashMap<_, _> = state
            .lines
            .iter()
            .filter(|l| l.peer == id && !l.deleted)
            .map(|l| (l.reference(), l))
            .collect();
        ui.scope_builder(UiBuilder::new().max_rect(history), |ui| {
            ui.set_clip_rect(history);
            ScrollArea::vertical()
                .id_salt(("conversation", &id))
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    let mut empty = true;
                    for l in state.lines.iter().filter(|l| {
                        l.peer == id
                            && (!l.deleted || l.mine && l.failed)
                            && (filter.is_empty() || l.caption().to_lowercase().contains(&filter))
                    }) {
                        empty = false;
                        let by = if l.mine { "Вы" } else { &p.name };
                        let note = if l.deleted {
                            " · удаление не доставлено"
                        } else if l.failed {
                            " · не доставлено"
                        } else if l.pending {
                            " · в очереди"
                        } else if l.mine {
                            " · доставлено"
                        } else {
                            ""
                        };
                        let changed = if l.revision > 0 && !l.deleted {
                            " · изм."
                        } else {
                            ""
                        };
                        let when = chrono::DateTime::from_timestamp(l.time as i64, 0)
                            .map(|t| {
                                t.with_timezone(&chrono::Local)
                                    .format("%d.%m %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        let mut menu = |ui: &mut Ui| {
                            let mut option = |key: &'static str, label: &str| {
                                if ui.button(label).clicked() {
                                    action = Some((key, l.clone()));
                                    ui.close();
                                }
                            };
                            if !l.deleted {
                                option("reply", "Ответить");
                                if !l.caption().is_empty() {
                                    option("copy", "Копировать");
                                }
                                if l.mine {
                                    option("edit", "Изменить");
                                }
                            }
                            if l.failed {
                                option("retry", "Повторить");
                            }
                            if l.pending {
                                option("cancel", "Отменить отправку");
                            } else {
                                option("local", "Удалить у себя");
                                if l.mine && !l.deleted {
                                    option("delete", "Удалить у обоих");
                                }
                            }
                        };
                        ui.push_id((l.mine, &l.id), |ui| {
                            let indent = if ui.available_width() < 380. { 14 } else { 36 };
                            Frame::NONE
                                .inner_margin(M as i8)
                                .outer_margin(Margin {
                                    left: if l.mine { indent } else { 0 },
                                    right: if l.mine { 0 } else { indent },
                                    ..Default::default()
                                })
                                .fill(if l.mine { c(0x202125) } else { SIDE })
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let (head, _) = ui.allocate_exact_size(
                                            vec2(ui.available_width() - 38., 23.),
                                            Sense::hover(),
                                        );
                                        limited(
                                            ui,
                                            head,
                                            &format!("{by} · {when}{changed}{note}"),
                                            SMALL,
                                            false,
                                            if l.failed { RED } else { DIM },
                                        );
                                        ui.visuals_mut().widgets.inactive.weak_bg_fill =
                                            Color32::TRANSPARENT;
                                        ui.menu_button(
                                            RichText::new("•••").size(11.).color(DIM),
                                            |ui| menu(ui),
                                        );
                                    });
                                    if !l.reply.is_empty() {
                                        let summary = quotes
                                            .get(&l.reply)
                                            .map(|s| {
                                                if s.caption().is_empty() {
                                                    "Фото".into()
                                                } else {
                                                    s.caption().replace('\n', " ")
                                                }
                                            })
                                            .unwrap_or_else(|| "Сообщение удалено".into());
                                        ui.add(
                                            Label::new(
                                                RichText::new(format!("↳ {summary}"))
                                                    .size(SMALL)
                                                    .color(DIM),
                                            )
                                            .truncate(),
                                        );
                                    }
                                    if !l.photo.is_empty() {
                                        let (box_, _) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 168.),
                                            Sense::hover(),
                                        );
                                        if crate::pictures::thumbnail(ui, box_, &l.photo) {
                                            chats.showing = Some(l.photo.clone())
                                        }
                                        if !l.caption().is_empty() {
                                            ui.add_space(S);
                                        }
                                    }
                                    if !l.caption().is_empty() {
                                        ui.add(
                                            Label::new(
                                                RichText::new(l.caption()).size(BODY).color(INK),
                                            )
                                            .wrap()
                                            .selectable(true),
                                        )
                                        .context_menu(|ui| menu(ui));
                                    }
                                });
                        });
                        ui.add_space(M);
                    }
                    if empty {
                        center(
                            ui,
                            history,
                            if filter.is_empty() {
                                "История хранится на этом устройстве"
                            } else {
                                "Совпадений нет"
                            },
                            SMALL,
                            false,
                            DIM,
                        );
                    }
                });
        });
        if let Some(photo) = &chats.showing
            && (!(attached.as_ref() == Some(photo)
                || state
                    .lines
                    .iter()
                    .any(|l| l.peer == id && !l.deleted && &l.photo == photo))
                || crate::pictures::viewer(ui.ctx(), photo))
        {
            chats.showing = None;
        }
        let mut focus = false;
        if let Some((op, line)) = action {
            match op {
                "copy" => ui.ctx().copy_text(line.text),
                "reply" | "edit" => {
                    if let Some(("edit", _, old)) = chats.context.remove(&id) {
                        chats.drafts.insert(id.clone(), old);
                    }
                    let old = if op == "edit" {
                        chats
                            .drafts
                            .insert(id.clone(), line.caption().into())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    chats
                        .context
                        .insert(id.clone(), (op, line.reference(), old));
                    focus = true;
                }
                _ => chats.confirm = Some((op, line.peer, line.id, line.mine)),
            }
        }
        if let Some((op, peer, msg, mine)) = chats.confirm.clone() {
            if peer != id {
                chats.confirm = None;
            } else {
                let mut yes = op == "retry";
                let mut no = false;
                if !yes {
                    let modal = Modal::new(Id::new("message-confirm")).show(ui.ctx(), |ui| {
                        ui.label(match op {
                            "delete" => "Удалить сообщение у обоих?",
                            "cancel" => "Отменить отправку и отозвать сообщение?",
                            _ => "Удалить сообщение на этом устройстве?",
                        });
                        ui.horizontal(|ui| {
                            no = ui.button("Назад").clicked();
                            yes = ui
                                .button(
                                    RichText::new(if op == "cancel" {
                                        "Отменить отправку"
                                    } else {
                                        "Удалить"
                                    })
                                    .color(RED),
                                )
                                .clicked();
                        });
                    });
                    no |= modal.should_close();
                }
                if yes || no {
                    chats.confirm = None;
                }
                if yes {
                    let mut next = state.clone();
                    let operation = if op == "cancel"
                        && next
                            .lines
                            .iter()
                            .any(|l| l.mine && l.id == msg && !l.pending)
                    {
                        "delete"
                    } else {
                        op
                    };
                    if next.act(&id, &msg, mine, operation, "") && save(&next).is_ok() {
                        cleanup(state, &next);
                        *state = next;
                        a.next = None;
                        chats.error = None;
                        if chats
                            .context
                            .get(&id)
                            .is_some_and(|(_, key, _)| key.ends_with(&msg))
                        {
                            cancel = true;
                        }
                    } else {
                        chats.error = Some("Не удалось изменить сообщение".into());
                    }
                }
            }
        }
        if cancel && let Some(("edit", _, old)) = chats.context.remove(&id) {
            chats.drafts.insert(id.clone(), old);
        }
        if p.blocked != 0 {
            center(ui, input, "Контакт заблокирован", 14., false, DIM);
            return;
        }
        let draft = chats.drafts.entry(id.clone()).or_default();
        fill(ui, input, PANEL);
        let field = Id::new(("compose", &id));
        if !editing {
            let attach = input.with_max_x(input.left() + 40.);
            let pick = button(ui, "attach", attach, Color32::TRANSPARENT)
                .on_hover_text("Выбрать файл · Ctrl+V для вставки из буфера");
            if pick.clicked() {
                chats.error = None;
                a.picker.start(Some(id.clone()), ui.ctx());
            }
            #[cfg(windows)]
            {
                pick.context_menu(|ui| {
                    if ui.button("Вставить из буфера").clicked() {
                        ui.close();
                        if !a.picker.paste(
                            &id,
                            ui.ctx(),
                            clipboard_win::seq_num().map_or(0, |n| n.get()),
                        ) {
                            chats.error = Some("В буфере нет картинки".into());
                        } else {
                            chats.error = None;
                        }
                    }
                });
                if let Some(seq) = paste
                    && focused
                    && !self.drawer
                    && chats.confirm.is_none()
                    && chats.showing.is_none()
                    && ui.memory(|m| m.focused().is_none_or(|f| f == field))
                    && a.picker.paste(&id, ui.ctx(), seq)
                {
                    ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
                    chats.error = None;
                    focus = true;
                }
            }
            icon(ui, "plus", attach.center(), 16., INK);
        }
        let submit = ui.memory(|m| m.has_focus(field))
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let area = input
            .shrink2(Vec2::splat(M))
            .with_min_x(input.left() + if editing { M } else { 44. })
            .with_max_x(input.right() - 56.);
        let edit = ui
            .scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.set_clip_rect(area);
                ScrollArea::vertical()
                    .id_salt(("draft-scroll", &id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_sized(
                            [ui.available_width(), area.height()],
                            TextEdit::multiline(draft)
                                .desired_rows(1)
                                .id(field)
                                .hint_text("Сообщение…")
                                .font(font(BODY, false))
                                .char_limit(1024)
                                .frame(false)
                                .vertical_align(Align::Center)
                                .desired_width(w - CALL),
                        )
                    })
                    .inner
            })
            .inner;
        if focus {
            edit.request_focus();
        }
        let send = input.with_min_x(input.right() - LARGE);
        let clicked = button(ui, "send", send, Color32::TRANSPARENT)
            .on_hover_text("Отправить")
            .clicked();
        let can_send = !draft.trim().is_empty()
            || attached.is_some()
            || editing
                && context.as_ref().is_some_and(|(_, k, _)| {
                    state
                        .lines
                        .iter()
                        .any(|l| l.peer == id && l.reference() == *k && !l.photo.is_empty())
                });
        icon(
            ui,
            "send",
            send.center(),
            L,
            if !can_send { DIM } else { INK },
        );
        if (clicked || submit) && can_send && chats.showing.is_none() {
            edit.request_focus();
            let mut next = state.clone();
            let ok = match chats.context.get(&id) {
                Some(("edit", key, _)) => next.act(&id, &key[1..], true, "edit", draft),
                other => next.attach(
                    &id,
                    &p.name,
                    draft,
                    other.map_or("", |(_, k, _)| k.as_str()),
                    attached.as_deref().unwrap_or(""),
                ),
            };
            if !ok {
                chats.error = Some("Слишком длинное сообщение или очередь заполнена".into());
            } else if save(&next).is_err() {
                chats.error = Some("Не удалось сохранить сообщение".into());
            } else {
                chats.search = None;
                draft.clear();
                if let Some(("edit", _, old)) = chats.context.remove(&id) {
                    *draft = old;
                }
                cleanup(state, &next);
                if !editing {
                    chats.photos.remove(&id);
                }
                *state = next;
                a.next = Some(Instant::now());
                chats.error = None;
            }
        }
        limited(
            ui,
            rect(x, input.bottom(), w, 24.),
            chats.error.as_deref().unwrap_or(&status),
            12.,
            false,
            DIM,
        );
    }
}

#[cfg(all(test, windows))]
pub fn check_saved(chat: &Chat) {
    let file = path(&chat.me).unwrap();
    let data = std::fs::read(&file).unwrap();
    assert!(!String::from_utf8_lossy(&data).contains("Первое"));
    let recovered = load(&chat.me).unwrap();
    assert_eq!(recovered.lines.len(), chat.lines.len());
    assert_eq!(recovered.lines.last().unwrap().text, "Второе");
    std::fs::remove_file(file).unwrap();
}
