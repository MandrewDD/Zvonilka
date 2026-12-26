use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
pub fn devices() -> [Vec<String>; 2] {
    let host = cpal::default_host();
    [
        host.input_devices()
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|d| d.name().ok())
            .collect(),
        host.output_devices()
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|d| d.name().ok())
            .collect(),
    ]
}
fn device(input: bool, name: &str) -> Option<Device> {
    let host = cpal::default_host();
    match (input, name.is_empty()) {
        (true, true) => host.default_input_device(),
        (false, true) => host.default_output_device(),
        (true, false) => host
            .input_devices()
            .ok()?
            .find(|d| d.name().is_ok_and(|v| v == name)),
        (false, false) => host
            .output_devices()
            .ok()?
            .find(|d| d.name().is_ok_and(|v| v == name)),
    }
}
pub struct Test {
    _stream: Stream,
    pub input: bool,
    end: Instant,
    peak: Arc<AtomicU32>,
}
impl Test {
    pub fn expired(&self) -> bool {
        self.end <= Instant::now()
    }
    pub fn peak(&self) -> f32 {
        self.peak.load(Ordering::Relaxed) as f32 / 1000.
    }
    pub fn start(input: bool, name: &str) -> Option<Self> {
        let d = device(input, name)?;
        let cfg = if input {
            d.default_input_config()
        } else {
            d.default_output_config()
        }
        .ok()?;
        let peak = Arc::new(AtomicU32::new(0));
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => stream::<f32>(&d, input, &cfg.config(), peak.clone()),
            SampleFormat::I16 => stream::<i16>(&d, input, &cfg.config(), peak.clone()),
            SampleFormat::U16 => stream::<u16>(&d, input, &cfg.config(), peak.clone()),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            _stream: stream,
            peak,
            input,
            end: Instant::now() + Duration::from_secs(if input { 5 } else { 1 }),
        })
    }
}
fn stream<T: SizedSample + FromSample<f32>>(
    d: &Device,
    input: bool,
    cfg: &cpal::StreamConfig,
    level: Arc<AtomicU32>,
) -> Option<Stream>
where
    f32: FromSample<T>,
{
    if input {
        d.build_input_stream(
            cfg,
            move |data: &[T], _| {
                let v = data
                    .iter()
                    .map(|s| s.to_sample::<f32>().abs())
                    .fold(0f32, f32::max);
                level.store((v.sqrt().min(1.) * 1000.) as u32, Ordering::Relaxed);
            },
            |_| {},
            None,
        )
        .ok()
    } else {
        let (mut n, hz, channels) = (0u32, cfg.sample_rate.0 as f32, cfg.channels as usize);
        d.build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                for frame in data.chunks_mut(channels) {
                    let t = n as f32 / hz;
                    n = n.saturating_add(1);
                    let (f, u) = if t < 0.30 {
                        (440., t)
                    } else {
                        (660., t - 0.30)
                    };
                    let amp = (u.min(0.22 - u) * 80.).clamp(0., 1.) * 0.08;
                    frame.fill(T::from_sample((u * f * std::f32::consts::TAU).sin() * amp));
                }
            },
            |_| {},
            None,
        )
        .ok()
    }
}

#[path = "voice.rs"]
pub mod voice;
