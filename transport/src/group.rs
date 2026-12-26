//! One runtime and one encoder per room. Each pair has a separate Noise
//! channel, ICE generations, path health, decoder and playback gain.
use super::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::atomic::AtomicU32,
    time::Instant,
};

const MAX_GUESTS: usize = 9;
#[derive(Clone)]
pub struct Participant {
    pub id: u32,
    pub owner: bool,
    pub name: String,
    pub muted: bool,
    pub volume: u32,
    pub bars: [f32; 5],
    pub state: Status,
}
#[derive(Default)]
pub(super) struct View {
    directory: Mutex<Vec<Peer>>,
    pub(super) leader: AtomicBool,
    coordinator: Mutex<Option<Peer>>,
    last_hint: Mutex<Option<Instant>>,
    peers: Mutex<Vec<Participant>>,
    gains: Mutex<BTreeMap<u32, u32>>,
    network: AtomicU32,
}
impl Internet {
    pub fn presence(&self) -> Option<Value> {
        self.saved_id
            .as_ref()
            .map(|id| json!({"id":id,"key":self.public_key}))
    }
    pub fn is_host(&self) -> bool {
        self.host || self.view.leader.load(Ordering::Acquire)
    }
    pub fn update_directory(&self, room: &account::SavedRoom) {
        if self.saved_id.as_ref() != Some(&room.id) {
            return;
        }
        let mut keys = vec![];
        for p in &room.members {
            if p.key.is_empty() {
                continue;
            }
            let Some(k) = B64.decode(&p.key).ok().and_then(|v| Peer::try_from(v).ok()) else {
                return;
            };
            if keys.contains(&k) || keys.len() >= 10 {
                return;
            }
            keys.push(k);
        }
        if keys.iter().any(|k| B64.encode(k) == self.public_key) {
            *self.view.directory.lock().unwrap() = keys;
        }
    }
    pub fn participants(&self) -> Vec<Participant> {
        let mut ps = self.view.peers.lock().unwrap().clone();
        let gains = self.view.gains.lock().unwrap();
        for p in &mut ps {
            if let Some(&v) = gains.get(&p.id) {
                p.volume = v;
            }
        }
        ps
    }
    pub fn set_volume(&self, id: u32, value: u32) {
        if let Some(g) = self.view.gains.lock().unwrap().get_mut(&id) {
            *g = value.min(150);
        }
    }
    pub fn network_changed(&self) {
        self.view.network.fetch_add(1, Ordering::Relaxed);
    }
    pub fn report(&self) -> String {
        let ps = self.participants();
        if ps.is_empty() {
            return self.status().report();
        }
        ps.iter()
            .map(|p| format!("Участник №{}\n{}", p.id, p.state.report()))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[derive(Default)]
struct Logs {
    share: bool,
    active: BTreeMap<u32, Journal>,
    past: VecDeque<(u32, Journal)>,
}
#[derive(Clone, Default)]
pub struct SessionJournal(Arc<Mutex<Logs>>);
impl SessionJournal {
    fn add(&self, id: u32, j: Journal) {
        let mut b = self.0.lock().unwrap();
        j.share(b.share);
        b.active.insert(id, j);
    }
    fn finish(&self, id: u32) {
        let mut b = self.0.lock().unwrap();
        if let Some(j) = b.active.remove(&id) {
            if b.past.len() >= 9 {
                b.past.pop_front();
            }
            b.past.push_back((id, j));
        }
    }
    pub fn share(&self, enable: bool) {
        let mut b = self.0.lock().unwrap();
        b.share = enable;
        for j in b.active.values() {
            j.share(enable);
        }
    }
    pub fn peer_count(&self) -> usize {
        self.0
            .lock()
            .unwrap()
            .active
            .values()
            .map(Journal::peer_count)
            .sum()
    }
    pub fn export(&self) -> String {
        let b = self.0.lock().unwrap();
        let logs: Vec<_> = b
            .past
            .iter()
            .cloned()
            .chain(b.active.iter().map(|(&id, j)| (id, j.clone())))
            .collect();
        let sharing = b.share;
        drop(b);
        let mut pairs = Vec::new();
        let mut rows = Vec::new();
        let (mut peer, mut local) = (0, 0);
        let mut origin = i64::MAX;
        for (id, j) in logs {
            let mut r: Value = serde_json::from_str(&j.export()).unwrap();
            let start = r["local_start_unix_ms"].as_i64().unwrap();
            origin = origin.min(start);
            peer += r["peer_events"].as_u64().unwrap();
            local += r["local_events"].as_u64().unwrap();
            for mut e in r["timeline"].as_array_mut().unwrap().drain(..) {
                e["pair"] = json!(id);
                e["t_ms"] = json!(start + e["t_ms"].as_i64().unwrap());
                rows.push(e);
            }
            r.as_object_mut().unwrap().remove("timeline");
            r["pair"] = json!(id);
            pairs.push(r);
        }
        for row in &mut rows {
            row["t_ms"] = json!(row["t_ms"].as_i64().unwrap() - origin);
        }
        rows.sort_by_key(|r| r["t_ms"].as_i64());
        json!({"schema":"zvonilka-mesh-1","sharing":sharing,"pairs":pairs,"peer_events":peer,"local_events":local,"timeline":rows}).to_string()
    }
}

type Roster = watch::Sender<(u64, Vec<Peer>)>;
#[derive(Clone)]
pub(super) struct Mesh {
    pub root: bool,
    pub pin: Option<Peer>,
    pub roster: Roster,
    pub view: Arc<View>,
    pub quic: quic::Hub,
    pub cache: Arc<Mutex<Option<(Instant, relay::Credentials)>>>,
}
impl Mesh {
    // Only the locally elected host can signal that an event was missed.
    // Unknown keys never grant access: authenticate the new roster via sync.
    pub fn hint(&self, from: Peer, keys: Vec<String>) {
        if keys.len() > MAX_GUESTS + 1 || *self.view.coordinator.lock().unwrap() != Some(from) {
            return;
        }
        let Some(peers) = keys
            .iter()
            .map(|k| B64.decode(k).ok()?.try_into().ok())
            .collect::<Option<Vec<Peer>>>()
        else {
            return;
        };
        if *self.view.directory.lock().unwrap() == peers {
            return;
        }
        let mut last = self.view.last_hint.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            *last = Some(Instant::now());
            events::invalidate();
        }
    }
    pub fn full(&self, p: Peer) -> bool {
        let r = self.roster.borrow();
        r.1.len() >= MAX_GUESTS && !r.1.contains(&p)
    }
    pub fn routes(&self, except: Peer) -> Vec<journal::Sample> {
        self.view
            .peers
            .lock()
            .unwrap()
            .iter()
            .filter_map(|p| {
                let s = &p.state;
                let peer = s.peer?;
                if peer == except {
                    return None;
                }
                Some(journal::sample(peer, s))
            })
            .collect()
    }
    pub fn network(&self) -> u32 {
        self.view.network.load(Ordering::Relaxed)
    }
    pub fn accept(&self, epoch: u64, keys: Vec<String>, local: &Endpoint) {
        if !self.root || local.host || keys.len() > MAX_GUESTS {
            return;
        }
        let Some(peers) = keys
            .iter()
            .map(|k| B64.decode(k).ok()?.try_into().ok())
            .collect::<Option<Vec<Peer>>>()
        else {
            return;
        };
        if !peers.contains(&local.key.public())
            || peers.contains(&local.owner)
            || !peers.windows(2).all(|p| p[0] < p[1])
        {
            return;
        }
        self.roster.send_if_modified(|r| {
            if epoch > r.0 {
                *r = (epoch, peers);
                true
            } else {
                false
            }
        });
    }
}
struct Leg {
    id: u32,
    state: watch::Receiver<Status>,
    input: mpsc::Sender<Arc<Vec<u8>>>,
    output: playout::Shared,
    stop: CancellationToken,
    bars: [f32; 5],
    log: SessionJournal,
}
impl Drop for Leg {
    fn drop(&mut self) {
        self.stop.cancel();
        self.log.finish(self.id);
    }
}
pub(super) struct Manager {
    pub permanent: bool,
    pub journal: SessionJournal,
    pub view: Arc<View>,
    pub local: Endpoint,
    pub status: watch::Sender<Status>,
    pub audio: Arc<Audio>,
    pub mic: mpsc::Receiver<Block>,
    pub out: std::sync::mpsc::SyncSender<Block>,
    pub stop: CancellationToken,
}
fn address() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect selects the OS route without transmitting any packets.
    s.connect("1.1.1.1:443").ok()?;
    Some(s.local_addr().ok()?.ip())
}
impl Manager {
    fn start(&self, id: u32, mesh: Mesh) -> Leg {
        let mut local = self.local.clone();
        if let Some(other) = mesh.pin {
            let me = local.key.public();
            let digest = Sha256::new()
                .chain_update(b"zvonilka/mesh/1")
                .chain_update(local.id)
                .chain_update(local.owner)
                .chain_update(me.min(other))
                .chain_update(me.max(other))
                .finalize();
            local.host = me < other;
            local.owner = me.min(other);
            local.id.copy_from_slice(&digest[..16]);
            local.room = format!("zv1-{}", B64.encode(digest));
        }
        let (status, state) = watch::channel(Status {
            mode: local.policy.mode,
            reason: "Подключение…",
            ..Default::default()
        });
        let (input, mic) = mpsc::channel(5);
        let output = playout::Shared::default();
        let journal = Journal::new(local.host);
        self.journal.add(id, journal.clone());
        let stop = self.stop.child_token();
        let mut c = Context {
            local,
            mesh,
            journal,
            mic,
            out: output.clone(),
            audio: self.audio.clone(),
            status,
            stop: stop.clone(),
        };
        tokio::spawn(async move {
            c.run().await;
        });
        Leg {
            id,
            state,
            input,
            output,
            stop,
            bars: [0.; 5],
            log: self.journal.clone(),
        }
    }
    pub async fn run(mut self) {
        let host = self.local.host;
        let owner = self.local.owner;
        let me = self.local.key.public();
        let (roster, _) = watch::channel((0, vec![]));
        let base = Mesh {
            root: true,
            pin: None,
            roster: roster.clone(),
            view: self.view.clone(),
            cache: Default::default(),
            quic: quic::Hub::new(self.local.policy, self.stop.clone()),
        };
        let mut id = 1;
        let mut legs = BTreeMap::<Peer, Leg>::new();
        let mut listener = if self.permanent {
            None
        } else {
            let first = self.start(id, base.clone());
            if host {
                Some(first)
            } else {
                legs.insert(owner, first);
                None
            }
        };
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let Ok(mut encoder) = Codec::new() else {
            return;
        };
        let mut ip = address();
        let mut check = Instant::now();
        let mut last_owner = None;
        let mut epoch = base.network();
        loop {
            tokio::select! {
                _=self.stop.cancelled()=>break,
                Some(frame)=self.mic.recv()=>{
                    if self.audio.muted.load(Ordering::Relaxed)||legs.is_empty(){continue}
                    let mut buf=[0;512];
                    if let Some(n)=encoder.encode(frame,&mut buf){
                        let packet=Arc::new(buf[..n].to_vec());
                        for leg in legs.values(){let _=leg.input.try_send(packet.clone());}
                    }
                    continue;
                }
                _=tick.tick()=>{}
            }
            if check.elapsed() >= Duration::from_secs(1) {
                check = Instant::now();
                let next = address();
                if next != ip {
                    ip = next;
                    self.view.network.fetch_add(1, Ordering::Relaxed);
                }
            }
            if epoch != base.network() {
                epoch = base.network();
                base.quic.changed();
            }
            let mut leader = owner;
            if self.permanent {
                // A directory refresh never restarts a working pair. Even when
                // discovery stops, media and host succession run locally.
                let peers = self.view.directory.lock().unwrap().clone();
                legs.retain(|p, l| peers.contains(p) || l.state.borrow().path.is_some());
                for &p in &peers {
                    if p != me && !legs.contains_key(&p) && legs.len() < MAX_GUESTS {
                        id += 1;
                        legs.insert(
                            p,
                            self.start(
                                id,
                                Mesh {
                                    root: false,
                                    pin: Some(p),
                                    ..base.clone()
                                },
                            ),
                        );
                    }
                }
                leader = peers
                    .iter()
                    .copied()
                    .find(|p| {
                        *p == me || legs.get(p).is_some_and(|l| l.state.borrow().path.is_some())
                    })
                    .unwrap_or(me);
                *self.view.coordinator.lock().unwrap() = Some(leader);
                self.view.leader.store(leader == me, Ordering::Release);
                if leader == me {
                    roster.send_if_modified(|r| {
                        if r.1 == peers {
                            return false;
                        }
                        r.0 += 1;
                        r.1 = peers;
                        true
                    });
                }
            } else if host {
                legs.retain(|_, l| !l.state.borrow().ended && l.state.has_changed().is_ok());
                let incoming = listener.as_ref().and_then(|l| l.state.borrow().peer);
                if let Some(p) = incoming {
                    let leg = listener.take().unwrap();
                    if p != me && (legs.len() < MAX_GUESTS || legs.contains_key(&p)) {
                        legs.insert(p, leg);
                    }
                }
                if listener
                    .as_ref()
                    .is_none_or(|l| l.state.has_changed().is_err())
                {
                    id += 1;
                    listener = Some(self.start(id, base.clone()));
                }
                roster.send_if_modified(|r| {
                    if r.1.iter().eq(legs.keys()) {
                        return false;
                    }
                    r.0 += 1;
                    r.1 = legs.keys().copied().collect();
                    true
                });
            } else {
                let s = legs[&owner].state.borrow().clone();
                if s.full {
                    self.status.send_replace(s);
                    break;
                }
                if s.path.is_some() {
                    last_owner = Some(Instant::now());
                }
                if s.ended
                    || legs[&owner].state.has_changed().is_err()
                    || last_owner.is_some_and(|t| t.elapsed() > Duration::from_secs(18))
                {
                    break;
                }
                let peers = roster.borrow().1.clone();
                legs.retain(|p, _| *p == owner || peers.contains(p));
                for p in peers {
                    if p == me || legs.contains_key(&p) {
                        continue;
                    }
                    id += 1;
                    legs.insert(
                        p,
                        self.start(
                            id,
                            Mesh {
                                root: false,
                                pin: Some(p),
                                ..base.clone()
                            },
                        ),
                    );
                }
            }
            let mut active = Vec::with_capacity(legs.len());
            let mut mix = [0i32; SAMPLES];
            let mut heard = false;
            let tick_at = Instant::now();
            let mut gains = self.view.gains.lock().unwrap();
            gains.retain(|id, _| legs.values().any(|l| l.id == *id));
            for (&p, l) in &mut legs {
                let state = l.state.borrow().clone();
                let volume = *gains.entry(l.id).or_insert(100);
                for bar in &mut l.bars {
                    *bar *= 0.82;
                }
                if let Some(frame) = l
                    .output
                    .lock()
                    .unwrap()
                    .as_mut()
                    .and_then(|b| b.render(tick_at))
                {
                    heard = true;
                    for (i, s) in frame.chunks_exact(2).enumerate() {
                        let x = i16::from_le_bytes([s[0], s[1]]) as i32;
                        let b = &mut l.bars[i * 5 / SAMPLES];
                        *b = b.max((x.abs() as f32 / 32768.).sqrt());
                        mix[i] += x * volume as i32 / 100;
                    }
                }
                if let Some((name, muted)) = state.remote.clone() {
                    active.push(Participant {
                        id: l.id,
                        owner: p == leader,
                        name,
                        muted,
                        volume,
                        bars: l.bars,
                        state,
                    });
                }
            }
            drop(gains);
            if heard {
                let _ = self.out.try_send(std::array::from_fn(|i| {
                    (mix[i / 2].clamp(-32768, 32767) as i16).to_le_bytes()[i % 2]
                }));
            }
            active.sort_by_key(|p| (!p.owner, p.id));
            let mut primary = active
                .iter()
                .find(|p| p.state.path.is_some())
                .or(active.first())
                .map(|p| p.state.clone())
                .or_else(|| {
                    legs.values()
                        .next()
                        .or(listener.as_ref())
                        .map(|l| l.state.borrow().clone())
                })
                .unwrap_or_default();
            if self.permanent {
                primary.ended = false;
                primary.mode = self.local.policy.mode;
                if legs.is_empty() {
                    primary.reason = "Ждём собеседника";
                }
            }
            *self.view.peers.lock().unwrap() = active;
            self.status.send_replace(primary);
        }
        self.stop.cancel();
        self.status.send_modify(|s| {
            s.path = None;
            s.ended = true;
            s.reason = if s.full {
                "Комната заполнена · максимум 10 человек"
            } else {
                "Комната закрыта или недоступна"
            };
        });
        tokio::time::sleep(Duration::from_millis(105)).await;
    }
}
