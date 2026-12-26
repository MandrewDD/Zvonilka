//! Local, per-account conversation cache. Only wire() is sent over HTTPS.
//! Noise K authenticates both device keys. The account service is trusted
//! to bind a key to an authenticated user. No shared cloud history.
use super::{B64, Engine, account::hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PROTOCOL: &str = "Noise_K_25519_ChaChaPoly_BLAKE2s";
const MAX_LINES: usize = 1500;
const DAY: u64 = 86400;

#[derive(Clone, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    pub peer: String,
    pub name: String,
    pub text: String,
    pub mine: bool,
    pub pending: bool,
    pub failed: bool,
    pub unread: bool,
    pub time: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Chat {
    pub me: String,
    private: Vec<u8>,
    public: String,
    pub lines: Vec<Line>,
    keys: BTreeMap<String, String>,
    acks: Vec<Value>,
    turn: usize,
}

fn valid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn content(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 2048
        && !text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

impl Chat {
    pub fn new(me: &str) -> Option<Self> {
        if !valid(me) {
            return None;
        }
        let pair = snow::Builder::new(PROTOCOL.parse().ok()?)
            .generate_keypair()
            .ok()?;
        Some(Self {
            me: me.into(),
            private: pair.private,
            public: B64.encode(pair.public),
            lines: vec![],
            keys: BTreeMap::new(),
            acks: vec![],
            turn: 0,
        })
    }
    fn append(&mut self, line: Line) -> bool {
        if self.lines.len() >= MAX_LINES {
            let Some(i) = self.lines.iter().position(|l| !l.pending) else {
                return false;
            };
            self.lines.remove(i);
        }
        self.lines.push(line);
        true
    }
    pub fn send(&mut self, peer: &str, name: &str, text: &str) -> bool {
        let text = text.trim();
        if !valid(peer)
            || self.me == peer
            || !content(text)
            || self.lines.iter().filter(|l| l.pending).count() >= 100
        {
            return false;
        }
        let mut bytes = [0; 16];
        if getrandom::fill(&mut bytes).is_err() {
            return false;
        }
        self.append(Line {
            id: hex(&bytes),
            peer: peer.into(),
            name: name.into(),
            text: text.into(),
            mine: true,
            pending: true,
            failed: false,
            unread: false,
            time: now(),
        })
    }
    pub fn read(&mut self, peer: &str) -> bool {
        let mut changed = false;
        for l in &mut self.lines {
            if l.peer == peer && l.unread {
                l.unread = false;
                changed = true;
            }
        }
        changed
    }
    fn crypt(
        &self,
        peer: &str,
        id: &str,
        key: &str,
        input: &[u8],
        sending: bool,
    ) -> Option<Vec<u8>> {
        let (from, to) = if sending {
            (&*self.me, peer)
        } else {
            (peer, &*self.me)
        };
        let context = format!("Zvonilka/chat/1/{from}/{to}/{id}");
        let remote = B64.decode(key).ok()?;
        if remote.len() != 32 || key == self.public {
            return None;
        }
        let builder = snow::Builder::new(PROTOCOL.parse().ok()?)
            .local_private_key(&self.private)
            .ok()?
            .remote_public_key(&remote)
            .ok()?
            .prologue(context.as_bytes())
            .ok()?;
        let mut buf = vec![0; 2600];
        let n = if sending {
            builder
                .build_initiator()
                .ok()?
                .write_message(input, &mut buf)
                .ok()?
        } else {
            builder
                .build_responder()
                .ok()?
                .read_message(input, &mut buf)
                .ok()?
        };
        buf.truncate(n);
        Some(buf)
    }
    pub fn wire(&self) -> Value {
        let mut out = json!({"key":self.public,"acks":self.acks});
        let mut peers = vec![];
        for l in self
            .lines
            .iter()
            .filter(|l| l.pending && now().saturating_sub(l.time) < DAY)
        {
            if !peers.contains(&&l.peer) {
                peers.push(&l.peer);
            }
        }
        if peers.is_empty() {
            return out;
        }
        let peer = peers[self.turn % peers.len()];
        let mut packets = vec![];
        let mut ids = vec![];
        for line in self
            .lines
            .iter()
            .filter(|l| l.pending && &l.peer == peer && now().saturating_sub(l.time) < DAY)
            .take(4)
        {
            ids.push(&line.id);
            if let Some(key) = self.keys.get(peer) {
                let mut payload = line.time.to_be_bytes().to_vec();
                payload.extend_from_slice(line.text.as_bytes());
                if let Some(body) = self.crypt(peer, &line.id, key, &payload, true) {
                    packets.push(json!({"id":line.id,"dest":key,"body":B64.encode(body)}));
                }
            }
        }
        out["to"] = json!(peer);
        out["ids"] = json!(ids);
        out["packets"] = json!(packets);
        out
    }
    pub fn merge(&mut self, x: &Value) -> bool {
        if !x["inbox"].is_array() {
            return false;
        }
        let mut dirty = false;
        self.acks.clear();
        let to = x["to"].as_str().unwrap_or_default();
        if valid(to) {
            let key = x["key"].as_str().unwrap_or_default();
            if key.len() == 43 {
                self.keys.insert(to.into(), key.into());
            } else {
                self.keys.remove(to);
            }
            self.turn = self.turn.wrapping_add(1);
        }
        for l in self.lines.iter_mut().filter(|l| l.pending) {
            let here = l.peer == to;
            let done = here
                && x["delivered"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == &l.id));
            if done || (here && x["denied"] == true) || now().saturating_sub(l.time) >= DAY {
                l.pending = false;
                l.failed = !done;
                dirty = true;
            }
        }
        self.keys
            .retain(|p, _| self.lines.iter().any(|l| l.pending && &l.peer == p));
        for p in x["inbox"].as_array().unwrap().iter().take(12) {
            let (Some(from), Some(id), Some(key), Some(body), Some(name)) = (
                p["from"].as_str(),
                p["id"].as_str(),
                p["key"].as_str(),
                p["body"].as_str(),
                p["name"].as_str(),
            ) else {
                continue;
            };
            if !valid(from) || !valid(id) || from == self.me || body.len() > 3400 {
                continue;
            }
            let Ok(bytes) = B64.decode(body) else {
                continue;
            };
            let Some(plain) = self.crypt(from, id, key, &bytes, false) else {
                continue;
            };
            if plain.len() < 9 {
                continue;
            }
            let time = u64::from_be_bytes(plain[..8].try_into().unwrap());
            let Ok(text) = std::str::from_utf8(&plain[8..]) else {
                continue;
            };
            if !content(text) {
                continue;
            }
            if !self
                .lines
                .iter()
                .any(|l| !l.mine && l.peer == from && l.id == id)
            {
                if !self.append(Line {
                    id: id.into(),
                    peer: from.into(),
                    name: name.into(),
                    text: text.into(),
                    time,
                    mine: false,
                    pending: false,
                    failed: false,
                    unread: true,
                }) {
                    continue;
                }
                dirty = true;
            }
            self.acks.push(json!({"from":from,"id":id}));
        }
        dirty
    }
    pub fn recent(&self) -> bool {
        !self.acks.is_empty()
            || self
                .lines
                .iter()
                .any(|l| l.pending && now().saturating_sub(l.time) < 60)
    }
    pub fn pending(&self) -> bool {
        !self.acks.is_empty() || self.lines.iter().any(|l| l.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_message_retries_do_not_duplicate_history() {
        let mut a = Chat::new(&"a".repeat(32)).unwrap();
        let mut b = Chat::new(&"b".repeat(32)).unwrap();
        assert!(!a.send(&b.me, "B", " "));
        assert!(!a.send(&b.me, "B", &"a".repeat(2049)));
        assert!(a.send(&b.me, "B", "Привет!"));
        a.merge(&json!({"inbox":[],"key":b.public,"to":b.me}));
        let out = a.wire();
        let mut p = out["packets"][0].clone();
        p["from"] = json!(a.me);
        p["key"] = json!(a.public);
        p["name"] = json!("A");
        let mut wrong = p.clone();
        wrong["id"] = json!("f".repeat(32));
        assert!(!b.merge(&json!({"inbox":[wrong]})));
        assert!(b.merge(&json!({"inbox":[p]})));
        b = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        assert!(!b.merge(&json!({"inbox":[p]})));
        assert_eq!(b.lines.len(), 1);
        assert_eq!(b.wire()["acks"][0]["id"], p["id"]);
        assert!(b.read(&a.me));
        assert!(!b.lines[0].unread);
    }
}
