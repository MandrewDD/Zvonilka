//! Microphone DSP shared by Windows and Android. PCM16 mono, 20 ms per packet.
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

pub const RATE: u32 = 48_000;
pub const SAMPLES: usize = RATE as usize / 50;
pub const SIZE: usize = SAMPLES * 2;
pub type Block = [u8; SIZE];
const HOP: usize = 480;

unsafe extern "C" {
    fn rnnoise_create(model: *const c_void) -> *mut c_void;
    fn rnnoise_process_frame(state: *mut c_void, out: *mut f32, input: *const f32) -> f32;
    fn rnnoise_destroy(state: *mut c_void);
}

struct Filter(NonNull<c_void>);
// Each instance owns one independent RNNoise state. Only &mut self processes it.
unsafe impl Send for Filter {}
impl Filter {
    fn new() -> Option<Self> {
        // A null model selects the bundled Xiph model.
        NonNull::new(unsafe { rnnoise_create(ptr::null()) }).map(Self)
    }
    fn process(&mut self, samples: &mut [f32; HOP]) -> f32 {
        let p = samples.as_mut_ptr();
        // RNNoise supports in-place operation on exactly 480 PCM-scaled floats.
        unsafe { rnnoise_process_frame(self.0.as_ptr(), p, p) }
    }
}
impl Drop for Filter {
    fn drop(&mut self) {
        // The unique handle returned by rnnoise_create is released exactly once.
        unsafe { rnnoise_destroy(self.0.as_ptr()) }
    }
}

pub struct Microphone {
    filter: Option<Filter>,
    amplify: bool,
    power: f32,
    gain: f32,
    hold: u8,
}
impl Microphone {
    pub fn new(filter: bool, amplify: bool) -> Option<Self> {
        Some(Self {
            filter: if filter { Some(Filter::new()?) } else { None },
            amplify,
            power: 0.,
            gain: 1.,
            hold: 0,
        })
    }

    pub fn process(&mut self, frame: &mut Block) {
        if self.filter.is_none() && !self.amplify {
            return;
        }
        for half in frame.chunks_exact_mut(2 * HOP) {
            let mut samples: [f32; HOP] =
                std::array::from_fn(|i| i16::from_le_bytes([half[i * 2], half[i * 2 + 1]]) as f32);
            let speech = self.filter.as_mut().map_or(1., |f| f.process(&mut samples));
            if self.amplify {
                self.normalize(&mut samples, speech);
            }
            for (dst, x) in half.chunks_exact_mut(2).zip(samples) {
                dst.copy_from_slice(&(x.round() as i16).to_le_bytes());
            }
        }
    }

    // Track speech level, hold across short pauses, ramp gain and limit peaks.
    fn normalize(&mut self, samples: &mut [f32; HOP], speech: f32) {
        let energy = samples.iter().map(|v| v * v).sum::<f32>() / HOP as f32;
        if speech >= 0.55 && energy > 32. * 32. {
            self.power += (energy - self.power) * if energy > self.power { 0.30 } else { 0.035 };
            self.hold = 22;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let target = if self.hold == 0 {
            1.
        } else {
            (3900. / self.power.sqrt()).min(12.)
        };
        let peak = samples.iter().fold(1f32, |p, v| p.max(v.abs()));
        let speed = if target < self.gain { 0.25 } else { 0.085 };
        let next = (self.gain + (target - self.gain) * speed).min(28800. / peak);
        let step = (next - self.gain) / HOP as f32;
        for x in samples {
            self.gain += step;
            *x *= self.gain;
            let over = x.abs() - 23000.;
            if over > 0. {
                *x = x.signum() * (23000. + 5800. * over / (5800. + over));
            }
        }
        self.gain = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bypass_is_exact_and_gain_limits_peaks() {
        let mut frame = std::array::from_fn(|i| i as u8);
        let original = frame;
        Microphone::new(false, false).unwrap().process(&mut frame);
        assert_eq!(frame, original);
        let mut gain = Microphone::new(false, true).unwrap();
        for _ in 0..30 {
            frame = [1; SIZE];
            gain.process(&mut frame);
        }
        assert!(i16::from_le_bytes([frame[SIZE - 2], frame[SIZE - 1]]) > 1000);
        frame = original;
        gain.process(&mut frame);
        assert!(
            frame
                .as_chunks::<2>()
                .0
                .iter()
                .all(|b| i16::from_le_bytes(*b).unsigned_abs() <= 28800)
        );
    }
    #[test]
    fn suppresses_stationary_noise() {
        let mut state = Microphone::new(true, true).unwrap();
        let (mut before, mut after) = (0f64, 0f64);
        let mut seed = 123u32;
        for i in 0..150 {
            let mut frame = [0; SIZE];
            for b in frame.chunks_exact_mut(2) {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = ((seed >> 21) as i16) - 1024;
                if i >= 50 {
                    before += (v as f64).powi(2);
                }
                b.copy_from_slice(&v.to_le_bytes());
            }
            state.process(&mut frame);
            if i >= 50 {
                after += frame
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| (i16::from_le_bytes(*b) as f64).powi(2))
                    .sum::<f64>();
            }
        }
        println!(
            "stationary noise attenuation {:.1} dB",
            10. * (before / after).log10()
        );
        assert!(after < before * 0.25);
    }
}
