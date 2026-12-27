use crate::paint::*;
use eframe::egui::*;
use std::f32::consts::TAU;

const BANDS: usize = 48;

#[derive(Clone, Copy)]
pub struct Levels {
    bins: [f32; BANDS],
    rms: f32,
}
impl Default for Levels {
    fn default() -> Self {
        Self {
            bins: [0.; BANDS],
            rms: 0.,
        }
    }
}
impl Levels {
    // Goertzel filters on a 20 ms block. The callback never allocates or waits.
    pub fn measure(samples: &[f32], rate: u32) -> Self {
        let n = samples.len() as f32;
        let rms = (samples.iter().map(|x| x * x).sum::<f32>() / n).sqrt();
        if rms < 0.001 {
            return Self::default();
        }
        let bins = std::array::from_fn(|i| {
            let x = i as f32 / BANDS as f32;
            let freq = (100. + 2450. * x + 1800. * x * x).min(rate as f32 * 0.49);
            let coeff = 2. * (TAU * freq / rate as f32).cos();
            let (mut a, mut b) = (0., 0.);
            for &sample in samples {
                (a, b) = (sample + coeff * a - b, a);
            }
            let amp = (a * a + b * b - coeff * a * b).max(0.).sqrt() * 2. / n;
            (amp * 32.).sqrt().min(1.)
        });
        Self { bins, rms }
    }
    pub fn demo(t: f32) -> Self {
        let strength = (0.5 + 0.5 * (t * 2.).sin()).min(0.85);
        Self {
            rms: strength * 0.05,
            bins: std::array::from_fn(|i| {
                let x = i as f32;
                strength
                    * (0.6 + 0.32 * (x * 0.8 + t * 4.).sin() + 0.22 * (x * 3.1 - t * 15.).sin())
            }),
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Column {
    bar: f32,
    height: f32,
    speed: f32,
    kick: f32,
    limit: f32,
}
#[derive(Default)]
pub struct Spectrum {
    levels: Levels,
    received: f64,
    last: f64,
    speech: Option<f64>,
    last_voice: f64,
    columns: Vec<Column>,
    next: Vec<Column>,
}
impl Spectrum {
    pub fn feed(&mut self, levels: Levels, now: f64, waiting: bool) {
        self.levels = levels;
        self.received = now;
        if !waiting {
            self.speech = None
        } else if levels.rms > 0.012 {
            if now - self.last_voice > 0.25 {
                self.speech = None
            }
            self.speech.get_or_insert(now);
            self.last_voice = now;
        }
    }
    pub fn hint(&self, now: f64) -> bool {
        self.speech.is_some_and(|start| {
            now - start >= 0.32 && self.last_voice - start >= 0.18 && now - self.last_voice < 0.68
        })
    }
    fn advance(&mut self, width: f32, now: f64) {
        let dt = (now - self.last).clamp(0.001, 0.1) as f32;
        self.last = now;
        let count = ((width / S).round() as usize).clamp(24, 512);
        self.columns.resize(count, Column::default());
        self.next.resize(count, Column::default());
        for (i, c) in self.columns.iter_mut().enumerate() {
            let x = (i as f32 + 0.5) / count as f32;
            let flank = (((x - 0.5).abs() * width - 48.) / 47.).clamp(0., 1.);
            c.limit = 11. + 14. * flank * flank * (3. - 2. * flank);
            let k = x * (BANDS - 1) as f32;
            let levels = &self.levels.bins;
            let target = if now - self.received > 0.1 {
                0.
            } else {
                c.limit * lerp(levels[k as usize]..=levels[k as usize + 1], k.fract())
            };
            let delta =
                (target - c.bar) * (1. - (-dt / if target > c.bar { 0.021 } else { 0.046 }).exp());
            c.bar += delta;
            c.kick = (delta / dt * 0.34).clamp(0., 19.);
        }
        // Substeps keep lateral diffusion stable, even after a slow frame.
        let steps = (dt * 120.).ceil() as usize;
        let step = dt / steps as f32;
        for _ in 0..steps {
            for (i, &center) in self.columns.iter().enumerate() {
                let l = self.columns[i.saturating_sub(1)];
                let r = self.columns[(i + 1).min(count - 1)];
                let mut c = center;
                c.speed += step * (26. * (l.speed + r.speed - 2. * c.speed) - 25.);
                c.height += step * (c.speed + 42. * (l.height + r.height - 2. * c.height));
                if c.height < c.bar {
                    c.height = c.bar;
                    c.speed = c.kick.max(c.speed)
                }
                if c.height > c.limit + 2. {
                    c.height = c.limit + 2.;
                    c.speed = c.speed.min(0.)
                }
                self.next[i] = c;
            }
            std::mem::swap(&mut self.columns, &mut self.next);
        }
    }
    pub fn paint(&mut self, ui: &Ui, r: Rect, now: f64) {
        self.advance(r.width(), now);
        let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let step = r.width() / self.columns.len() as f32;
        let mut mesh = Mesh::default();
        let mut line = Vec::with_capacity(self.columns.len() + 1);
        for i in 0..=self.columns.len() {
            let x = r.left() + step * i as f32;
            let left = self.columns[i.saturating_sub(1)].height;
            let right = self.columns[i.min(self.columns.len() - 1)].height;
            let point = pos2(x, r.bottom() - (left + right) * 0.5);
            line.push(point);
            mesh.colored_vertex(point, GREEN_BG);
            mesh.colored_vertex(pos2(x, r.bottom()), GREEN_BG);
            if i > 0 {
                let k = i as u32 * 2;
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k - 1, k + 1, k);
            }
        }
        painter.add(mesh);
        for (i, c) in self.columns.iter().enumerate() {
            let h = c
                .bar
                .min(r.bottom() - line[i].y)
                .min(r.bottom() - line[i + 1].y);
            painter.rect_filled(
                rect(
                    r.left() + i as f32 * step + 0.5,
                    r.bottom() - h,
                    step - 1.,
                    h,
                ),
                0,
                GREEN_LINE,
            );
        }
        painter.add(Shape::line(line, Stroke::new(1.15_f32, GREEN)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speech_warning_requires_sustained_blocked_voice() {
        let mut s = Spectrum::default();
        let input =
            std::array::from_fn::<_, 960, _>(|i| 0.1 * (TAU * 200. * i as f32 / 48000.).sin());
        let voice = Levels::measure(&input, 48000);
        assert!(voice.bins[2] > voice.bins[40]);
        s.feed(voice, 0., true);
        assert!(!s.hint(0.4));
        s.feed(voice, 0.2, true);
        assert!(s.hint(0.4));
        assert!(!s.hint(1.));
        s.feed(voice, 0.5, false);
        assert!(!s.hint(0.51));
    }
    #[test]
    fn contour_falls_more_slowly_than_bars() {
        let mut s = Spectrum::default();
        s.feed(
            Levels {
                bins: [0.8; BANDS],
                rms: 0.1,
            },
            0.,
            false,
        );
        for i in 1..=24 {
            s.advance(200., i as f64 / 60.)
        }
        assert!(s.columns.iter().all(|c| c.bar < 0.1 && c.height > 5.));
        for i in 25..=200 {
            s.advance(200., i as f64 / 60.)
        }
        assert!(s.columns.iter().all(|c| c.height < 0.1));
    }
}
