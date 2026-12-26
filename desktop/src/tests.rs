use super::*;
struct UiTest {
    ctx: Context,
    app: App,
    time: f64,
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
        };
        test.frame(vec![]);
        test
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let _ = self.ctx.run(
            RawInput {
                screen_rect: Some(paint::rect(0., 0., 414., 580.)),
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
    t.click(135., 222.);
    t.frame(vec![Event::Text("Тест".into())]);
    assert_eq!(t.app.prefs.name, "Тест");
    t.click(133., 24.);
    assert!(t.app.settings);
    t.click(344., 293.);
    assert!(!t.app.prefs.filters);
    t.click(211., 539.);
    assert!(!t.app.settings);
    t.click(192., 296.);
    assert!(t.app.room.is_some());
    t.click(179., 521.);
    assert!(t.app.room.as_ref().unwrap().mute);
    t.click(135., 544.);
    assert!(t.app.prefs.radio);
    t.click(293., 530.);
    assert!(t.app.room.as_ref().unwrap().deaf);
    t.click(358., 529.);
    assert!(t.app.room.is_none());
    t.click(216., 351.);
    assert!(t.app.room.is_some());
}
#[test]
fn version_opens_demo_and_member_volume_changes_on_hover() {
    let mut t = UiTest::new();
    t.click(53., 542.);
    assert!(t.app.room.as_ref().unwrap().demo);
    t.click(305., 164.);
    assert_eq!(t.app.room.as_ref().unwrap().members[0].volume, 150);
    t.click(231., 164.);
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
