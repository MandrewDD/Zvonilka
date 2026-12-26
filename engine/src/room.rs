use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// A public Noise key from the authenticated roster, never a display name or IP.
pub type Peer = [u8; 32];
/// Fresh for each call, even when the room URL is permanent.
pub type SessionId = [u8; 16];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Path {
    Direct,
    Iroh,
    PeerRelay(Peer),
    Turn,
    WebSocket,
}

type Pair = (Peer, Peer);

fn pair(a: Peer, b: Peer) -> Pair {
    (a.min(b), a.max(b))
}

/// Control-plane state. Only the creator admits peers. The adapter must
/// authenticate roster updates and bidirectional path confirmations first.
pub struct Call {
    id: SessionId,
    owner: Peer,
    members: BTreeSet<Peer>,
    paths: BTreeMap<Pair, BTreeMap<Path, Instant>>,
}

impl Call {
    pub fn start(owner: Peer) -> Result<Self, getrandom::Error> {
        let mut id = [0; 16];
        getrandom::fill(&mut id)?;
        Ok(Self::from_owner(owner, id))
    }

    /// Mirror an existing session after authenticating the creator.
    pub fn from_owner(owner: Peer, id: SessionId) -> Self {
        Self {
            id,
            owner,
            members: BTreeSet::from([owner]),
            paths: BTreeMap::new(),
        }
    }

    pub fn id(&self) -> SessionId {
        self.id
    }
    pub fn is_open(&self) -> bool {
        self.members.contains(&self.owner)
    }

    pub fn admit(&mut self, peer: Peer) -> bool {
        self.is_open() && self.members.insert(peer)
    }

    /// Explicit leave or a confirmed failure of the owner ends this session.
    pub fn leave(&mut self, peer: Peer) {
        if peer == self.owner {
            self.members.clear();
            self.paths.clear();
        } else {
            self.members.remove(&peer);
            self.paths.retain(|&(a, b), paths| {
                paths.remove(&Path::PeerRelay(peer));
                a != peer && b != peer && !paths.is_empty()
            });
        }
    }

    fn valid_pair(&self, a: Peer, b: Peer) -> bool {
        a != b && self.members.contains(&a) && self.members.contains(&b)
    }

    fn fresh(&self, a: Peer, b: Peer, path: Path, now: Instant) -> bool {
        self.paths
            .get(&pair(a, b))
            .and_then(|p| p.get(&path))
            .is_some_and(|end| *end > now)
    }

    /// A helper must be in this call and have two live direct links.
    /// No arbitrary endpoint forwarding and no nested relays.
    pub fn helpers(&self, a: Peer, b: Peer, now: Instant) -> impl Iterator<Item = Peer> + '_ {
        self.members.iter().copied().filter(move |&via| {
            self.valid_pair(a, b)
                && via != a
                && via != b
                && self.fresh(a, via, Path::Direct, now)
                && self.fresh(b, via, Path::Direct, now)
        })
    }

    /// Renew from a recent authenticated round trip, including during silence.
    /// A successful rendezvous or a one-way packet alone is insufficient.
    pub fn confirm(
        &mut self,
        session: SessionId,
        a: Peer,
        b: Peer,
        path: Path,
        now: Instant,
        lifetime: Duration,
    ) -> bool {
        if self.id != session || !self.valid_pair(a, b) || lifetime.is_zero() {
            return false;
        }
        let Some(mut end) = now.checked_add(lifetime) else {
            return false;
        };
        if let Path::PeerRelay(via) = path {
            if !self.helpers(a, b, now).any(|helper| helper == via) {
                return false;
            }
            for peer in [a, b] {
                end = end.min(self.paths[&pair(peer, via)][&Path::Direct]);
            }
        }
        self.paths.entry(pair(a, b)).or_default().insert(path, end);
        true
    }

    pub fn lost(&mut self, a: Peer, b: Peer, path: Path) {
        if let Some(paths) = self.paths.get_mut(&pair(a, b)) {
            paths.remove(&path);
        }
        if path == Path::Direct {
            // A recovered leg must not resurrect a stale forwarding path.
            for (&(left, right), paths) in &mut self.paths {
                if left == a || right == a {
                    paths.remove(&Path::PeerRelay(b));
                }
                if left == b || right == b {
                    paths.remove(&Path::PeerRelay(a));
                }
            }
        }
    }

    /// Choose one confirmed media path without waiting for pending probes.
    pub fn route(&self, a: Peer, b: Peer, now: Instant) -> Option<Path> {
        if self.fresh(a, b, Path::Direct, now) {
            return Some(Path::Direct);
        }
        if let Some(via) = self
            .helpers(a, b, now)
            .find(|via| self.fresh(a, b, Path::PeerRelay(*via), now))
        {
            return Some(Path::PeerRelay(via));
        }
        [Path::Iroh, Path::Turn, Path::WebSocket]
            .into_iter()
            .find(|&p| self.fresh(a, b, p, now))
    }
}
