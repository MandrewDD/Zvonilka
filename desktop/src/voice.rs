//! Local two-window audio adapter. No file recording. Fixed duration frames
//! keep the prototype independent of the machine's input/output sample rates.
use super::device;
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, StreamTrait},
};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

const RATE: u32 = 16_000;
pub const SIZE: usize = 640;
pub type Block = [u8; SIZE];

pub struct Capture {
    pub frames: Receiver<Block>,
    _stream: Stream,
}
pub struct Playback {
    pub frames: SyncSender<(Block, f32)>,
    _stream: Stream,
}
impl Capture {
    pub fn new(name: &str, filters: bool, gain: bool) -> Option<Self> {
        let dev = device(true, name)?;
        let cfg = dev.default_input_config().ok()?;
        let (tx, rx) = sync_channel(4);
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => record::<f32>(&dev, &cfg.config(), tx, filters, gain),
            SampleFormat::I16 => record::<i16>(&dev, &cfg.config(), tx, filters, gain),
            SampleFormat::U16 => record::<u16>(&dev, &cfg.config(), tx, filters, gain),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            frames: rx,
            _stream: stream,
        })
    }
}
fn record<T: SizedSample>(
    d: &cpal::Device,
    c: &cpal::StreamConfig,
    tx: SyncSender<Block>,
    filters: bool,
    gain: bool,
) -> Option<Stream>
where
    f32: FromSample<T>,
{
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let mut data = [0; SIZE];
    let (mut off, mut phase, mut last, mut hp, mut peak) = (0usize, 0u32, 0f32, 0f32, 0f32);
    d.build_input_stream(
        c,
        move |samples: &[T], _| {
            for frame in samples.chunks_exact(channels) {
                let input =
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                phase += RATE;
                while phase >= rate {
                    phase -= rate;
                    hp = 0.97 * (hp + input - last);
                    last = input;
                    let mut val = if filters { hp } else { input };
                    peak = val.abs().max(peak * 0.999);
                    if filters {
                        val *= (peak / 0.01).min(1.);
                    }
                    if gain {
                        val *= 1.7;
                    }
                    data[off..off + 2].copy_from_slice(&((val * 32767.) as i16).to_le_bytes());
                    off += 2;
                    if off == SIZE {
                        let _ = tx.try_send(data);
                        off = 0;
                    }
                }
            }
        },
        |_| {},
        None,
    )
    .ok()
}
impl Playback {
    pub fn new(name: &str) -> Option<Self> {
        let dev = device(false, name)?;
        let cfg = dev.default_output_config().ok()?;
        let (tx, rx) = sync_channel(5);
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => play::<f32>(&dev, &cfg.config(), rx),
            SampleFormat::I16 => play::<i16>(&dev, &cfg.config(), rx),
            SampleFormat::U16 => play::<u16>(&dev, &cfg.config(), rx),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            frames: tx,
            _stream: stream,
        })
    }
}
fn play<T: SizedSample + FromSample<f32>>(
    d: &cpal::Device,
    c: &cpal::StreamConfig,
    rx: Receiver<(Block, f32)>,
) -> Option<Stream> {
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let (mut data, mut scale, mut off, mut phase) = ([0; SIZE], 1f32, SIZE, 0u32);
    d.build_output_stream(
        c,
        move |samples: &mut [T], _| {
            for frame in samples.chunks_mut(channels) {
                if off >= SIZE {
                    let Ok(next) = rx.try_recv() else {
                        frame.fill(T::from_sample(0.));
                        continue;
                    };
                    (data, scale) = next;
                    off = 0;
                }
                let v = i16::from_le_bytes([data[off], data[off + 1]]) as f32 * scale / 32768.;
                frame.fill(T::from_sample(v.clamp(-1., 1.)));
                phase += RATE;
                while phase >= rate {
                    phase -= rate;
                    off += 2;
                }
            }
        },
        |_| {},
        None,
    )
    .ok()
}
