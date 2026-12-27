use eframe::egui::*;
pub const BG: Color32 = c(0x0d0d0f);
pub const INK: Color32 = c(0xededee);
pub const DIM: Color32 = c(0xaaaab2);
pub const SIDE: Color32 = c(0x161618);
pub const PANEL: Color32 = c(0x242427);
pub const HOVER: Color32 = c(0x38383e);
pub const RED: Color32 = c(0xff9999);
pub const OFF: Color32 = c(0x442427);
pub const RED_LINE: Color32 = c(0xbf5559);
pub const GREEN: Color32 = c(0x87d99a);
pub const GREEN_BG: Color32 = c(0x1e422e);
pub const GREEN_LINE: Color32 = c(0x468b5b);
pub const PEER: Color32 = c(0xb09ccc);

pub const S: f32 = 4.;
pub const M: f32 = 8.;
pub const L: f32 = 16.;
pub const COMPACT: f32 = 32.;
pub const CONTROL: f32 = 40.;
pub const LARGE: f32 = 48.;
pub const CALL: f32 = 64.;
pub const RAIL: f32 = 208.;
pub const TITLE: f32 = 20.;
pub const SUBTITLE: f32 = 16.;
pub const BODY: f32 = 14.;
pub const SMALL: f32 = 12.;
pub const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.), h.max(0.)))
}
pub fn fill(ui: &Ui, r: Rect, color: Color32) {
    ui.painter().rect_filled(r, 0, color);
}
pub fn fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::path::PathBuf::from(
        std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()),
    )
    .join("Fonts");
    for (name, file) in [("regular", "segoeui.ttf"), ("semibold", "seguisb.ttf")] {
        let family = if name == "regular" {
            FontFamily::Proportional
        } else {
            FontFamily::Name(name.into())
        };
        let mut list = fonts.families[&FontFamily::Proportional].clone();
        if let Ok(data) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(data).into());
            list.insert(0, name.into());
        }
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    ctx.style_mut(|s| {
        s.visuals.dark_mode = true;
        s.visuals.panel_fill = BG;
        s.visuals.override_text_color = Some(INK);
        s.visuals.selection.bg_fill = HOVER;
        s.visuals.window_fill = SIDE;
        s.visuals.extreme_bg_color = PANEL;
        s.visuals.window_stroke = Stroke::NONE;
        s.visuals.widgets.inactive.weak_bg_fill = PANEL;
        s.visuals.widgets.hovered.weak_bg_fill = HOVER;
        s.visuals.widgets.active.weak_bg_fill = BG;
        s.visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        s.text_styles.insert(TextStyle::Heading, font(TITLE, true));
        s.text_styles.insert(TextStyle::Body, font(BODY, false));
        s.text_styles.insert(TextStyle::Button, font(BODY, false));
        s.text_styles.insert(TextStyle::Small, font(SMALL, false));
        s.spacing.interact_size.y = COMPACT;
        s.spacing.button_padding = vec2(M, S);
        s.spacing.window_margin = Margin::same(L as i8);
        s.visuals.selection.stroke = Stroke::new(1_f32, INK);
        s.visuals.popup_shadow = epaint::Shadow {
            offset: [0, 3],
            blur: 6,
            spread: 1,
            color: Color32::from_black_alpha(100),
        };
        s.visuals.menu_corner_radius = CornerRadius::ZERO;
        s.visuals.window_corner_radius = CornerRadius::ZERO;
        for w in [
            &mut s.visuals.widgets.inactive,
            &mut s.visuals.widgets.active,
            &mut s.visuals.widgets.hovered,
            &mut s.visuals.widgets.open,
        ] {
            w.corner_radius = CornerRadius::ZERO;
        }
        s.spacing.scroll = style::ScrollStyle::solid();
        s.spacing.scroll.bar_width = 4.;
        s.spacing.scroll.bar_inner_margin = 4.;
        s.spacing.item_spacing = vec2(0., 0.);
    });
}
pub fn font(px: f32, bold: bool) -> FontId {
    FontId::new(
        px,
        if bold {
            FontFamily::Name("semibold".into())
        } else {
            FontFamily::Proportional
        },
    )
}
pub fn text(ui: &Ui, p: Pos2, s: &str, size: f32, bold: bool, col: Color32) -> Rect {
    ui.painter()
        .text(p, Align2::LEFT_CENTER, s, font(size, bold), col)
}
pub fn center(ui: &Ui, r: Rect, s: &str, size: f32, bold: bool, col: Color32) {
    ui.painter()
        .text(r.center(), Align2::CENTER_CENTER, s, font(size, bold), col);
}
pub fn limited(ui: &Ui, r: Rect, s: &str, size: f32, bold: bool, col: Color32) -> Rect {
    let mut job = epaint::text::LayoutJob::simple_singleline(s.to_owned(), font(size, bold), col);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = ui.painter().layout_job(job);
    let area = Rect::from_min_size(r.left_center() - vec2(0., g.size().y / 2.), g.size());
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .galley(area.min, g, col);
    area
}
pub fn hit(ui: &Ui, id: impl std::hash::Hash, r: Rect) -> Response {
    ui.interact(r, ui.make_persistent_id(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}
pub fn button(ui: &Ui, id: &str, r: Rect, bg: Color32) -> Response {
    let response = hit(ui, id, r);
    let color = if response.is_pointer_button_down_on() {
        SIDE
    } else if response.hovered() {
        if bg == HOVER { PANEL } else { HOVER }
    } else {
        bg
    };
    if bg != Color32::TRANSPARENT {
        fill(ui, r, color)
    } else if response.hovered() {
        fill(ui, r, color)
    }
    response
}
pub fn label_button(
    ui: &Ui,
    r: Rect,
    label: &str,
    symbol: &str,
    bg: Color32,
    size: f32,
) -> Response {
    let response = button(ui, label, r, bg);
    let w = ui
        .painter()
        .layout_no_wrap(label.into(), font(size, true), INK)
        .size()
        .x;
    let offset = if symbol.is_empty() { 0. } else { 24. };
    let at = r.center() - vec2((w + offset).min(r.width()) / 2., 0.);
    if offset > 0. {
        icon(ui, symbol, at + vec2(8., 0.), 16., INK);
    }
    limited(
        ui,
        r.with_min_x((at.x + offset).max(r.left())),
        label,
        size,
        true,
        INK,
    );
    response
}
pub fn line(ui: &Ui, points: &[Pos2], width: f32, col: Color32) {
    ui.painter()
        .add(Shape::line(points.to_vec(), Stroke::new(width, col)));
}
pub fn icon(ui: &Ui, kind: &str, o: Pos2, size: f32, col: Color32) {
    let s = size / 20.;
    let pt = |x: f32, y: f32| o + vec2(x * s, y * s);
    let path = |v: &[(f32, f32)]| {
        line(
            ui,
            &v.iter().map(|&(x, y)| pt(x, y)).collect::<Vec<_>>(),
            (1.65 * s).max(1.),
            col,
        )
    };
    let seg = |x, y, u, v| path(&[(x, y), (u, v)]);
    let ring = |p, r| {
        ui.painter()
            .circle_stroke(p, r * s, Stroke::new(1.4 * s, col));
    };
    let arc = |r: f32, angle: f32| {
        path(
            &(0..=24)
                .map(|i| {
                    let a = angle * (i as f32 / 12. - 1.);
                    (r * a.cos(), r * a.sin())
                })
                .collect::<Vec<_>>(),
        )
    };
    match kind {
        "logo" => {
            for (i, h) in [2., 6., 9., 4., 2.].iter().enumerate() {
                let x = (i as f32 - 2.) * 4.6;
                line(ui, &[pt(x, -*h), pt(x, *h)], 2.35, col);
            }
        }
        "gear" => {
            ring(o, 3.6);
            path(
                &(0..=32)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::PI / 16.;
                        let r = if i % 4 == 1 || i % 4 == 2 { 9.8 } else { 7.35 };
                        (r * a.cos(), r * a.sin())
                    })
                    .collect::<Vec<_>>(),
            );
        }
        "more" => {
            for x in [-7., 0., 7.] {
                ui.painter().circle_filled(pt(x, 0.), 1.8 * s, col);
            }
        }
        "play" => {
            ui.painter().add(Shape::convex_polygon(
                vec![pt(-6., -9.), pt(9., 0.), pt(-6., 9.)],
                col,
                Stroke::NONE,
            ));
        }
        "stop" => fill(ui, Rect::from_center_size(o, vec2(14. * s, 14. * s)), col),
        "send" => {
            path(&[(-9., -1.), (9., -9.), (2., 9.), (-1., 2.), (-9., -1.)]);
            seg(-1., 2., 9., -9.);
        }
        "plus" => {
            seg(-9., 0., 9., 0.);
            seg(0., -9., 0., 9.);
        }
        "person" => {
            ring(pt(0., -3.5), 5.);
            path(&[
                (-8., 9.),
                (-7., 5.),
                (-4., 2.5),
                (0., 1.5),
                (4., 2.5),
                (7., 5.),
                (8., 9.),
            ]);
        }
        "enter" => {
            path(&[(3., -9.), (9., -9.), (9., 9.), (3., 9.)]);
            seg(-10., 0., 3., 0.);
            path(&[(-3., -6.), (3., 0.), (-3., 6.)]);
        }
        "exit" => {
            path(&[(-2., -9.), (-9., -9.), (-9., 9.), (-2., 9.)]);
            seg(-3., 0., 9., 0.);
            path(&[(4., -5.), (9., 0.), (4., 5.)]);
        }
        "back" => {
            seg(-9., 0., 9., 0.);
            path(&[(-1., -8.), (-9., 0.), (-1., 8.)]);
        }
        "down" => path(&[(-8., -4.), (0., 4.), (8., -4.)]),
        "mic" => {
            ui.painter().rect_stroke(
                Rect::from_center_size(pt(0., -3.), vec2(6.7 * s, 12. * s)),
                4.,
                Stroke::new(1.55 * s, col),
                StrokeKind::Middle,
            );
            path(&[
                (-7., -1.),
                (-6.5, 2.),
                (-4.5, 5.),
                (0., 6.5),
                (4.5, 5.),
                (6.5, 2.),
                (7., -1.),
            ]);
            seg(0., 6., 0., 9.);
        }
        "speaker" | "quiet" => {
            path(&[
                (-9., -3.),
                (-6., -3.),
                (-1., -8.),
                (-1., 8.),
                (-6., 3.),
                (-9., 3.),
                (-9., -3.),
            ]);
            if kind == "quiet" {
                seg(3., -3., 9., 3.);
                seg(3., 3., 9., -3.)
            } else {
                arc(5., 0.8);
                arc(9., 0.88);
            }
        }
        "link" => {
            seg(-4., 0., 4., 0.);
            for n in [-1., 1.] {
                path(&[
                    (n * 1., -2.),
                    (n * 3., -4.),
                    (n * 7., -4.),
                    (n * 9., -2.),
                    (n * 9., 2.),
                    (n * 7., 4.),
                    (n * 3., 4.),
                    (n * 1., 2.),
                ]);
            }
        }
        "update" => {
            arc(9., 2.65);
            path(&[(-8., -10.), (-8., -4.), (-2., -4.)]);
            seg(-9., -2., -8., 3.);
        }
        "signal" => {
            for i in 0..4 {
                let x = i as f32 * 5.4 - 8.;
                line(ui, &[pt(x, 8.), pt(x, 5. - i as f32 * 4.5)], 2.2, col);
            }
        }
        "peer" => path(&[
            (-7., -8.),
            (-7., 4.),
            (8., 4.),
            (3., -1.),
            (8., 4.),
            (3., 9.),
        ]),
        "cloud" => path(&[
            (-6., 5.),
            (-9., 3.),
            (-9., 0.),
            (-6., -2.),
            (-4., -6.),
            (1., -6.),
            (4., -3.),
            (7., -3.),
            (10., 0.),
            (9., 4.),
            (6., 5.),
            (-6., 5.),
        ]),
        "direct" => {
            seg(-9., 0., 9., 0.);
            path(&[(-4., -5.), (-9., 0.), (-4., 5.)]);
            path(&[(4., -5.), (9., 0.), (4., 5.)]);
        }
        "ws" => {
            for n in [-1., 1.] {
                path(&[(n * 2., -6.), (n * 8., 0.), (n * 2., 6.)]);
            }
        }
        "close" => {
            seg(-8., -8., 8., 8.);
            seg(-8., 8., 8., -8.);
        }
        "max" => path(&[(-8., -8.), (8., -8.), (8., 8.), (-8., 8.), (-8., -8.)]),
        "min" => seg(-8., 0., 8., 0.),
        "" => {}
        _ => debug_assert!(false, "Unknown icon {kind}"),
    }
}
