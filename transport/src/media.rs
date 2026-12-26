use super::*;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

pub struct Codec {
    encoder: Encoder,
    decoder: Decoder,
    seq: u32,
    last: u32,
    quiet: u32,
    pub(crate) gaps: u64,
    pub(crate) late: u64,
}
impl Codec {
    pub fn new() -> Fallible<Self> {
        let mut encoder = Encoder::new(RATE, Channels::Mono, Application::Voip)?;
        encoder.set_bitrate(Bitrate::Bits(40_000))?;
        // Keep 20 ms frames and the existing bitrate. Opus can spend part of
        // its budget on the previous speech frame when the mode supports LBRR.
        encoder.set_inband_fec(true)?;
        encoder.set_packet_loss_perc(10)?;
        encoder.set_dtx(true)?;
        encoder.set_complexity(5)?;
        Ok(Self {
            encoder,
            decoder: Decoder::new(RATE, Channels::Mono)?,
            seq: 0,
            last: 0,
            quiet: 0,
            gaps: 0,
            late: 0,
        })
    }
    pub fn encode(&mut self, b: Block, out: &mut [u8; 512]) -> Option<usize> {
        let samples: [i16; SAMPLES] =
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
            self.late += 1;
            return None;
        }
        let mut samples = [0i16; SAMPLES];
        if self.decoder.decode(&b[4..], &mut samples, false).ok()? != SAMPLES {
            return None;
        }
        self.gaps += u64::from(seq - self.last - 1);
        self.last = seq;
        Some(std::array::from_fn(|i| samples[i / 2].to_le_bytes()[i % 2]))
    }
}
