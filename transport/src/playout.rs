//! One jitter buffer per incoming stream. Only the mixer's 20 ms clock
//! advances Opus. A socket callback inserts authenticated compressed packets.
use super::{Block, Fallible, RATE, SAMPLES, journal};
use opus::{Channels, Decoder};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) type Shared = Arc<Mutex<Option<Playout>>>;
const FRAME: u64 = 20;
const MIN: usize = 2;
const MAX: usize = 6;
const LIMIT: usize = 12;
const PLC_LIMIT: usize = 3;

pub(super) struct Playout {
    decoder: Decoder,
    packets: BTreeMap<u64, Box<[u8]>>,
    next: u64,
    playing: bool,
    start: Option<Instant>,
    arrival: Option<(u64, Instant)>,
    target: usize,
    depth: usize,
    jitter: f64,
    calm: u16,
    excess: u16,
    provisional: usize,
    concealed: usize,
    gaps: u64,
    late: u64,
    drops: u64,
    fec: u32,
    plc: u32,
}

impl Playout {
    pub fn new() -> Fallible<Self> {
        Ok(Self {
            decoder: Decoder::new(RATE, Channels::Mono)?,
            packets: BTreeMap::new(),
            next: 0,
            playing: false,
            start: None,
            arrival: None,
            target: MIN,
            depth: MIN,
            jitter: 0.,
            calm: 0,
            excess: 0,
            provisional: 0,
            concealed: 0,
            gaps: 0,
            late: 0,
            drops: 0,
            fec: 0,
            plc: 0,
        })
    }
    pub fn metrics(&self, m: &mut journal::Metrics) {
        m.gaps = self.gaps;
        m.late = self.late;
        m.playback_drops = self.drops;
        m.buffer_ms = (self.target as u64 * FRAME) as u8;
        m.fec_attempts = self.fec;
        m.plc = self.plc;
    }
    fn observe(&mut self, seq: u64, now: Instant) {
        if let Some((prev, time)) = self.arrival {
            if seq <= prev {
                return;
            }
            let elapsed = now.saturating_duration_since(time).as_secs_f64() * 1000.;
            // Silence suppression stops the sequence clock. A long pause
            // between adjacent frames isn't network jitter.
            if seq - prev <= LIMIT as u64 && elapsed < 240. {
                let error = (elapsed - (seq - prev) as f64 * FRAME as f64).abs();
                self.jitter += (error - self.jitter) / 16.;
                let wanted = (((20. + 4. * self.jitter) / 20.).ceil() as usize).clamp(MIN, MAX);
                if wanted > self.target {
                    self.target = wanted;
                    self.calm = 0;
                } else if wanted < self.target {
                    self.calm += 1;
                    if self.calm >= 100 {
                        self.target -= 1;
                        self.calm = 0;
                    }
                } else {
                    self.calm = 0;
                }
            }
        }
        self.arrival = Some((seq, now));
    }
    pub fn push(&mut self, data: &[u8], now: Instant) -> bool {
        if !(6..=512).contains(&data.len())
            || opus::packet::get_nb_samples(&data[4..], RATE).ok() != Some(SAMPLES)
        {
            return false;
        }
        let n = u32::from_be_bytes(data[..4].try_into().unwrap());
        // Extend the wrapping sequence around the last high watermark.
        let seq = if let Some((last, _)) = self.arrival {
            last.saturating_add_signed(n.wrapping_sub(last as u32) as i32 as i64)
        } else {
            u64::from(n)
        };
        if seq < self.next || self.packets.contains_key(&seq) {
            self.late += 1;
            return false;
        }
        self.observe(seq, now);
        if self.playing && seq.saturating_sub(self.next) >= LIMIT as u64
            || self.packets.len() >= LIMIT
        {
            // Never play a seconds-long backlog after suspend or a route outage.
            self.drops += self.packets.len() as u64;
            self.packets.clear();
            self.playing = false;
            self.start = None;
            self.excess = 0;
            self.next = seq;
            let _ = self.decoder.reset_state();
        }
        if !self.playing {
            self.start.get_or_insert(now);
        }
        self.packets.insert(seq, data[4..].into());
        true
    }
    fn decode(&mut self, packet: &[u8], fec: bool) -> Option<Block> {
        let mut pcm = [0i16; SAMPLES];
        if self.decoder.decode(packet, &mut pcm, fec).ok()? != SAMPLES {
            return None;
        }
        Some(std::array::from_fn(|i| pcm[i / 2].to_le_bytes()[i % 2]))
    }
    fn conceal(&mut self) -> Option<Block> {
        if self.concealed >= PLC_LIMIT {
            return None;
        }
        self.concealed += 1;
        self.plc = self.plc.saturating_add(1);
        self.decode(&[], false)
    }
    pub fn render(&mut self, now: Instant) -> Option<Block> {
        if !self.playing {
            let since = self.start?;
            if now.saturating_duration_since(since)
                < Duration::from_millis(FRAME * self.target as u64)
            {
                return None;
            }
            self.next = *self.packets.first_key_value()?.0;
            self.start = None;
            self.playing = true;
            self.depth = self.target;
            self.provisional = 0;
            self.concealed = 0;
        }
        let Some((&front, _)) = self.packets.first_key_value() else {
            // A missing tail might be DTX. Do not spend sequence numbers
            // until a later arrival confirms which packets were lost.
            if self.concealed >= PLC_LIMIT {
                self.playing = false;
                self.excess = 0;
                return None;
            }
            self.provisional += 1;
            return self.conceal();
        };
        if self.provisional > 0 {
            let covered = (front - self.next).min(self.provisional as u64);
            self.gaps += covered;
            self.next += covered;
            if covered < self.provisional as u64 {
                // PLC also bought us time when a packet was merely delayed.
                self.depth = (self.depth + self.provisional - covered as usize).min(MAX);
                self.target = self.target.max(self.depth);
                self.calm = 0;
            }
            self.provisional = 0;
        }
        if front > self.next {
            // If jitter has risen during continuous speech, wait another
            // tick for a reordered frame before committing to a loss.
            if self.depth < self.target && self.concealed == 0 && self.packets.len() < self.target {
                self.depth += 1;
                return self.conceal();
            }
            // Skip the oldest part of a long outage, preserving the chance
            // to use the next packet's redundancy for the most recent loss.
            let budget = PLC_LIMIT.saturating_sub(self.concealed) as u64;
            let skip = (front - self.next).saturating_sub(budget);
            self.gaps += skip;
            self.next += skip;
            let missing = front - self.next;
            if missing > 0 {
                self.gaps += 1;
                self.next += 1;
                if missing == 1 {
                    // Decode recovery data WITHOUT removing the following
                    // packet. Opus itself uses PLC when LBRR isn't present.
                    self.fec = self.fec.saturating_add(1);
                    let mut pcm = [0i16; SAMPLES];
                    if self
                        .decoder
                        .decode(&self.packets[&front], &mut pcm, true)
                        .ok()
                        == Some(SAMPLES)
                    {
                        self.concealed += 1;
                        return Some(std::array::from_fn(|i| pcm[i / 2].to_le_bytes()[i % 2]));
                    }
                }
                return self.conceal();
            }
        }
        let packet = self.packets.remove(&self.next)?;
        self.next += 1;
        let Some(mut out) = self.decode(&packet, false) else {
            self.drops += 1;
            return self.conceal();
        };
        self.concealed = 0;
        // Correct persistent sender/receiver clock skew slowly. Blend two
        // adjacent decoded frames into one instead of chopping at a boundary.
        if self.packets.len() > self.target {
            self.excess += 1;
            if self.excess >= 100 && self.packets.contains_key(&self.next) {
                let following = self.packets.remove(&self.next)?;
                self.next += 1;
                self.excess = 0;
                self.depth = self.depth.saturating_sub(1).max(MIN);
                if let Some(b) = self.decode(&following, false) {
                    for i in 0..SAMPLES {
                        let j = i * 2;
                        let a = i16::from_le_bytes([out[j], out[j + 1]]) as i32;
                        let b = i16::from_le_bytes([b[j], b[j + 1]]) as i32;
                        let s = a + (b - a) * i as i32 / SAMPLES as i32;
                        out[j..j + 2].copy_from_slice(&(s as i16).to_le_bytes());
                    }
                }
            }
        } else {
            self.excess = 0;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests;
