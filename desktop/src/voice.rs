//! Audio callbacks feed the internet transport even while the window is minimized.
use super::device;
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, StreamTrait},
};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};
pub use zvonilka_net::Block;
use zvonilka_net::{AudioIn, AudioOut, Microphone, RATE, SIZE};

pub struct Capture {
    pub frames: Receiver<Block>,
    pub enabled: Arc<AtomicBool>,
    _stream: Stream,
}
pub struct Playback {
    pub meter: Receiver<Block>,
    pub volume: Arc<AtomicI32>,
    pub frames: SyncSender<(Block, f32)>,
    _stream: Stream,
}
impl Capture {
    pub fn new(name: &str, filters: bool, gain: bool, net: Option<AudioIn>) -> Option<Self> {
        let dev = device(true, name)?;
        let cfg = dev.default_input_config().ok()?;
        let (tx, rx) = sync_channel(4);
        let enabled = Arc::new(AtomicBool::new(false));
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => {
                record::<f32>(&dev, &cfg.config(), tx, filters, gain, net, enabled.clone())
            }
            SampleFormat::I16 => {
                record::<i16>(&dev, &cfg.config(), tx, filters, gain, net, enabled.clone())
            }
            SampleFormat::U16 => {
                record::<u16>(&dev, &cfg.config(), tx, filters, gain, net, enabled.clone())
            }
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            frames: rx,
            enabled,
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
    net: Option<AudioIn>,
    enabled: Arc<AtomicBool>,
) -> Option<Stream>
where
    f32: FromSample<T>,
{
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let mut data = [0; SIZE];
    let mut processor = Microphone::new(filters, gain)?;
    let (mut off, mut phase, mut last) = (0usize, 0u32, 0f32);
    let mut active = false;
    d.build_input_stream(
        c,
        move |samples: &[T], _| {
            // Keep push-to-talk warm without feeding private audio into RNNoise's lookahead.
            if !enabled.load(Ordering::Acquire) {
                if active {
                    active = false;
                    data.fill(0);
                    processor.process(&mut data);
                    off = 0;
                    last = 0.;
                    phase = 0;
                }
                return;
            }
            active = true;
            for frame in samples.chunks_exact(channels) {
                let input =
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                phase += RATE;
                while phase >= rate {
                    phase -= rate;
                    let val = input + (last - input) * (phase as f32 / RATE as f32);
                    data[off..off + 2].copy_from_slice(&((val * 32767.) as i16).to_le_bytes());
                    off += 2;
                    if off == SIZE {
                        processor.process(&mut data);
                        if let Some(input) = &net {
                            input.push(data);
                        }
                        let _ = tx.try_send(data);
                        off = 0;
                    }
                }
                last = input;
            }
        },
        |_| {},
        None,
    )
    .ok()
}
impl Playback {
    pub fn new(name: &str, net: Option<AudioOut>) -> Option<Self> {
        let dev = device(false, name)?;
        let cfg = dev.default_output_config().ok()?;
        let (tx, rx) = sync_channel(5);
        let (level, meter) = sync_channel(4);
        let volume = Arc::new(AtomicI32::new(100));
        let source = net.map(|n| (n, volume.clone(), level));
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => play::<f32>(&dev, &cfg.config(), rx, source),
            SampleFormat::I16 => play::<i16>(&dev, &cfg.config(), rx, source),
            SampleFormat::U16 => play::<u16>(&dev, &cfg.config(), rx, source),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            frames: tx,
            meter,
            volume,
            _stream: stream,
        })
    }
}
fn play<T: SizedSample + FromSample<f32>>(
    d: &cpal::Device,
    c: &cpal::StreamConfig,
    rx: Receiver<(Block, f32)>,
    source: Option<(AudioOut, Arc<AtomicI32>, SyncSender<Block>)>,
) -> Option<Stream> {
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let (mut data, mut scale, mut off, mut phase) = ([0; SIZE], 1f32, SIZE, 0u32);
    // Leave 40 ms of playout slack at the start of each talk spurt.
    let mut warmup = 0;
    let mut starved = true;
    d.build_output_stream(
        c,
        move |samples: &mut [T], _| {
            for frame in samples.chunks_mut(channels) {
                if off >= SIZE {
                    let next = if let Some((net, volume, meter)) = &source {
                        net.pop().map(|data| {
                            let _ = meter.try_send(data);
                            (data, volume.load(Ordering::Relaxed) as f32 / 100.)
                        })
                    } else {
                        rx.try_recv().ok()
                    };
                    let Some(next) = next else {
                        starved = true;
                        frame.fill(T::from_sample(0.));
                        continue;
                    };
                    (data, scale) = next;
                    off = 0;
                    if starved && source.is_some() {
                        warmup = rate / 25;
                        starved = false;
                    }
                }
                if warmup > 0 {
                    warmup -= 1;
                    frame.fill(T::from_sample(0.));
                    continue;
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
