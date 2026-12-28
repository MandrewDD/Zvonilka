//! Short-lived, silent message windows. The chat is the source of truth:
//! once a message is read, removed or muted its pending window goes away.
use crate::{App, Preferences, paint::*};
use eframe::egui::*;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
use zvonilka_net::chat::Line;

const LIFETIME: Duration = Duration::from_secs(9);
const WIDTH: f32 = 352.;
const HEIGHT: f32 = 88.;
const PREVIEW_HEIGHT: f32 = 128.;
struct Notice {
    peer: String,
    id: String,
    until: Instant,
}
impl Notice {
    fn message<'a>(&self, lines: &'a [Line]) -> Option<&'a Line> {
        lines
            .iter()
            .rev()
            .find(|l| l.peer == self.peer && l.id == self.id && !l.mine && l.unread && !l.deleted)
    }
}

#[derive(Default)]
pub struct Queue(VecDeque<Notice>);
impl Queue {
    pub fn clear(&mut self) {
        self.0.clear()
    }
    pub fn enqueue(&mut self, peer: &str, id: &str) {
        self.0.retain(|v| v.peer != peer);
        self.0.push_front(Notice {
            peer: peer.into(),
            id: id.into(),
            until: Instant::now() + LIFETIME,
        });
        self.0.truncate(8);
    }
    fn prune(
        &mut self,
        prefs: &Preferences,
        open: Option<&str>,
        now: Instant,
        unread: impl Fn(&Notice) -> bool,
    ) {
        self.0.retain(|n| {
            n.until > now
                && prefs.notify_chat
                && !prefs.quiet.contains(&n.peer)
                && open != Some(n.peer.as_str())
                && unread(n)
        });
    }
}
fn preview_job(body: &str) -> epaint::text::LayoutJob {
    let mut job = epaint::text::LayoutJob::simple(
        body.split_whitespace().collect::<Vec<_>>().join(" "),
        font(BODY, false),
        INK,
        WIDTH - 28.,
    );
    job.wrap.max_rows = 2;
    job
}
fn position(ctx: &Context, height: f32) -> Pos2 {
    let mut area = RECT::default();
    let scale = ctx.pixels_per_point();
    let size =
        if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) }
            != 0
        {
            vec2(area.right as f32, area.bottom as f32) / scale
        } else {
            ctx.input(|i| i.viewport().monitor_size)
                .unwrap_or(vec2(800., 600.))
        };
    pos2(
        (size.x - WIDTH - 16.).max(0.),
        (size.y - height - 16.).max(0.),
    )
}
impl App {
    pub fn message_notices(&mut self, ctx: &Context) {
        let a = &mut self.account;
        if !a.signed() {
            a.chats.alerts.clear();
            return;
        }
        let open = if !self.settings && !a.open && !self.drawer && self.tray.focused(ctx) {
            a.selection.as_deref()
        } else {
            None
        };
        let now = Instant::now();
        let lines = a
            .chats
            .state
            .as_ref()
            .map_or(&[][..], |s| s.lines.as_slice());
        a.chats
            .alerts
            .prune(&self.prefs, open, now, |n| n.message(lines).is_some());
        let Some(n) = a.chats.alerts.0.front() else {
            return;
        };
        let Some(line) = n.message(lines) else { return };
        let preview = self.prefs.preview_chat && !line.caption().is_empty();
        let height = if preview { PREVIEW_HEIGHT } else { HEIGHT };
        let mut dismiss = false;
        let mut read = false;
        let count = a.chats.alerts.0.len();
        let title = if count > 1 {
            format!("Новые сообщения · {count} чатов")
        } else {
            "Новое сообщение".into()
        };
        ctx.request_repaint_after(n.until.saturating_duration_since(now));
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("chat-notice"),
            ViewportBuilder::default()
                .with_title("Звонилка · Новое сообщение")
                .with_inner_size([WIDTH, height])
                .with_position(position(ctx, height))
                .with_active(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_resizable(false)
                .with_decorations(false),
            |popup, _| {
                dismiss = popup.input(|i| i.viewport().close_requested());
                CentralPanel::default()
                    .frame(Frame::NONE.fill(SIDE))
                    .show(popup, |ui| {
                        icon(ui, "logo", pos2(23., 23.), 18., INK);
                        text(ui, pos2(42., 23.), &title, SMALL, false, DIM);
                        limited(
                            ui,
                            rect(14., 40., 193., 34.),
                            &line.name,
                            SUBTITLE,
                            true,
                            INK,
                        );
                        let close = rect(WIDTH - 36., 4., 32., 32.);
                        dismiss |= button(ui, "hide-notice", close, Color32::TRANSPARENT)
                            .on_hover_text("Закрыть")
                            .clicked();
                        icon(ui, "close", close.center(), 13., DIM);
                        read = label_button(
                            ui,
                            rect(216., 40., 124., 34.),
                            "Открыть чат",
                            "",
                            PANEL,
                            BODY,
                        )
                        .clicked()
                            || hit(ui, "name", rect(8., 36., 200., 44.)).clicked();
                        if preview {
                            let area = rect(14., 80., WIDTH - 28., 40.);
                            let galley = ui.painter().layout_job(preview_job(&line.text));
                            ui.painter()
                                .with_clip_rect(area.intersect(ui.clip_rect()))
                                .galley(area.min, galley, INK);
                            read |= hit(ui, "preview", area).clicked();
                        }
                    });
            },
        );
        if read {
            a.selection = Some(n.peer.clone());
            a.open = false;
            self.drawer = false;
            self.settings = false;
            self.tray.show();
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if read || dismiss {
            a.chats.alerts.0.pop_front();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zvonilka_net::chat::Chat;

    #[test]
    fn preview_tracks_only_the_announced_message() {
        let mut lines = vec![Line::default(); 2];
        let mut q = Queue::default();
        for (line, id) in lines.iter_mut().zip(["old", "new"]) {
            line.id = id.into();
            line.peer = "contact".into();
            line.unread = true;
            line.text = id.into();
            q.enqueue(&line.peer, id);
        }
        let n = q.0.front().unwrap();
        assert_eq!(n.message(&lines).unwrap().text, "new");
        lines[1].text = "edited".into();
        assert_eq!(n.message(&lines).unwrap().text, "edited");
        lines[1].deleted = true;
        assert!(n.message(&lines).is_none());
        lines[1].deleted = false;
        lines[1].unread = false;
        assert!(n.message(&lines).is_none());
    }

    #[test]
    fn preview_fits_two_rows_and_can_be_disabled() {
        let mut old: Preferences = serde_json::from_str(r#"{"notify_chat":true}"#).unwrap();
        assert!(old.preview_chat);
        old.preview_chat = false;
        let saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(saved.notify_chat && !saved.preview_chat);
        assert_eq!(
            preview_job("  Привет!\n\nКак\tдела? ").text,
            "Привет! Как дела?"
        );
        let ctx = Context::default();
        fonts(&ctx);
        let _ = ctx.run(RawInput::default(), |ctx| {
            for body in ["Встречаемся через час. ".repeat(30), "Ш".repeat(300)]
            {
                let g = ctx.debug_painter().layout_job(preview_job(&body));
                assert_eq!(g.rows.len(), 2);
                assert!(g.elided);
                assert!(g.size().x <= WIDTH - 27. && g.size().y <= 40.);
            }
        });
    }

    #[test]
    fn notifications_follow_visibility_and_settings() {
        let mut prefs = Preferences::default();
        let mut q = Queue::default();
        for id in ["visible", "quiet", "read", "a", "b", "a"] {
            q.enqueue(id, id);
        }
        prefs.quiet.insert("quiet".into());
        let now = Instant::now();
        q.prune(&prefs, Some("visible"), now, |n| n.peer != "read");
        assert_eq!(q.0.iter().map(|n| &*n.peer).collect::<Vec<_>>(), ["a", "b"]);
        q.prune(&prefs, None, now + LIFETIME, |_| true);
        assert!(q.0.is_empty());
        q.enqueue("a", "a");
        prefs.notify_chat = false;
        q.prune(&prefs, None, Instant::now(), |_| true);
        assert!(q.0.is_empty());
    }

    impl App {
        fn mock_delivery(&mut self) {
            let chats = &mut self.account.chats;
            let receiver = chats.state.as_ref().unwrap();
            let me = receiver.me.clone();
            let mut sender = Chat::new(&"a".repeat(32)).unwrap();
            assert!(sender.send(&me, "Test", "Привет!\nЭто проверка предпросмотра сообщения. Длинный текст должен занимать не больше двух строк."));
            sender.merge(&json!({"inbox":[],"to":me,"key":receiver.wire()["key"]}));
            let mut p = sender.wire()["packets"][0].clone();
            p["from"] = json!(sender.me);
            p["key"] = sender.wire()["key"].clone();
            p["name"] = json!("Тестовый контакт");
            let response = json!({"inbox":[p]});
            assert!(chats.sync(&me, &response).unwrap());
            assert!(!chats.sync(&me, &response).unwrap());
            assert_eq!(chats.alerts.0.len(), 1);
        }
        pub(crate) fn notice_probe(&mut self, ctx: &Context) {
            if self.frames == 5 {
                self.account.selection = None;
                self.prefs.preview_chat = std::env::var_os("ZV_TEST_PRIVATE").is_none();
                if std::env::var_os("ZV_TEST_HIDDEN").is_some() {
                    assert!(self.tray.hide());
                } else if std::env::var_os("ZV_TEST_MIN").is_some() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
            if self.frames == 7 {
                self.mock_delivery();
            }
            if self.frames == 16 {
                unsafe {
                    let hwnd = FindWindowW(
                        std::ptr::null(),
                        windows_sys::w!("Звонилка · Новое сообщение"),
                    );
                    assert!(!hwnd.is_null());
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, &mut pid);
                    assert_eq!(pid, std::process::id());
                    assert_ne!(IsWindowVisible(hwnd), 0);
                    assert_ne!(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST, 0);
                    assert_ne!(GetForegroundWindow(), hwnd);
                    let mut r = RECT::default();
                    assert_ne!(GetClientRect(hwnd, &mut r), 0);
                    let height = if self.prefs.preview_chat {
                        PREVIEW_HEIGHT
                    } else {
                        HEIGHT
                    };
                    assert!((r.bottom as f32 - r.right as f32 * height / WIDTH).abs() <= 2.);
                    let (x, y) = if self.prefs.preview_chat
                        && std::env::var_os("ZV_TEST_HIDDEN").is_some()
                    {
                        (65, 89)
                    } else {
                        (278, 58)
                    };
                    let point =
                        ((r.bottom * y / height as i32) << 16) | (r.right * x / WIDTH as i32);
                    for (msg, flags) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)]
                    {
                        PostMessageW(hwnd, msg, flags, point as isize);
                    }
                }
            }
            if self.frames == 42 {
                assert_eq!(
                    self.account.selection.as_deref(),
                    Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                );
                assert!(self.account.chats.alerts.0.is_empty());
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            self.frames += 1;
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}
