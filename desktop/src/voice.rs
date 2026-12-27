//! Audio callbacks feed the internet transport even while the window is minimized.
use super::device;
use cpal::{
    FromSample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, StreamTrait},
};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
pub use zvonilka_net::Block;
use zvonilka_net::{AudioIn, AudioOut, Microphone, RATE, SIZE};

use crate::spectrum::Levels;
pub struct Capture {
    pub preview: Receiver<Levels>,
    pub frames: Receiver<Block>,
    pub enabled: Arc<AtomicBool>,
    _stream: Stream,
}
pub struct Playback {
    pub frames: SyncSender<(Block, f32)>,
    _stream: Stream,
}
impl Capture {
    pub fn new(name: &str, filters: bool, gain: bool, net: Option<AudioIn>) -> Option<Self> {
        let dev = device(true, name)?;
        let cfg = dev.default_input_config().ok()?;
        let (tx, rx) = sync_channel(4);
        let (meter, preview) = sync_channel(3);
        let enabled = Arc::new(AtomicBool::new(false));
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => record::<f32>(
                &dev,
                &cfg.config(),
                tx,
                filters,
                gain,
                net,
                enabled.clone(),
                meter,
            ),
            SampleFormat::I16 => record::<i16>(
                &dev,
                &cfg.config(),
                tx,
                filters,
                gain,
                net,
                enabled.clone(),
                meter,
            ),
            SampleFormat::U16 => record::<u16>(
                &dev,
                &cfg.config(),
                tx,
                filters,
                gain,
                net,
                enabled.clone(),
                meter,
            ),
            _ => None,
        }?;
        stream.play().ok()?;
        Some(Self {
            frames: rx,
            preview,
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
    meter: SyncSender<Levels>,
) -> Option<Stream>
where
    f32: FromSample<T>,
{
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let mut data = [0; SIZE];
    let mut processor = Microphone::new(filters, gain)?;
    let (mut off, mut phase, mut last) = (0usize, 0u32, 0f32);
    let mut active = false;
    let mut private = [0f32; 960];
    let mut private_len = 0;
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
                // Standby samples never enter the codec, RNNoise or either PCM queue.
                // Only band magnitudes are visible to the UI.
                for frame in samples.chunks_exact(channels) {
                    private[private_len] =
                        frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                    private_len += 1;
                    if private_len == private.len() {
                        let _ = meter.try_send(Levels::measure(&private, rate));
                        private_len = 0;
                    }
                }
                return;
            }
            if private_len != 0 {
                private.fill(0.);
                private_len = 0;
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
                        let pcm = std::array::from_fn::<_, { SIZE / 2 }, _>(|i| {
                            i16::from_le_bytes([data[2 * i], data[2 * i + 1]]) as f32 / 32768.
                        });
                        let _ = meter.try_send(Levels::measure(&pcm, RATE));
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
        let source = net;
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => play::<f32>(&dev, &cfg.config(), rx, source),
            SampleFormat::I16 => play::<i16>(&dev, &cfg.config(), rx, source),
            SampleFormat::U16 => play::<u16>(&dev, &cfg.config(), rx, source),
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
    source: Option<AudioOut>,
) -> Option<Stream> {
    let (rate, channels) = (c.sample_rate.0, c.channels as usize);
    let (mut data, mut scale, mut off, mut phase) = ([0; SIZE], 1f32, SIZE, 0u32);
    // Network timing is handled before mixing. Prime one hardware frame
    // only on cold start or after a genuine pause.
    let mut warmup = 0;
    let mut idle = rate;
    d.build_output_stream(
        c,
        move |samples: &mut [T], _| {
            for frame in samples.chunks_mut(channels) {
                if off >= SIZE {
                    let next = if let Some(net) = &source {
                        net.pop().map(|data| (data, 1.))
                    } else {
                        rx.try_recv().ok()
                    };
                    let Some(next) = next else {
                        idle = idle.saturating_add(1);
                        frame.fill(T::from_sample(0.));
                        continue;
                    };
                    (data, scale) = next;
                    off = 0;
                    if idle >= rate / 5 && source.is_some() {
                        warmup = rate / 50;
                    }
                    idle = 0;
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
