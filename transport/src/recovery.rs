//! One set of direct ICE credentials and candidates per attempt. Both peers may
//! advance the round independently. The controlling ICE role never changes.
use super::{Status, session::Signal};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const LIMIT: usize = 48;
const RETRIES: [u64; 4] = [1, 2, 4, 8];

pub(super) struct Recovery {
    pub number: u32,
    started: Instant,
    last_good: Option<Instant>,
    local: Vec<Signal>,
    sent: usize,
    acked: usize,
    resend: Option<Instant>,
    retries: usize,
    peer_auth: bool,
    received: Vec<String>,
    ack_pending: bool,
}

impl Recovery {
    pub fn new(number: u32) -> Self {
        Self {
            number,
            started: Instant::now(),
            last_good: None,
            local: Vec::new(),
            sent: 0,
            acked: 0,
            resend: None,
            retries: 0,
            peer_auth: false,
            received: Vec::new(),
            ack_pending: false,
        }
    }

    pub fn confirmed(&mut self, now: Instant) {
        self.last_good = Some(now);
    }

    pub fn due(&self, now: Instant, interval: Option<Duration>) -> bool {
        if let Some(t) = self.last_good {
            return now.duration_since(t) >= Duration::from_secs(4);
        }
        let delay = interval.unwrap_or_else(|| {
            Duration::from_secs(match self.number {
                1 => 12,
                2 => 25,
                3 => 45,
                _ => 60,
            })
        });
        now.duration_since(self.started) >= delay
    }

    pub fn can_adopt(&self, n: u32, now: Instant) -> bool {
        // Ignore stale rounds and bound the cost of replacing an agent.
        // Early announcements will be repeated until acknowledged.
        n > self.number
            && n < u32::MAX
            && now.duration_since(self.started) >= Duration::from_secs(1)
    }

    pub fn local(&mut self, mut signal: Signal, stats: &mut Status) {
        match &mut signal {
            Signal::Auth(n, ..) if self.local.is_empty() => *n = self.number,
            Signal::Candidate(n, s) if !self.local.is_empty() && self.local.len() <= LIMIT => {
                if self
                    .local
                    .iter()
                    .any(|v| matches!(v,Signal::Candidate(_,old) if old==s))
                {
                    return;
                }
                *n = self.number;
                stats.candidates[0] += 1;
                stats.reflexive[0] += u32::from(s.contains(" typ srflx"));
            }
            _ => return,
        }
        self.local.push(signal);
    }

    pub fn accept(&mut self, signal: Signal, input: &mpsc::Sender<Signal>, stats: &mut Status) {
        match signal {
            Signal::Auth(n, u, p)
                if n == self.number
                    && !u.is_empty()
                    && u.len() <= 128
                    && !p.is_empty()
                    && p.len() <= 256 =>
            {
                if !self.peer_auth {
                    if input.try_send(Signal::Auth(n, u, p)).is_err() {
                        return;
                    }
                    self.peer_auth = true;
                    stats.peer_round = n;
                }
                self.ack_pending = true;
            }
            Signal::Candidate(n, s)
                if n == self.number && self.peer_auth && s.len() < 512 && s.is_ascii() =>
            {
                if self.received.len() < LIMIT && !self.received.contains(&s) {
                    if input.try_send(Signal::Candidate(n, s.clone())).is_err() {
                        return;
                    }
                    stats.candidates[1] += 1;
                    stats.reflexive[1] += u32::from(s.contains(" typ srflx"));
                    self.received.push(s);
                }
                self.ack_pending = true;
            }
            Signal::IceAck(n, count)
                if n == self.number && (count as usize) <= self.local.len() =>
            {
                self.acked = self.acked.max(count as usize);
                stats.confirmed_candidates = self.acked.saturating_sub(1) as u32;
                if self.acked > 0 {
                    stats.peer_round = n;
                }
            }
            _ => {}
        }
    }

    // One cumulative receipt per tick. Retransmit the bounded set if any item
    // is missing, since packet order on a TURN allocation is not guaranteed.
    pub fn flush(&mut self, now: Instant, limit: usize, mut send: impl FnMut(&Signal) -> bool) {
        if self.ack_pending
            && send(&Signal::IceAck(
                self.number,
                (self.received.len() + 1) as u8,
            ))
        {
            self.ack_pending = false;
        }
        if self.acked == self.local.len() || self.last_good.is_some() {
            return;
        }
        if self.sent == self.local.len() {
            if !self.resend.is_some_and(|at| now >= at) {
                return;
            }
            self.sent = 0;
            self.retries += 1;
        }
        for item in self.local[self.sent..].iter().take(limit) {
            if !send(item) {
                break;
            }
            self.sent += 1;
        }
        self.resend = RETRIES
            .get(self.retries)
            .map(|s| now + Duration::from_secs(*s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn auth(n: u32) -> Signal {
        Signal::Auth(n, "user".into(), "pass".into())
    }
    fn candidate(n: u32) -> Signal {
        Signal::Candidate(n, "addr typ srflx".into())
    }

    #[test]
    fn jump_from_one_to_ten_and_ignore_old_rounds() {
        let a = Recovery::new(1);
        assert!(a.can_adopt(10, a.started + Duration::from_secs(2)));
        let b = Recovery::new(10);
        let later = b.started + Duration::from_secs(2);
        for n in [0, 1, 9, 10, u32::MAX] {
            assert!(!b.can_adopt(n, later));
        }
        assert!(!b.can_adopt(11, b.started));
    }

    #[test]
    fn missing_auth_and_lost_ack_recover_without_duplicates() {
        let (tx, mut rx) = mpsc::channel(10);
        let mut a = Recovery::new(10);
        let mut b = Recovery::new(10);
        let mut sa = Status::default();
        let mut sb = Status::default();
        let t = a.started;
        a.local(auth(1), &mut sa);
        a.local(candidate(1), &mut sa);
        a.flush(t, 10, |_| false);
        a.flush(t, 10, |s| {
            if let Signal::Candidate(n, _) = s {
                b.accept(candidate(*n), &tx, &mut sb)
            }
            true
        });
        assert!(rx.try_recv().is_err());
        for seconds in [1, 3] {
            a.flush(t + Duration::from_secs(seconds), 10, |s| {
                b.accept(
                    match s {
                        Signal::Auth(n, ..) => auth(*n),
                        Signal::Candidate(n, _) => candidate(*n),
                        _ => panic!(),
                    },
                    &tx,
                    &mut sb,
                );
                true
            });
            b.flush(t, 10, |s| {
                let Signal::IceAck(10, 2) = s else { panic!() };
                if seconds == 3 {
                    a.accept(Signal::IceAck(10, 2), &tx, &mut sa)
                }
                true
            });
        }
        assert!(matches!(rx.try_recv(), Ok(Signal::Auth(10, ..))));
        assert!(matches!(rx.try_recv(), Ok(Signal::Candidate(10, _))));
        assert!(rx.try_recv().is_err());
        assert_eq!(sb.candidates, [0, 1]);
        assert_eq!(sa.confirmed_candidates, 1);
        a.accept(Signal::IceAck(9, 1), &tx, &mut sa);
        a.flush(t + Duration::from_secs(20), 10, |_| {
            panic!("already acknowledged")
        });
    }

    #[test]
    fn fast_retry_after_loss_then_bounded_backoff() {
        for (n, secs) in [(1, 12), (2, 25), (3, 45), (4, 60), (10, 60)] {
            let mut r = Recovery::new(n);
            let start = r.started;
            assert!(!r.due(start + Duration::from_secs(secs - 1), None));
            assert!(r.due(start + Duration::from_secs(secs), None));
            r.confirmed(start);
            assert!(!r.due(start + Duration::from_secs(3), None));
            assert!(r.due(start + Duration::from_secs(4), None));
        }
    }
}
