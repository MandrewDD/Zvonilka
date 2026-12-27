//! An animated, shared texture for the incoming invitations in the sidebar.
use crate::paint::*;
use eframe::egui::*;
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Default)]
pub struct Ripple {
    frame: Option<(u64, [usize; 2], TextureHandle)>,
}

fn smooth(t: f32) -> f32 {
    let v = t.clamp(0., 1.);
    v * v * (3. - 2. * v)
}
fn strength(t: f32) -> f32 {
    let phase = t % 4.8;
    smooth((phase - 1.48) / 0.2) * smooth((3.38 - phase) / 0.38)
}

// Fixed local phases make the ripples vibrate across the edge without
// accelerating the fifteen-second drift along the perimeter.
fn heights(t: f32, ring: f32) -> [f32; 512] {
    let mut seed = 98451u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f32 / u32::MAX as f32
    };
    let noise: [f32; 72] = std::array::from_fn(|_| {
        let base = 0.62 * (rand() - 0.5);
        let gain = 0.66 + 0.22 * rand();
        let phase = TAU * rand();
        let hz = 9.6 + 3. * rand();
        base + gain * (TAU * hz * t + phase + 0.24 * (TAU * 2.7 * t + phase).sin()).sin()
    });
    std::array::from_fn(|i| {
        let u = TAU * (i as f32 / 512. - (t % 15.) / 15.);
        let wave =
            0.5 * (8. * u).sin() + 0.21 * (5. * u + 0.8).sin() + 0.14 * (11. * u - 0.4).sin();
        let p = (u / TAU + 2.) * 72. + 0.34 * (7. * u).sin() + 0.18 * (15. * u).cos();
        let k = p.floor() as usize % 72;
        wave + 1.12 * ring * lerp(noise[k]..=noise[(k + 1) % 72], smooth(p.fract()))
    })
}

// Signed distance and arc length, starting at the top right and moving left.
fn distance(p: Vec2, half: Vec2, curve: &[f32; 512]) -> f32 {
    let radius = 5.;
    let inner = half - Vec2::splat(S + radius);
    let q = p.abs() - inner;
    let d = q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.) - radius;
    if d.abs() > 3. {
        return d;
    }
    let quarter = inner.x + inner.y + radius * FRAC_PI_2;
    let arclen = if q.x <= 0. {
        p.x.abs()
    } else if q.y <= 0. {
        quarter - p.y.abs()
    } else {
        inner.x + radius * q.x.atan2(q.y)
    };
    let around = match (p.y > 0., p.x > 0.) {
        (false, false) => arclen,
        (true, false) => 2. * quarter - arclen,
        (true, true) => 2. * quarter + arclen,
        (false, true) => 4. * quarter - arclen,
    };
    let f = (around - inner.x).rem_euclid(quarter * 4.) * 128. / quarter;
    let i = f as usize;
    d - lerp(curve[i % 512]..=curve[(i + 1) % 512], f.fract())
}
fn render(size: [usize; 2], scale: f32, t: f32) -> ColorImage {
    let ring = strength(t);
    let curve = heights(t, ring);
    let half = vec2(size[0] as f32, size[1] as f32) / (2. * scale) - Vec2::splat(M);
    let color = GREEN_BG.lerp_to_gamma(GREEN_LINE, ring);
    let mut img = ColorImage::filled(size, Color32::TRANSPARENT);
    for (y, row) in img.pixels.chunks_exact_mut(size[0]).enumerate() {
        let py = (y as f32 + 0.5) / scale - half.y - M;
        let v = (0.5 + py / (2. * (half.y - S))).clamp(0., 1.);
        let light = (0.5 + 0.5 * (TAU * (v * 0.68 - t / 3.8 + 0.12)).cos()).powi(2);
        let a = 0.72 * (1. - v).powf(3.5) + 0.18 * light * (1. - v).powf(1.5) + 0.1 * (1. - v);
        let tint = color.gamma_multiply(a);
        for (x, pixel) in row.iter_mut().enumerate() {
            let p = vec2((x as f32 + 0.5) / scale - half.x - M, py);
            let coverage = (0.5 - distance(p, half, &curve) * scale).clamp(0., 1.);
            *pixel = if coverage >= 1. {
                tint
            } else {
                // The entire shape casts the shadow, even at the transparent bottom.
                let outside = distance(p - Vec2::splat(S), half, &curve);
                let shadow = Color32::from_black_alpha((66. * smooth(0.5 - outside / 12.)) as u8);
                shadow.lerp_to_gamma(tint, coverage)
            };
        }
    }
    img
}

impl Ripple {
    pub fn paint(&mut self, ui: &Ui, r: Rect) {
        if !ui.is_rect_visible(r) {
            return;
        }
        let t = ui.input(|i| i.time);
        let frame = (t * 60.) as u64;
        let scale = ui.ctx().pixels_per_point().clamp(1., 3.);
        let bounds = r.expand(M);
        let size = [
            (bounds.width() * scale).round() as usize,
            (bounds.height() * scale).round() as usize,
        ];
        let (last, dims, texture) = self.frame.get_or_insert_with(|| {
            (
                frame,
                size,
                ui.ctx().load_texture(
                    "invitation",
                    render(size, scale, t as f32),
                    TextureOptions::LINEAR,
                ),
            )
        });
        if (*last, *dims) != (frame, size) {
            texture.set(render(size, scale, t as f32), TextureOptions::LINEAR);
            *last = frame;
            *dims = size;
        }
        ui.painter()
            .image(texture.id(), bounds, rect(0., 0., 1., 1.), Color32::WHITE);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_burst_and_independent_shadow() {
        assert_eq!(strength(0.), 0.);
        assert_eq!(strength(2.), 1.);
        assert_eq!(strength(4.), 0.);
        let img = render([208, 56], 1., 2.);
        assert!(img[(100, 15)].g() > img[(100, 38)].g());
        assert_eq!(img[(100, 46)].g(), 0);
        assert!(img[(100, 46)].a() > 0);
        assert_eq!(img[(100, 0)].a(), 0);
    }
}
