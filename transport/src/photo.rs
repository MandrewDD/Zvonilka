//! Original photos live outside the chat JSON. Only the encrypted chat holds
//! the decryption key. The relay sees the ciphertext, never the local handle.
use crate::{B64, Digest, Engine, Sha256};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

pub const MAX: usize = 4 * 1024 * 1024;
static ROOT: OnceLock<PathBuf> = OnceLock::new();
static INCOMING: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());
pub fn init(dir: PathBuf) {
    let _ = ROOT.set(dir.join("photos"));
}
fn location(hash: &str) -> Option<PathBuf> {
    if hash.len() != 43 || B64.decode(hash).ok()?.len() != 32 {
        return None;
    }
    let root = ROOT.get()?;
    fs::create_dir_all(root).ok()?;
    Some(root.join(format!("{hash}.bin")))
}
pub fn valid(handle: &str) -> bool {
    handle.len() == 86
        && handle.is_ascii()
        && handle
            .as_bytes()
            .chunks(43)
            .all(|part| B64.decode(part).is_ok_and(|k| k.len() == 32))
}
fn cipher(key: &[u8]) -> Option<LessSafeKey> {
    Some(LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, key).ok()?,
    ))
}
fn aad() -> Aad<&'static [u8]> {
    Aad::from(b"Zvonilka/photo/1".as_slice())
}
pub fn format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[255, 216, 255]) {
        Some("jpg")
    } else {
        None
    }
}
pub fn prepare(bytes: &[u8]) -> Option<String> {
    format(bytes)?;
    if bytes.len() > MAX {
        return None;
    }
    let mut key = [0; 32];
    let mut nonce = [0; 12];
    getrandom::fill(&mut key).ok()?;
    getrandom::fill(&mut nonce).ok()?;
    let mut data = bytes.to_vec();
    cipher(&key)?
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad(), &mut data)
        .ok()?;
    data.extend_from_slice(&nonce);
    let hash = B64.encode(Sha256::digest(&data));
    fs::write(location(&hash)?, data).ok()?;
    Some(hash + &B64.encode(key))
}
fn open(handle: &str, mut data: Vec<u8>) -> Option<Vec<u8>> {
    if !valid(handle)
        || !(31..=MAX + 28).contains(&data.len())
        || B64.encode(Sha256::digest(&data)) != handle[..43]
    {
        return None;
    }
    let key = B64.decode(&handle[43..]).ok()?;
    let n = data.len() - 12;
    let nonce = Nonce::try_assume_unique_for_key(&data[n..]).ok()?;
    let len = cipher(&key)?
        .open_in_place(nonce, aad(), &mut data[..n])
        .ok()?
        .len();
    data.truncate(len);
    format(&data)?;
    Some(data)
}
pub fn read(handle: &str) -> Option<Vec<u8>> {
    if !valid(handle) {
        return None;
    }
    open(handle, fs::read(location(&handle[..43])?).ok()?)
}
pub fn remove(handle: &str) {
    if valid(handle)
        && let Some(p) = location(&handle[..43])
    {
        let _ = fs::remove_file(p);
    }
}
// Keep large payloads out of the JNI bridge and off the desktop UI thread.
pub(super) fn upload(x: &mut Value) -> Option<Vec<u8>> {
    let packets = x.get_mut("chat")?.get_mut("packets")?.as_array_mut()?;
    let mut blob = None;
    packets.retain_mut(|p| {
        let Some(hash) = p.get("photo").and_then(Value::as_str) else {
            return true;
        };
        let Some(data) = location(hash).and_then(|path| fs::read(path).ok()) else {
            return false;
        };
        if data.len() > MAX + 28 || blob.is_some() {
            return false;
        }
        p["photo"] = Value::Bool(true);
        blob = Some(data);
        true
    });
    blob
}
pub(super) fn stage(bytes: &[u8]) {
    if bytes.len() <= MAX + 28
        && let Ok(mut pending) = INCOMING.lock()
    {
        let hash = B64.encode(Sha256::digest(bytes));
        pending.retain(|(h, _)| *h != hash);
        if pending.len() >= 2 {
            pending.remove(0);
        }
        pending.push((hash, bytes.to_vec()));
    }
}
pub(super) fn accept(handle: &str) -> bool {
    if !valid(handle) {
        return false;
    }
    let Some(file) = location(&handle[..43]) else {
        return false;
    };
    let data = INCOMING.lock().ok().and_then(|mut q| {
        q.iter()
            .position(|(h, _)| *h == handle[..43])
            .map(|i| q.remove(i).1)
    });
    if let Some(data) = data {
        open(handle, data.clone()).is_some() && fs::write(file, data).is_ok()
    } else {
        read(handle).is_some()
    }
}
