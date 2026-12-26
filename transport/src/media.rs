use super::*;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

pub struct Codec {
    encoder: Encoder,
    decoder: Decoder,
    seq: u32,
    last: u32,
    quiet: u32,
}
impl Codec {
    pub fn new() -> Fallible<Self> {
        let mut encoder = Encoder::new(16000, Channels::Mono, Application::Voip)?;
        encoder.set_bitrate(Bitrate::Bits(24000))?;
        encoder.set_dtx(true)?;
        encoder.set_complexity(5)?;
        Ok(Self {
            encoder,
            decoder: Decoder::new(16000, Channels::Mono)?,
            seq: 0,
            last: 0,
            quiet: 0,
        })
    }
    pub fn encode(&mut self, b: Block, out: &mut [u8; 512]) -> Option<usize> {
        let samples: [i16; 320] =
            std::array::from_fn(|i| i16::from_le_bytes([b[2 * i], b[2 * i + 1]]));
        if samples.iter().all(|x| x.unsigned_abs() < 40) {
            self.quiet = self.quiet.saturating_add(1)
        } else {
            self.quiet = 0
        }
        if self.quiet > 15 {
            return None;
        }
        let n = self.encoder.encode(&samples, &mut out[4..]).ok()?;
        if n <= 1 {
            return None;
        }
        self.seq += 1;
        out[..4].copy_from_slice(&self.seq.to_be_bytes());
        Some(n + 4)
    }
    pub fn decode(&mut self, b: &[u8]) -> Option<Block> {
        if !(6..=512).contains(&b.len()) {
            return None;
        }
        let seq = u32::from_be_bytes(b[..4].try_into().ok()?);
        if seq <= self.last {
            return None;
        }
        let mut samples = [0i16; 320];
        if self.decoder.decode(&b[4..], &mut samples, false).ok()? != 320 {
            return None;
        }
        self.last = seq;
        Some(std::array::from_fn(|i| samples[i / 2].to_le_bytes()[i % 2]))
    }
}
