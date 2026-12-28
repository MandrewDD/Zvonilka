//! In-memory call timeline. Only typed technical fields cross the peer channel.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const LIMIT: usize = 4096;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum AccessError {
    Http(u16),
    Timeout,
    Connect,
    Decode,
    Other,
}
impl From<&reqwest::Error> for AccessError {
    fn from(e: &reqwest::Error) -> Self {
        if let Some(code) = e.status() {
            Self::Http(code.as_u16())
        } else if e.is_timeout() {
            Self::Timeout
        } else if e.is_connect() {
            Self::Connect
        } else if e.is_decode() {
            Self::Decode
        } else {
            Self::Other
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Stage {
    #[default]
    Idle,
    Init,
    Gather,
    Checks,
    Connected,
    SendFailed,
    SendTimeout,
    ReceiveFailed,
    InitFailed,
    GatherFailed,
    ChecksFailed,
    Closed,
}
impl Stage {
    pub fn down(self) -> Self {
        match self {
            Self::Init => Self::InitFailed,
            Self::Gather => Self::GatherFailed,
            Self::Checks => Self::ChecksFailed,
            Self::Connected => Self::Closed,
            other => other,
        }
    }
}
const SAMPLE: u64 = 5000;
macro_rules! states {
    ($($tag:ident => $text:literal),*) => {
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
        enum State {Unknown,$($tag),*}
        fn state(value:&str)->State {match value {$($text=>State::$tag,)*_=>State::Unknown}}
    }
}
states! {
    None=>"", Connecting=>"Подключение…", Waiting=>"Ждём собеседника", Exchange=>"Устанавливаем связь…",
    Retry=>"Нет связи. Повторяем…", Closed=>"Комната закрыта или недоступна", Routes=>"Проверяем маршруты…",
    HttpExchange=>"Согласование по HTTPS…", HttpFallback=>"Пробуем через HTTPS…",
    HttpVoiceWait=>"HTTPS · ждём голосовой канал…", DirectRetry=>"Нет прямой связи · повторяем…",
    DirectCheck=>"Проверяем прямую связь…", HttpKeys=>"HTTPS · обмен ключами", WsKeys=>"WebSocket · обмен ключами",
    WsConnect=>"WebSocket · ожидание или подключение", HttpNoPeer=>"HTTPS · нет данных участника",
    WsNoPeer=>"WebSocket · нет данных участника", NoVoiceRoute=>"Не подтверждён голосовой маршрут",
    HTTPS=>"HTTPS", WebSocket=>"WebSocket", Initial=>"вход", Local=>"локально", Peer=>"собеседник",
    Checking=>"проверка", Restart=>"повтор проверки", Idle=>"ожидание", Disabled=>"отключён",
    Lost=>"потерян ответ", Request=>"запрос", Denied=>"нет доступа", CredentialsFailed=>"ошибка получения доступа",
    Timeout=>"нет ответа", Ready=>"доступно", QuicDirect=>"Напрямую · Iroh QUIC", DirectUDP=>"Напрямую · ICE UDP", TurnTLS=>"TURN · TLS", TurnUDP=>"TURN · UDP"
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Changes {
    stages: [Stage; 2],
    signal_down: bool,
    mode: Mode,
    signal: State,
    route: State,
    last_error: State,
    retries: u32,
    ice: State,
    iroh: State,
    round: u32,
    peer_round: u32,
    initiator: State,
    candidates: [u32; 2],
    stun: [u32; 2],
    confirmed: u32,
    direct_losses: u32,
    turn: State,
    turn_tls: bool,
    turn_access_error: Option<AccessError>,
    muted: bool,
    peer_muted: Option<bool>,
}
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Metrics {
    pub buffer_ms: u8,
    pub fec_attempts: u32,
    pub plc: u32,
    pub rtt_ms: [Option<u32>; 4],
    pub timeouts: [u32; 4],
    pub gaps: u64,
    pub late: u64,
    pub playback_drops: u64,
    pub send_drops: u64,
    pub rejected_audio: u64,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) struct Entry {
    seq: u64,
    elapsed_ms: u64,
    os: Platform,
    version: [u8; 3],
    state: Changes,
    sent: u64,
    received: u64,
    metrics: Metrics,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Platform {
    Windows,
    Android,
    Other,
}
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Message {
    Row(u32, u64, Entry),
    Ack(u32, u64),
    Off(u32),
    Routes(u32, Vec<Sample>),
}

// Scoped to a fresh per-call public key. No names, addresses or keys in exports.
fn tag(p: Peer) -> u32 {
    u32::from_be_bytes(
        Sha256::new()
            .chain_update(b"zvonilka/diagnostics/1")
            .chain_update(p)
            .finalize()[..4]
            .try_into()
            .unwrap(),
    )
}
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Sample(u32, State, Option<u32>, Option<u32>, u32, u32, u64);
pub(super) fn sample(peer: Peer, s: &Status) -> Sample {
    Sample(
        tag(peer),
        state(s.label()),
        s.metrics.rtt_ms[0],
        s.metrics.rtt_ms[3],
        s.metrics.timeouts[0],
        s.metrics.timeouts[3],
        s.metrics.gaps,
    )
}

#[derive(Default)]
struct Incoming {
    routes: VecDeque<(u64, Vec<Sample>)>,
    epoch: u32,
    revoked: bool,
    entries: VecDeque<Entry>,
    offset: Option<i64>,
    ack: Option<(u32, u64)>,
    dropped: u64,
}
struct Book {
    host: bool,
    start: Instant,
    unix_ms: u64,
    peer: Option<Peer>,
    local: VecDeque<Entry>,
    next: u64,
    incoming: Incoming,
    enabled: bool,
    epoch: u32,
    cursor: u64,
    last_tx: Option<(u64, u64)>,
    refresh: bool,
    off_pending: bool,
}
impl Book {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}
#[derive(Clone)]
pub struct Journal(Arc<Mutex<Book>>);
impl Journal {
    pub(super) fn new(host: bool) -> Self {
        Self(Arc::new(Mutex::new(Book {
            host,
            start: Instant::now(),
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            peer: None,
            local: VecDeque::new(),
            next: 1,
            incoming: Incoming::default(),
            enabled: false,
            epoch: 0,
            cursor: 1,
            last_tx: None,
            refresh: true,
            off_pending: false,
        })))
    }
    pub fn share(&self, enable: bool) {
        let mut b = self.0.lock().unwrap();
        if b.enabled == enable {
            return;
        }
        b.epoch += 1;
        b.enabled = enable;
        b.cursor = b.next;
        b.last_tx = None;
        b.refresh = true;
        b.off_pending = !enable && b.peer.is_some();
    }
    pub fn peer_count(&self) -> usize {
        self.0.lock().unwrap().incoming.entries.len()
    }
    pub(super) fn bind(&self, peer: Peer) {
        let mut b = self.0.lock().unwrap();
        if b.peer.is_some_and(|p| p != peer) {
            b.incoming = Incoming::default();
            b.cursor = b.next;
            b.off_pending = false;
            b.epoch += 1;
        }
        b.peer = Some(peer);
        b.last_tx = None;
        b.refresh = true;
    }
    pub(super) fn record(&self, s: &Status, muted: bool) {
        let changes = Changes {
            stages: s.stages,
            signal_down: s.signal_down,
            mode: s.mode,
            signal: state(s.signal),
            route: state(s.label()),
            last_error: state(s.last_error),
            retries: s.retries,
            ice: state(s.direct),
            iroh: state(s.iroh),
            round: s.rounds,
            peer_round: s.peer_round,
            initiator: state(s.round_source),
            candidates: s.candidates,
            stun: s.reflexive,
            confirmed: s.confirmed_candidates,
            direct_losses: s.direct_losses,
            turn: state(s.turn),
            turn_tls: s.tls,
            turn_access_error: s.turn_access_error,
            muted,
            peer_muted: s.remote.as_ref().map(|(_, m)| *m),
        };
        let mut b = self.0.lock().unwrap();
        let now = b.now();
        if !b.refresh
            && b.local
                .back()
                .is_some_and(|e| e.state == changes && now - e.elapsed_ms < SAMPLE)
        {
            return;
        }
        b.refresh = false;
        let seq = b.next;
        b.next += 1;
        if b.local.len() >= LIMIT {
            b.local.pop_front();
        }
        b.local.push_back(Entry {
            seq,
            elapsed_ms: now,
            os: if cfg!(target_os = "windows") {
                Platform::Windows
            } else if cfg!(target_os = "android") {
                Platform::Android
            } else {
                Platform::Other
            },
            version: VERSION,
            state: changes,
            sent: s.sent,
            received: s.received,
            metrics: s.metrics,
        });
    }
    // One outstanding record, cumulative progress across reconnections. An ACK
    // is independent of permission to send our own timeline.
    pub(super) fn send(&self, slow: bool, send: impl FnOnce(Message) -> bool) {
        let mut b = self.0.lock().unwrap();
        if let Some((epoch, seq)) = b.incoming.ack.take() {
            send(Message::Ack(epoch, seq));
            return;
        }
        if !b.enabled && !b.off_pending {
            return;
        }
        let now = b.now();
        if b.last_tx
            .is_some_and(|(_, at)| now - at < if slow { 2500 } else { 1000 })
        {
            return;
        }
        let (seq, msg) = if b.enabled {
            let Some(first) = b.local.front() else { return };
            let Some(&e) = b.local.get(b.cursor.saturating_sub(first.seq) as usize) else {
                return;
            };
            (e.seq, Message::Row(b.epoch, now, e))
        } else {
            (0, Message::Off(b.epoch))
        };
        if send(msg) {
            b.last_tx = Some((seq, now))
        }
    }
    pub(super) fn snapshots(
        &self,
        routes: impl FnOnce() -> Vec<Sample>,
        send: impl FnOnce(Message),
    ) {
        let b = self.0.lock().unwrap();
        if b.enabled {
            let v = routes();
            if !v.is_empty() {
                send(Message::Routes(b.epoch, v));
            }
        }
    }
    pub(super) fn receive(&self, msg: Message, rtt: Option<u32>) {
        let mut b = self.0.lock().unwrap();
        let now = b.now();
        match msg {
            Message::Routes(epoch, v)
                if epoch == b.incoming.epoch
                    && epoch != 0
                    && !b.incoming.revoked
                    && v.len() <= 8 =>
            {
                let rows = &mut b.incoming.routes;
                if rows
                    .back()
                    .is_none_or(|(t, _)| now.saturating_sub(*t) >= 1000)
                {
                    if rows.len() >= 720 {
                        rows.pop_front();
                    }
                    rows.push_back((now, v));
                }
            }
            Message::Ack(epoch, seq) => {
                if b.epoch == epoch && b.last_tx.is_some_and(|(id, _)| id == seq) {
                    b.last_tx = None;
                    if seq == 0 {
                        b.off_pending = false
                    } else {
                        b.cursor = seq + 1
                    }
                }
            }
            Message::Off(epoch) if epoch >= b.incoming.epoch => {
                b.incoming = Incoming {
                    epoch,
                    revoked: true,
                    ack: Some((epoch, 0)),
                    ..Default::default()
                };
            }
            Message::Row(epoch, sent, e)
                if epoch >= b.incoming.epoch
                    && epoch != 0
                    && e.seq != 0
                    && sent <= 31_536_000_000
                    && e.elapsed_ms <= sent =>
            {
                let p = &mut b.incoming;
                if epoch > p.epoch {
                    *p = Incoming {
                        epoch,
                        ..Default::default()
                    }
                }
                if p.revoked {
                    return;
                }
                p.ack = Some((epoch, e.seq));
                if let Some(last) = p.entries.back() {
                    if last.seq >= e.seq || last.elapsed_ms > e.elapsed_ms {
                        return;
                    }
                    p.dropped += e.seq - last.seq - 1;
                }
                let offset = now as i64 - sent as i64 - i64::from(rtt.unwrap_or_default() / 2);
                p.offset = Some(p.offset.map_or(offset, |v| v.min(offset)));
                if p.entries.len() >= LIMIT {
                    p.entries.pop_front();
                    p.dropped += 1;
                }
                p.entries.push_back(e);
            }
            _ => {}
        }
    }
    pub fn export(&self) -> String {
        #[derive(Serialize)]
        struct Row {
            t_ms: i64,
            side: &'static str,
            #[serde(flatten)]
            data: Entry,
        }
        let b = self.0.lock().unwrap();
        let (local, remote) = if b.host {
            ("host", "guest")
        } else {
            ("guest", "host")
        };
        let p = &b.incoming;
        let offset = p.offset.unwrap_or_default();
        let mut timeline: Vec<_> = b
            .local
            .iter()
            .map(|e| Row {
                t_ms: e.elapsed_ms as i64,
                side: local,
                data: *e,
            })
            .chain(p.entries.iter().map(|e| Row {
                t_ms: e.elapsed_ms as i64 + offset,
                side: remote,
                data: *e,
            }))
            .collect();
        let report = serde_json::json!({
            "peer_tag":b.peer.map(tag),"peer_routes":p.routes,
            "peer_route_fields":["peer_tag","path","ice_ms","iroh_ms","ice_timeouts","iroh_timeouts","opus_gaps"],
            "schema":"zvonilka-call-1","local_side":local,"local_start_unix_ms":b.unix_ms,"export_elapsed_ms":b.now(),
            "sharing":b.enabled,"local_events":b.local.len(),"local_evicted":b.next-1-b.local.len() as u64,
            "peer_events":p.entries.len(),"peer_missing_or_evicted":p.dropped,"peer_offset_estimate_ms":p.offset,
            "peer_status":if p.revoked{"disabled"}else if p.entries.is_empty(){"no_data"}else{"received_so_far"},
            "rtt_and_timeout_order":["direct","turn","websocket","iroh"],"stages_order":["direct","turn"],"candidate_order":["local","remote"],
        });
        drop(b);
        timeline.sort_by_key(|r| r.t_ms);
        #[derive(Serialize)]
        struct Export {
            #[serde(flatten)]
            metadata: serde_json::Value,
            timeline: Vec<Row>,
        }
        serde_json::to_string(&Export {
            metadata: report,
            timeline,
        })
        .unwrap()
    }
}
const VERSION: [u8; 3] = if cfg!(windows) { [0, 9, 5] } else { [0, 9, 3] };

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(j: &Journal) -> Option<Message> {
        let mut msg = None;
        j.send(false, |m| {
            msg = Some(m);
            true
        });
        msg
    }
    fn copy(m: &Message) -> Message {
        serde_json::from_slice(&serde_json::to_vec(m).unwrap()).unwrap()
    }
    #[test]
    fn consent_and_reliable_delivery() {
        let a = Journal::new(true);
        let b = Journal::new(false);
        let mut s = Status {
            remote: Some(("PRIVATE".into(), false)),
            ..Default::default()
        };
        a.bind([1; 32]);
        a.record(&s, true);
        assert!(packet(&a).is_none());
        a.share(true);
        assert!(packet(&a).is_none());
        s.rounds = 2;
        a.record(&s, true);
        let row = packet(&a).unwrap();
        b.receive(copy(&row), Some(14));
        assert_eq!(b.peer_count(), 1);
        assert!(!b.export().contains("PRIVATE"));
        assert!(!b.export().contains("\"round\":0"));
        a.snapshots(|| vec![sample([9; 32], &s)], |m| b.receive(m, None));
        assert_eq!(b.0.lock().unwrap().incoming.routes.len(), 1);
        let _lost = packet(&b);
        a.bind([1; 32]);
        b.receive(packet(&a).unwrap(), None);
        a.receive(packet(&b).unwrap(), None);
        assert_eq!(b.peer_count(), 1);
        assert!(packet(&a).is_none());
        a.share(false);
        b.receive(packet(&a).unwrap(), None);
        b.receive(row, None);
        a.snapshots(
            || panic!("sharing disabled"),
            |_| panic!("sharing disabled"),
        );
        assert!(b.0.lock().unwrap().incoming.routes.is_empty());
        assert_eq!(b.peer_count(), 0);
        a.receive(packet(&b).unwrap(), None);
        assert!(packet(&a).is_none());
        a.share(true);
        a.record(&s, false);
        b.receive(packet(&a).unwrap(), None);
        assert_eq!(b.peer_count(), 1);
        a.bind([2; 32]);
        assert!(packet(&a).is_none());
        b.bind([1; 32]);
        b.bind([2; 32]);
        assert_eq!(b.peer_count(), 0);
    }
    #[test]
    fn bounded_and_fits_control_packet() {
        let a = Journal::new(true);
        a.share(true);
        for i in 0..LIMIT + 3 {
            a.record(
                &Status {
                    rounds: i as u32,
                    ..Default::default()
                },
                true,
            );
        }
        let mut e = *a.0.lock().unwrap().local.front().unwrap();
        assert_eq!(e.seq, 4);
        e.state.last_error = State::NoVoiceRoute;
        e.state.turn_access_error = Some(AccessError::Http(429));
        e.state.stages = [Stage::ReceiveFailed; 2];
        e.state.route = State::HttpVoiceWait;
        e.state.candidates = [u32::MAX; 2];
        e.state.stun = e.state.candidates;
        e.metrics = Metrics {
            rtt_ms: [Some(2999); 4],
            timeouts: [u32::MAX; 4],
            gaps: u64::MAX,
            late: u64::MAX,
            playback_drops: u64::MAX,
            send_drops: u64::MAX,
            rejected_audio: u64::MAX,
            buffer_ms: 120,
            fec_attempts: u32::MAX,
            plc: u32::MAX,
        };
        e.sent = u64::MAX;
        e.received = e.sent;
        let signal = session::Signal::Diag(Message::Row(u32::MAX, u64::MAX, e));
        assert!(serde_json::to_vec(&signal).unwrap().len() <= zvonilka_core::MAX_PAYLOAD);
    }
}
