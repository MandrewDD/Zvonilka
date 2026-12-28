//! Zvonilka group internet transport. Audio, signalling and route
//! health run independently of the UI and of the OS window event loop.
mod group;
mod quic;
pub use group::{Participant, SessionJournal};
pub mod account;
pub mod chat;
pub mod photo;
pub mod events;
mod https;
mod ice;
mod journal;
pub use journal::Journal;
mod media;
mod playout;
mod recovery;
mod relay;
mod session;
#[cfg(test)]
mod tests;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use zvonilka_core::{Call, DeviceKey, Path, Peer, SessionId};

const PREFIX: &str = "zvonilka://join/zv5_";
const INVALID: &str = "Нужна ссылка из интернет-версии Rust";
const ERR: &str = "Не удалось запустить соединение";
#[cfg(target_os = "android")]
pub use iroh::dns::install_android_jni_context;
pub use media::Codec;
pub use zvonilka_audio::{Block, Microphone, RATE, SAMPLES, SIZE};
/// Applies to voice only. Encrypted signalling still uses the rendezvous service.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Deserialize,
    serde::Serialize,
)]
pub enum Mode {
    #[default]
    Auto,
    NoTurn,
    DirectOnly,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Автоматически",
            Self::NoTurn => "Без TURN",
            Self::DirectOnly => "Только напрямую",
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Status {
    peer: Option<Peer>,
    meeting: Option<account::Meeting>,
    full: bool,
    pub iroh: &'static str,
    metrics: journal::Metrics,
    stages: [journal::Stage; 2],
    signal_down: bool,
    turn_access_error: Option<journal::AccessError>,
    pub mode: Mode,
    waiting_http: bool,
    pub signal: &'static str,
    pub last_error: &'static str,
    pub remote: Option<(String, bool)>,
    pub path: Option<Path>,
    pub tls: bool,
    pub reason: &'static str,
    pub sent: u64,
    pub received: u64,
    pub retries: u32,
    pub candidates: [u32; 2],
    pub rounds: u32,
    pub peer_round: u32,
    pub confirmed_candidates: u32,
    pub round_source: &'static str,
    pub direct_losses: u32,
    pub reflexive: [u32; 2],
    pub turn: &'static str,
    pub direct: &'static str,
    pub ended: bool,
}
impl Status {
    pub fn label(&self) -> &'static str {
        match self.path {
            Some(Path::Iroh) => "Напрямую · Iroh QUIC",
            Some(Path::Direct) => "Напрямую · ICE UDP",
            Some(Path::Turn) if self.tls => "TURN · TLS",
            Some(Path::Turn) => "TURN · UDP",
            Some(Path::WebSocket) => "WebSocket",
            _ => self.reason,
        }
    }
    pub fn report(&self) -> String {
        format!(
            "Звонилка Rust\nРежим — {}\nСогласование — {}\nПоследний сбой — {}\nКанал — {}\nICE — {}, попытка {}, адресов {} / {}, из них STUN {} / {}\nICE — инициатор {}, последняя попытка собеседника {}, подтверждено адресов {}, потерь прямой связи {}\nIroh — {} · RTT ICE / Iroh {} / {} мс · таймауты {} / {}\nTURN — {}\nOpus, отправлено {} · получено {}\nБуфер · цель {} мс · опоздали {} · попыток FEC {} · PLC {}\nПовторов соединения {}",
            self.mode.label(),
            self.signal,
            if self.last_error.is_empty() {
                "нет"
            } else {
                self.last_error
            },
            self.label(),
            self.direct,
            self.rounds,
            self.candidates[0],
            self.candidates[1],
            self.reflexive[0],
            self.reflexive[1],
            self.round_source,
            self.peer_round,
            self.confirmed_candidates,
            self.direct_losses,
            self.iroh,
            self.metrics.rtt_ms[0].map_or_else(|| "—".into(), |n| n.to_string()),
            self.metrics.rtt_ms[3].map_or_else(|| "—".into(), |n| n.to_string()),
            self.metrics.timeouts[0],
            self.metrics.timeouts[3],
            self.turn,
            self.sent,
            self.received,
            self.metrics.buffer_ms,
            self.metrics.late,
            self.metrics.fec_attempts,
            self.metrics.plc,
            self.retries
        )
    }
}

#[derive(Clone, Copy, Default)]
struct Policy {
    quic: bool,
    probe_only: bool,
    test_ws: Option<std::net::SocketAddr>,
    mode: Mode,
    #[cfg(test)]
    block_ws: bool,
    #[cfg(test)]
    drop_round: u32,
    #[cfg(test)]
    lose_direct: bool,
    #[cfg(test)]
    break_hello: bool,
    no_direct: bool,
    no_turn: bool,
    no_wss_media: bool,
    tls_only: bool,
    direct_delay: Duration,
    retry_after: Option<Duration>,
    guest_only_pass: bool,
}
#[derive(Clone)]
struct Endpoint {
    host: bool,
    key: Arc<DeviceKey>,
    owner: Peer,
    id: SessionId,
    room: String,
    name: String,
    policy: Policy,
}
impl Endpoint {
    fn new(
        invite: Option<&str>,
        name: &str,
        policy: Policy,
    ) -> Result<(Self, String), &'static str> {
        let key = DeviceKey::generate().map_err(|_| ERR)?;
        let (owner, id) = if let Some(text) = invite {
            let short = text
                .trim()
                .strip_prefix(PREFIX)
                .filter(|s| s.len() == 64)
                .ok_or(INVALID)?;
            let bytes: [u8; 48] = B64
                .decode(short)
                .map_err(|_| INVALID)?
                .try_into()
                .map_err(|_| INVALID)?;
            (
                bytes[16..].try_into().unwrap(),
                bytes[..16].try_into().unwrap(),
            )
        } else {
            (
                key.public(),
                Call::start(key.public()).map_err(|_| ERR)?.id(),
            )
        };
        let mut data = id.to_vec();
        data.extend(owner);
        let link = format!("{PREFIX}{}", B64.encode(&data));
        let room = format!("zv1-{}", B64.encode(Sha256::digest(&data)));
        Ok((
            Self {
                host: invite.is_none(),
                key: Arc::new(key),
                owner,
                id,
                room,
                name: display_name(name),
                policy,
            },
            link,
        ))
    }
}

pub fn display_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    if s.is_empty() {
        "Ноу нейм".to_owned()
    } else {
        s
    }
}
pub struct Internet {
    pub journal: SessionJournal,
    view: Arc<group::View>,
    pub host: bool,
    pub link: String,
    pub saved_id: Option<String>,
    pub public_key: String,
    status: watch::Receiver<Status>,
    shared: Arc<Audio>,
    cancel: CancellationToken,
    done: std::sync::mpsc::Receiver<()>,
}
struct Audio {
    muted: AtomicBool,
    reported_muted: AtomicBool,
    source: mpsc::Sender<Block>,
    sink: Mutex<std::sync::mpsc::Receiver<Block>>,
}
impl Audio {
    fn set_microphone(&self, muted: bool, standby: bool) {
        self.muted.store(muted || standby, Ordering::Relaxed);
        self.reported_muted.store(muted, Ordering::Relaxed);
    }
}
pub struct AudioIn(Arc<Audio>);
impl AudioIn {
    pub fn push(&self, samples: Block) {
        if !self.0.muted.load(Ordering::Relaxed) {
            let _ = self.0.source.try_send(samples);
        }
    }
}
pub struct AudioOut(Arc<Audio>);
impl AudioOut {
    pub fn pop(&self) -> Option<Block> {
        self.0.sink.try_lock().ok()?.try_recv().ok()
    }
}
struct Context {
    mesh: group::Mesh,
    journal: Journal,
    local: Endpoint,
    status: watch::Sender<Status>,
    audio: Arc<Audio>,
    mic: mpsc::Receiver<Arc<Vec<u8>>>,
    out: playout::Shared,
    stop: CancellationToken,
}
impl Internet {
    pub fn start(invite: Option<&str>, name: &str) -> Result<Self, &'static str> {
        Self::start_with_mode(invite, name, Mode::Auto)
    }
    pub fn start_with_mode(
        invite: Option<&str>,
        name: &str,
        mode: Mode,
    ) -> Result<Self, &'static str> {
        Self::open(
            invite,
            name,
            Policy {
                mode,
                quic: true,
                ..Default::default()
            },
        )
    }
    fn open(invite: Option<&str>, name: &str, policy: Policy) -> Result<Self, &'static str> {
        let saved = invite
            .and_then(|s| s.strip_prefix("zvonilka://room/"))
            .and_then(|s| s.split_once('/'))
            .filter(|(id, token)| {
                [id, token]
                    .iter()
                    .all(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            });
        let (mut local, mut link) =
            Endpoint::new(if saved.is_some() { None } else { invite }, name, policy)?;
        let saved_id = saved.map(|(id, _)| id.to_owned());
        if let Some(id) = &saved_id {
            // The permanent ID is just a namespace. A fresh key pair on every
            // entry makes each pair's Noise handshake and rendezvous unique.
            local
                .id
                .copy_from_slice(&Sha256::digest(id.as_bytes())[..16]);
            local.owner = [0; 32];
            local.host = false;
            link = invite.unwrap().to_owned();
        }
        let public_key = B64.encode(local.key.public());
        let host = local.host;
        let (tx, status) = watch::channel(Status {
            mode: policy.mode,
            reason: "Подключение…",
            ..Default::default()
        });
        let cancel = CancellationToken::new();
        let (source, mic) = mpsc::channel(6);
        let (out, sink) = std::sync::mpsc::sync_channel(5);
        let shared = Arc::new(Audio {
            source,
            sink: Mutex::new(sink),
            muted: AtomicBool::new(true),
            reported_muted: AtomicBool::new(true),
        });
        let journal = SessionJournal::default();
        let view = Arc::new(group::View::default());
        let manager = group::Manager {
            journal: journal.clone(),
            permanent: saved_id.is_some(),
            view: view.clone(),
            local,
            status: tx,
            audio: shared.clone(),
            mic,
            out,
            stop: cancel.clone(),
        };
        let (finished, done) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("zv-call".into())
            .spawn(move || {
                // reqwest, tungstenite and TURN share the same ring provider.
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                if let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    rt.block_on(manager.run());
                    let _ = finished.send(());
                    rt.shutdown_timeout(Duration::from_secs(1));
                }
            })
            .map_err(|_| ERR)?;
        Ok(Self {
            journal,
            saved_id,
            public_key,
            view,
            host,
            link,
            status,
            shared,
            cancel,
            done,
        })
    }
    pub fn input(&self) -> AudioIn {
        AudioIn(self.shared.clone())
    }
    pub fn output(&self) -> AudioOut {
        AudioOut(self.shared.clone())
    }
    pub fn mute(&self, mute: bool) {
        self.set_microphone(mute, false);
    }
    /// Push-to-talk in standby is silent but appears available in the roster.
    /// The sender and every outbound audio queue still use the stricter gate.
    pub fn set_microphone(&self, muted: bool, standby: bool) {
        self.shared.set_microphone(muted, standby);
    }
    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }
    pub fn status(&self) -> Status {
        let mut s = self.status.borrow().clone();
        if self.status.has_changed().is_err() && !s.ended {
            s.ended = true;
            s.reason = "Сбой сетевой службы";
        }
        s
    }
}
impl Drop for Internet {
    fn drop(&mut self) {
        self.mute(true);
        self.cancel.cancel();
        // Leave time for the encrypted goodbye even when closing the window.
        let _ = self.done.recv_timeout(Duration::from_millis(140));
    }
}

type Fallible<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[test]
fn standby_blocks_pcm_without_reporting_mute() {
    let (source, mut queue) = mpsc::channel(4);
    let (_, sink) = std::sync::mpsc::sync_channel(1);
    let shared = Arc::new(Audio {
        source,
        sink: Mutex::new(sink),
        muted: AtomicBool::new(true),
        reported_muted: AtomicBool::new(true),
    });
    let mic = AudioIn(shared.clone());
    for (muted, standby) in [
        (true, false),
        (false, true),
        (false, false),
        (false, true),
        (true, true),
    ] {
        shared.set_microphone(muted, standby);
        mic.push([1; SIZE]);
        assert_eq!(queue.try_recv().is_ok(), !muted && !standby);
        assert_eq!(shared.reported_muted.load(Ordering::Relaxed), muted);
    }
}
