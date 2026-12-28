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

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub id: String,
    pub peer: String,
    pub name: String,
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub photo: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    literal_caption: bool,
    pub mine: bool,
    pub pending: bool,
    pub failed: bool,
    pub unread: bool,
    pub time: u64,
    pub deleted: bool,
    pub revision: u32,
    pub reply: String,
    packet: String,
    previous: String,
    queued: u64,
    // A relay can drop the volatile packet on hibernation. Ask for its
    // status before re-uploading a large original. This is not an ACK.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    held: bool,
    destination: String,
}
impl Line {
    fn packet_id(&self) -> &str {
        if self.packet.is_empty() {
            &self.id
        } else {
            &self.packet
        }
    }
    fn queued_at(&self) -> u64 {
        self.queued.max(self.time)
    }
    // 0.9.6 stored a default label as the first caption. Hide it in the UI
    // only, without rewriting existing history or later edits.
    pub fn caption(&self) -> &str {
        if !self.literal_caption
            && !self.photo.is_empty()
            && self.revision == 0
            && self.text == "Изображение"
        {
            ""
        } else {
            &self.text
        }
    }
    pub fn reference(&self) -> String {
        format!("{}{}", if self.mine { "+" } else { "-" }, self.id)
    }
    fn payload(&self) -> Vec<u8> {
        let mut b = self.time.to_be_bytes().to_vec();
        if !self.photo.is_empty() {
            b.extend_from_slice(&[0, 3]);
            b.extend_from_slice(self.photo.as_bytes());
        }
        // Prefix 0 cannot occur in v1 text. Bind the revision, stable ID and
        // reply reference inside Noise. Never duplicate quoted text.
        if self.revision > 0 || !self.reply.is_empty() {
            b.extend_from_slice(&[0, 2, self.deleted as u8]);
            b.extend_from_slice(&self.revision.to_be_bytes());
            b.extend_from_slice(self.id.as_bytes());
            b.push(self.reply.len() as u8);
            b.extend_from_slice(self.reply.as_bytes());
        }
        b.extend_from_slice(self.text.as_bytes());
        b
    }
    fn incoming(plain: &[u8], packet: &str, from: &str, name: &str) -> Option<Self> {
        let time = u64::from_be_bytes(plain.get(..8)?.try_into().ok()?);
        let mut l = Self {
            time,
            id: packet.into(),
            peer: from.into(),
            name: name.into(),
            unread: true,
            ..Default::default()
        };
        let mut body = plain.get(8..)?;
        if body.starts_with(&[0, 3]) {
            l.photo = std::str::from_utf8(body.get(2..88)?).ok()?.into();
            if !crate::photo::valid(&l.photo) {
                return None;
            }
            body = body.get(88..)?;
        }
        if body.first() == Some(&0) {
            if body.get(1) != Some(&2) {
                return None;
            }
            l.deleted = *body.get(2)? == 1;
            l.revision = u32::from_be_bytes(body.get(3..7)?.try_into().ok()?);
            l.id = std::str::from_utf8(body.get(7..39)?).ok()?.into();
            if !valid(&l.id) || l.revision == 0 && (l.id != packet || l.deleted) {
                return None;
            }
            let size = *body.get(39)? as usize;
            if size != 0 {
                if size != 33 {
                    return None;
                }
                let flag = match body.get(40)? {
                    b'+' => "-",
                    b'-' => "+",
                    _ => return None,
                };
                let id = std::str::from_utf8(body.get(41..73)?).ok()?;
                if !valid(id) {
                    return None;
                }
                l.reply = format!("{flag}{id}");
            }
            body = body.get(40 + size..)?;
        }
        l.text = std::str::from_utf8(body).ok()?.into();
        l.literal_caption = !l.photo.is_empty() && l.text == "Изображение";
        if l.deleted {
            l.photo.clear();
            l.text.clear();
            l.unread = false
        } else if !content(&l.text) && (l.photo.is_empty() || !l.text.is_empty()) {
            return None;
        }
        Some(l)
    }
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
        self.attach(peer, name, text, "", "")
    }
    pub fn respond(&mut self, peer: &str, name: &str, text: &str, reply: &str) -> bool {
        self.attach(peer, name, text, reply, "")
    }
    pub fn attach(&mut self, peer: &str, name: &str, text: &str, reply: &str, photo: &str) -> bool {
        if !photo.is_empty() && !crate::photo::valid(photo) {
            return false;
        }
        if !reply.is_empty()
            && !self
                .lines
                .iter()
                .any(|l| l.peer == peer && !l.deleted && l.reference() == reply)
        {
            return false;
        }
        let text = text.trim();
        if !valid(peer)
            || self.me == peer
            || !(content(text) || text.is_empty() && !photo.is_empty())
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
            photo: photo.into(),
            literal_caption: !photo.is_empty() && text == "Изображение",
            reply: reply.into(),
            mine: true,
            pending: true,
            failed: false,
            unread: false,
            time: now(),
            ..Default::default()
        })
    }
    pub fn act(&mut self, peer: &str, id: &str, mine: bool, op: &str, text: &str) -> bool {
        let Some(i) = self
            .lines
            .iter()
            .position(|l| l.peer == peer && l.mine == mine && l.id == id)
        else {
            return false;
        };
        let original = &self.lines[i];
        if op == "local" && !original.pending {
            if mine {
                self.lines.remove(i);
            } else {
                let l = &mut self.lines[i];
                l.text.clear();
                l.photo.clear();
                l.reply.clear();
                l.unread = false;
                l.deleted = true;
            }
            return true;
        }
        if !mine || original.deleted && op != "retry" {
            return false;
        }
        if !original.pending && self.lines.iter().filter(|l| l.pending).count() >= 100 {
            return false;
        }
        let text = text.trim();
        match op {
            "retry" if original.failed => {}
            "edit" if content(text) || text.is_empty() && !original.photo.is_empty() => {}
            "cancel" if original.pending => {}
            "delete" if !original.pending => {}
            _ => return false,
        }
        let mut nonce = [0u8; 16];
        if op != "retry" && getrandom::fill(&mut nonce).is_err() {
            return false;
        }
        let l = &mut self.lines[i];
        if op != "retry" {
            l.previous = l.packet_id().to_owned();
            l.packet = hex(&nonce);
            l.held = false;
            l.revision = l.revision.saturating_add(1);
            if op == "edit" {
                l.text = text.to_owned()
            } else {
                l.deleted = true;
                l.text.clear();
                l.photo.clear();
                l.reply.clear();
            }
        }
        l.pending = true;
        l.failed = false;
        l.queued = now();
        true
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
        let mut out = json!({"key":self.public,"acks":self.acks,"images":true});
        let mut peers = vec![];
        for l in self
            .lines
            .iter()
            .filter(|l| l.pending && now().saturating_sub(l.queued_at()) < DAY)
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
            .filter(|l| l.pending && &l.peer == peer && now().saturating_sub(l.queued_at()) < DAY)
            .take(4)
        {
            ids.push(line.packet_id());
            if line.held {
                continue;
            }
            // Send later mutations to the copy that acknowledged the original.
            if let Some(key) = if line.destination.is_empty() {
                self.keys.get(peer)
            } else {
                Some(&line.destination)
            } {
                let payload = line.payload();
                if let Some(body) = self.crypt(peer, line.packet_id(), key, &payload, true) {
                    packets.push(json!({"id":line.packet_id(),"replaces":line.previous,"dest":key,"body":B64.encode(body)}));
                    if !line.photo.is_empty() && crate::photo::valid(&line.photo) {
                        packets.last_mut().unwrap()["photo"] = json!(&line.photo[..43]);
                        break;
                    }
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
            if here && !l.photo.is_empty() {
                l.held = x["held"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == l.packet_id()));
            }
            let done = here
                && x["delivered"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == l.packet_id()));
            if done || (here && x["denied"] == true) || now().saturating_sub(l.queued_at()) >= DAY {
                l.pending = false;
                l.failed = !done;
                if done
                    && let Some(key) = x["devices"][l.packet_id()]
                        .as_str()
                        .filter(|s| s.len() == 43)
                {
                    l.destination = key.into();
                }
                dirty = true;
            }
        }
        self.lines
            .retain(|l| !(l.mine && l.deleted && !l.pending && !l.failed));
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
            let Some(mut line) = Line::incoming(&plain, id, from, name) else {
                continue;
            };
            if let Some(old) = self
                .lines
                .iter_mut()
                .find(|l| !l.mine && l.peer == from && l.id == line.id)
            {
                if !old.deleted && line.revision > old.revision {
                    if !line.photo.is_empty() && !crate::photo::accept(&line.photo) {
                        continue;
                    }
                    line.unread = old.unread && !line.deleted;
                    *old = line;
                    dirty = true;
                }
            } else {
                if !line.photo.is_empty() && !crate::photo::accept(&line.photo) {
                    continue;
                }
                if !self.append(line) {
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
                .any(|l| l.pending && now().saturating_sub(l.queued_at()) < 60)
    }
    pub fn pending(&self) -> bool {
        !self.acks.is_empty() || self.lines.iter().any(|l| l.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn photo_without_caption_roundtrips_and_plain_empty_text_is_rejected() {
        let mut a = Chat::new(&"a".repeat(32)).unwrap();
        let peer = "b".repeat(32);
        let handle = "A".repeat(86);
        assert!(!a.send(&peer, "B", "  "));
        assert!(!a.attach(&peer, "B", "", "", "bad"));
        assert!(a.attach(&peer, "B", "  ", "", &handle));
        let id = a.lines[0].id.clone();
        let decode = |l: &Line| Line::incoming(&l.payload(), l.packet_id(), &peer, "B").unwrap();
        assert_eq!(decode(&a.lines[0]).text, "");
        assert_eq!(decode(&a.lines[0]).photo, handle);
        assert!(a.act(&peer, &id, true, "edit", "Подпись"));
        assert_eq!(decode(&a.lines[0]).caption(), "Подпись");
        assert!(a.act(&peer, &id, true, "edit", ""));
        assert_eq!(decode(&a.lines[0]).caption(), "");
        let mut old = a.lines[0].clone();
        old.revision = 0;
        old.text = "Изображение".into();
        assert!(old.caption().is_empty());
        old.photo.clear();
        assert_eq!(old.caption(), "Изображение");
        assert!(a.attach(&peer, "B", "Изображение", "", &handle));
        assert_eq!(a.lines[1].caption(), "Изображение");
        assert_eq!(decode(&a.lines[1]).caption(), "Изображение");
    }
    fn outgoing(a: &mut Chat, b: &Chat) -> Value {
        a.merge(&json!({"inbox":[],"key":b.public,"to":b.me}));
        let mut p = a.wire()["packets"][0].clone();
        p["from"] = json!(a.me);
        p["key"] = json!(a.public);
        p["name"] = json!("peer");
        p
    }
    #[test]
    fn cancel_edit_replay_and_reply() {
        let mut a = Chat::new(&"a".repeat(32)).unwrap();
        let mut b = Chat::new(&"b".repeat(32)).unwrap();
        assert!(a.send(&b.me, "B", "original"));
        let id = a.lines[0].id.clone();
        let original = outgoing(&mut a, &b);
        assert!(b.merge(&json!({"inbox":[original]})));
        assert!(b.respond(&a.me, "A", "reply", &format!("-{id}")));
        let response = outgoing(&mut b, &a);
        assert!(a.merge(&json!({"inbox":[response]})));
        assert_eq!(a.lines[1].reply, format!("+{id}"));
        assert!(!b.act(&a.me, &id, false, "edit", "fake"));
        assert!(a.act(&b.me, &id, true, "edit", "updated"));
        let edit = outgoing(&mut a, &b);
        assert_eq!(edit["replaces"], id);
        assert!(b.merge(&json!({"inbox":[edit,original]})));
        assert_eq!(b.lines[0].text, "updated");
        assert!(a.act(&b.me, &id, true, "cancel", ""));
        let cancel = outgoing(&mut a, &b);
        assert!(b.merge(&json!({"inbox":[cancel,original,edit]})));
        assert!(b.lines[0].text.is_empty() && b.lines[0].deleted && !b.lines[0].unread);
        a.merge(&json!({"inbox":[],"to":b.me,"delivered":[id]}));
        assert!(a.lines[0].pending);
        a.merge(&json!({"inbox":[],"to":b.me,"delivered":[cancel["id"]]}));
        assert_eq!(a.lines.len(), 1);
    }
    #[test]
    fn local_delete_prevents_redelivery_and_handles_failed_retry() {
        let mut a = Chat::new(&"a".repeat(32)).unwrap();
        let mut b = Chat::new(&"b".repeat(32)).unwrap();
        a.send(&b.me, "B", "hello");
        let id = a.lines[0].id.clone();
        a.merge(&json!({"inbox":[],"to":b.me,"denied":true}));
        assert!(a.act(&b.me, &id, true, "retry", ""));
        let p = outgoing(&mut a, &b);
        b.merge(&json!({"inbox":[p]}));
        assert!(b.act(&a.me, &id, false, "local", ""));
        b.merge(&json!({"inbox":[p]}));
        assert!(b.lines[0].deleted && b.lines[0].text.is_empty());
        a.merge(&json!({"inbox":[],"to":b.me,"delivered":[id]}));
        assert!(a.act(&b.me, &id, true, "delete", ""));
        let tomb = outgoing(&mut a, &b);
        assert!(!tomb.to_string().contains("hello"));
        assert_eq!(tomb["replaces"], id);
    }
    #[test]
    fn edit_follows_acknowledging_device() {
        let mut a = Chat::new(&"a".repeat(32)).unwrap();
        let b = Chat::new(&"b".repeat(32)).unwrap();
        let other = Chat::new(&b.me).unwrap();
        a.send(&b.me, "B", "hello");
        let id = a.lines[0].id.clone();
        a.merge(&json!({"inbox":[],"to":b.me,"key":other.public,"delivered":[id],"devices":{(id.clone()):b.public}}));
        assert!(a.act(&b.me, &id, true, "edit", "hello again"));
        assert_eq!(a.wire()["packets"][0]["dest"], b.public);
    }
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
