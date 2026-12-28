use super::*;
struct UiTest {
    ctx: Context,
    app: App,
    time: f64,
    height: f32,
    width: Option<f32>,
}
impl UiTest {
    fn new() -> Self {
        let ctx = Context::default();
        paint::fonts(&ctx);
        let mut test = Self {
            ctx,
            app: App {
                demo: true,
                ..App::default()
            },
            time: 0.,
            height: 580.,
            width: None,
        };
        test.frame(vec![]);
        test
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let _ = self.ctx.run(
            RawInput {
                screen_rect: Some(paint::rect(
                    0.,
                    0.,
                    self.width.unwrap_or(if self.app.account.signed() {
                        688.
                    } else {
                        416.
                    }),
                    self.height,
                )),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ctx| self.app.draw(ctx),
        );
    }
    fn click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }
}
#[test]
fn home_settings_call_controls_and_leave() {
    let mut t = UiTest::new();
    t.click(135., 264.);
    t.frame(vec![Event::Text("Тест".into())]);
    assert_eq!(t.app.prefs.name, "Тест");
    t.click(133., 24.);
    assert!(t.app.settings);
    t.click(344., 293.);
    assert!(!t.app.prefs.filters);
    t.click(211., 539.);
    assert!(!t.app.settings);
    t.click(192., 332.);
    assert!(t.app.room.is_some());
    t.click(179., 521.);
    assert!(t.app.room.as_ref().unwrap().mute);
    t.click(135., 540.);
    assert!(t.app.prefs.radio);
    t.click(293., 530.);
    assert!(t.app.room.as_ref().unwrap().deaf);
    t.click(358., 529.);
    assert!(t.app.room.is_none());
    t.click(216., 390.);
    assert!(t.app.room.is_some());
}
#[test]
fn version_opens_demo_and_member_volume_changes_on_hover() {
    let mut t = UiTest::new();
    t.click(53., 542.);
    assert!(t.app.room.as_ref().unwrap().demo);
    t.click(317., 152.);
    assert_eq!(t.app.room.as_ref().unwrap().members[0].volume, 150);
    t.click(244., 152.);
    assert_eq!(t.app.room.as_ref().unwrap().members[0].volume, 0);
    t.click(133., 24.);
    assert!(t.app.settings);
    t.click(43., 65.);
    assert!(!t.app.settings && t.app.room.is_some());
}
#[test]
fn preview_rejects_real_invites() {
    assert!(wire::Local::new(Some("zvonilka://join/zv3_invalid")).is_err());
    assert!(wire::Local::new(Some("https://example.com")).is_err());
    assert_eq!(wire::display_name("   "), "Ноу нейм");
    assert_eq!(wire::display_name("12345678901234567890123456").len(), 24);
}

#[test]
#[ignore]
fn internet_room_status_and_remote_leave() {
    // No audio devices, clipboard writes or recordings during this check.
    let host = zvonilka_net::Internet::start(None, "Владелец").unwrap();
    let mut t = UiTest::new();
    t.app.demo = false;
    t.app.online(Some(&host.link));
    t.app.room.as_mut().unwrap().deaf = true;
    let start = Instant::now();
    loop {
        t.frame(vec![]);
        let room = t.app.room.as_ref().unwrap();
        assert!(room.mute);
        if room.net.as_ref().unwrap().status().path == Some(zvonilka_core::Path::Direct)
            && room.members.len() == 2
            && room.members[0].symbol == "direct"
        {
            assert_eq!(room.owner, "Владелец");
            assert!(!room.members[0].me && room.members[1].me);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(12));
        std::thread::sleep(Duration::from_millis(30));
    }
    drop(host);
    for _ in 0..100 {
        t.frame(vec![]);
        if t.app.room.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("guest remained in closed room");
}

#[test]
fn transport_selection_and_legacy_preferences() {
    use zvonilka_net::Mode;
    let saved: Preferences = serde_json::from_str(r#"{"internet":true,"forward":false}"#).unwrap();
    assert_eq!(saved.connection, Mode::Auto);
    assert!(!saved.analytics);
    let mut t = UiTest::new();
    t.height = 820.;
    t.app.settings = true;
    t.frame(vec![]);
    t.click(199., 517.);
    assert_eq!(t.app.prefs.connection, Mode::NoTurn);
    t.click(305., 517.);
    assert_eq!(t.app.prefs.connection, Mode::DirectOnly);
    let roundtrip: Preferences =
        serde_json::from_slice(&serde_json::to_vec(&t.app.prefs).unwrap()).unwrap();
    assert_eq!(roundtrip.connection, Mode::DirectOnly);
    t.height = 930.;
    t.frame(vec![]);
    t.click(118., 697.);
    assert!(t.app.prefs.analytics);
    t.click(75., 517.);
    assert_eq!(t.app.prefs.connection, Mode::Auto);
}

#[test]
fn optional_account_returns_to_guest_home() {
    let mut t = UiTest::new();
    t.app.prefs.name = "Гость".into();
    t.app.account.open = true;
    t.frame(vec![]);
    t.click(145., 267.);
    t.frame(vec![Event::Text("guest@example.org".into())]);
    assert_eq!(t.app.prefs.name, "Гость");
    t.click(184., 425.);
    assert!(!t.app.account.open);
    t.click(192., 332.);
    assert!(t.app.room.is_some());
}

#[test]
fn signed_in_sidebar_selects_contact_and_menu_without_calling() {
    let mut t = UiTest::new();
    t.app.account.fixture();
    t.frame(vec![]);
    t.click(65., 146.);
    assert!(t.app.account.selection.is_some());
    assert!(t.app.room.is_none());
    t.click(184., 146.);
    assert!(t.app.account.menu.is_some());
    assert!(t.app.room.is_none());
}

#[test]
fn room_plus_returns_to_lobby_without_starting_a_call() {
    let mut t = UiTest::new();
    t.app.account.fixture();
    t.frame(vec![]);
    t.click(65., 146.);
    assert!(t.app.account.selection.is_some());
    t.click(184., 192.);
    assert!(t.app.account.selection.is_none());
    assert!(t.app.room.is_none());
}

#[test]
#[ignore = "render synthetic profiles with ZVONILKA_RENDER_DIR"]
fn render_account_preview() {
    if std::env::var_os("ZVONILKA_RENDER_DIR").is_none() {
        return;
    }
    super::main().unwrap();
}

#[cfg(windows)]
#[test]
fn original_picture_can_be_sent_without_text() {
    let root = std::env::temp_dir().join(format!("zv-picture-test-{}", std::process::id()));
    zvonilka_net::photo::init(root.clone());
    let mut data = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(320, 200)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    let handle = zvonilka_net::photo::prepare(data.get_ref()).unwrap();
    let mut t = UiTest::new();
    t.app.account.fixture();
    t.frame(vec![]);
    t.click(65., 146.);
    let id = t.app.account.selection.clone().unwrap();
    t.app.account.chats.photos.insert(id, handle.clone());
    t.frame(vec![]);
    t.click(634., 514.);
    let last = t
        .app
        .account
        .chats
        .state
        .as_ref()
        .unwrap()
        .lines
        .last()
        .unwrap();
    assert_eq!(last.photo, handle);
    assert_eq!(last.text, "Изображение");
    assert_eq!(
        zvonilka_net::photo::read(&handle).unwrap(),
        data.into_inner()
    );
    assert!(t.app.account.chats.photos.is_empty());
    zvonilka_net::photo::remove(&handle);
    let _ = std::fs::remove_dir(root.join("photos"));
    let _ = std::fs::remove_dir(root);
}
#[cfg(windows)]
#[test]
fn signed_chat_sends_with_button_and_enter() {
    let mut t = UiTest::new();
    t.app.account.fixture();
    t.frame(vec![]);
    t.click(65., 146.);
    t.click(290., 511.);
    t.frame(vec![Event::Text("Первое".into())]);
    t.click(634., 514.);
    t.click(290., 511.);
    t.frame(vec![Event::Text("Второе".into())]);
    t.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    t.frame(vec![]);
    let chat = t.app.account.chats.state.as_ref().unwrap();
    assert_eq!(chat.lines.len(), 4);
    assert_eq!(chat.lines[2].text, "Первое");
    assert_eq!(chat.lines[3].text, "Второе");
    assert!(chat.pending());
    crate::chat::check_saved(chat);
}
#[test]
fn invitation_row_accepts_except_for_the_left_cross() {
    for (x, expected) in [(28., "decline"), (58., "accept"), (182., "accept")] {
        let mut t = UiTest::new();
        t.app.account.fixture();
        t.frame(vec![]);
        t.click(x, 264.);
        let request = t.app.account.queued.unwrap();
        assert_eq!(request["action"], expected);
        assert_eq!(request["id"], "b".repeat(32));
    }
}
#[test]
fn compact_navigation_opens_a_chat_without_triggering_the_lobby() {
    let mut t = UiTest::new();
    t.width = Some(370.);
    t.app.account.fixture();
    t.frame(vec![]);
    t.click(24., 24.);
    assert!(t.app.drawer);
    t.click(84., 148.);
    assert!(!t.app.drawer);
    assert!(t.app.account.selection.is_some() && t.app.room.is_none());
}
#[test]
fn radio_standby_is_silent_and_not_muted() {
    let mut t = UiTest::new();
    t.app.room = Some(Room::example());
    t.app.prefs.radio = true;
    t.app.editing_key = true;
    t.frame(vec![]);
    let room = t.app.room.as_ref().unwrap();
    let me = room.members.iter().find(|m| m.me).unwrap();
    assert!(!room.talking && !me.muted && me.level == 0.);
    t.app.room.as_mut().unwrap().mute = true;
    t.frame(vec![]);
    assert!(
        t.app
            .room
            .as_ref()
            .unwrap()
            .members
            .iter()
            .any(|m| m.me && m.muted)
    );
}
