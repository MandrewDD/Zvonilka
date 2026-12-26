//! Development transport for exactly two windows on this computer.
//! A preview link never points at a public or LAN address.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};
use zvonilka_core::{Call, Channel, DeviceKey, Handshake, MAX_PACKET, Path, Peer, SessionId};

const PREFIX: &str = "zvonilka-preview://local/";
const TTL: Duration = Duration::from_secs(4);
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Нужна локальная ссылка из Rust-версии";
const ERR: &str = "Локальное подключение недоступно";

pub struct Local {
    codec: zvonilka_net::Codec,
    socket: UdpSocket,
    pub link: String,
    key: DeviceKey,
    owner: Peer,
    id: SessionId,
    pub host: bool,
    first: Vec<u8>,
    pending: Option<Handshake>,
    peer: Option<(SocketAddr, Peer)>,
    channel: Option<Channel>,
    call: Option<Call>,
    pub remote: Option<(String, bool)>,
    last_rx: Instant,
    last_tx: Option<Instant>,
    pub closed: bool,
}
fn bind() -> io::Result<UdpSocket> {
    let s = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    s.set_nonblocking(true)?;
    Ok(s)
}
impl Local {
    pub fn new(invite: Option<&str>) -> Result<Self> {
        let key = DeviceKey::generate().map_err(|_| ERR)?;
        let socket = bind().map_err(|_| ERR)?;
        let (owner, id, link, peer, pending, first, call) = if let Some(invite) = invite {
            let raw = invite
                .trim()
                .strip_prefix(PREFIX)
                .filter(|v| v.len() == 67)
                .ok_or(INVALID)?;
            let data: [u8; 50] = BASE
                .decode(raw)
                .map_err(|_| INVALID)?
                .try_into()
                .map_err(|_| INVALID)?;
            let port = u16::from_be_bytes([data[0], data[1]]);
            if port < 1024 {
                return Err(INVALID);
            }
            let id = data[2..18].try_into().unwrap();
            let owner = data[18..].try_into().unwrap();
            let (hs, hello) = key.initiate(id, owner).map_err(|_| INVALID)?;
            let mut first = vec![1];
            first.extend(key.public());
            first.extend(hello);
            (
                owner,
                id,
                invite.trim().to_owned(),
                Some((SocketAddr::from((Ipv4Addr::LOCALHOST, port)), owner)),
                Some(hs),
                first,
                None,
            )
        } else {
            let owner = key.public();
            let call = Call::start(owner).map_err(|_| ERR)?;
            let mut data = socket
                .local_addr()
                .map_err(|_| ERR)?
                .port()
                .to_be_bytes()
                .to_vec();
            data.extend(call.id());
            data.extend(owner);
            (
                owner,
                call.id(),
                format!("{PREFIX}{}", BASE.encode(data)),
                None,
                None,
                Vec::new(),
                Some(call),
            )
        };
        Ok(Self {
            codec: zvonilka_net::Codec::new().map_err(|_| ERR)?,
            socket,
            owner,
            key,
            id,
            host: invite.is_none(),
            link,
            peer,
            pending,
            first,
            call,
            channel: None,
            remote: None,
            last_rx: Instant::now(),
            last_tx: None,
            closed: false,
        })
    }
    fn receive(&mut self, addr: SocketAddr, buf: &[u8], pcm: &mut impl FnMut(&[u8])) {
        if !addr.ip().is_loopback() || buf.is_empty() || self.peer.is_some_and(|p| p.0 != addr) {
            return;
        }
        match buf[0] {
            1 if self.host && buf.len() == 81 => {
                if self.peer.is_none() {
                    let guest = buf[1..33].try_into().unwrap();
                    let Ok((ch, reply)) = self.key.accept(self.id, guest, &buf[33..]) else {
                        return;
                    };
                    self.peer = Some((addr, guest));
                    self.channel = Some(ch);
                    self.first = vec![2];
                    self.first.extend(reply);
                    self.call.as_mut().unwrap().admit(guest);
                    self.last_rx = Instant::now();
                }
                let _ = self.socket.send_to(&self.first, addr);
            }
            2 if !self.host && self.pending.is_some() && buf.len() == 49 => {
                let Some(ch) = self.pending.take().and_then(|hs| hs.finish(&buf[1..]).ok()) else {
                    self.closed = true;
                    return;
                };
                self.channel = Some(ch);
                let mut call = Call::from_owner(self.owner, self.id);
                call.admit(self.key.public());
                self.call = Some(call);
                self.last_tx = None;
            }
            3 => {
                let Some(ch) = self.channel.as_mut() else {
                    return;
                };
                let Ok(frame) = ch.open_probe(&buf[1..]) else {
                    return;
                };
                match frame.first() {
                    Some(0) => {
                        self.closed = true;
                    }
                    Some(1) if frame.len() >= 2 && frame.len() <= 100 => {
                        let Ok(name) = std::str::from_utf8(&frame[2..]) else {
                            return;
                        };
                        self.remote = Some((display_name(name), frame[1] != 0));
                        self.last_rx = Instant::now();
                        self.call.as_mut().unwrap().confirm(
                            self.id,
                            self.key.public(),
                            self.peer.unwrap().1,
                            Path::Direct,
                            self.last_rx,
                            TTL,
                        );
                    }
                    _ => {}
                }
            }
            4 if self.remote.is_some() => {
                if let (Some(ch), Some(call)) = (&mut self.channel, &self.call) {
                    let mut out = [0; MAX_PACKET];
                    if let Ok(clear) = ch.receive(call, Instant::now(), &buf[1..], &mut out) {
                        if let Some(frame) = self.codec.decode(clear) {
                            pcm(&frame);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn control(&mut self, payload: &[u8]) {
        if let (Some(ch), Some((to, _))) = (&mut self.channel, self.peer)
            && let Ok(bytes) = ch.seal_probe(payload)
        {
            let mut msg = vec![3];
            msg.extend(bytes);
            let _ = self.socket.send_to(&msg, to);
        }
    }
    pub fn send(&mut self, pcm: &zvonilka_net::Block) {
        let mut payload = [0; 512];
        let Some(n) = self.codec.encode(*pcm, &mut payload) else {
            return;
        };
        if let (Some(ch), Some(call), Some((to, _))) = (&mut self.channel, &self.call, self.peer) {
            let mut buf = [0; MAX_PACKET];
            if let Ok((Path::Direct, bytes)) =
                ch.send(call, Instant::now(), &payload[..n], &mut buf)
            {
                let mut out = [0; MAX_PACKET + 1];
                out[0] = 4;
                out[1..=bytes.len()].copy_from_slice(bytes);
                let _ = self.socket.send_to(&out[..=bytes.len()], to);
            }
        }
    }
    pub fn update(&mut self, name: &str, muted: bool, mut pcm: impl FnMut(&[u8])) {
        let mut buf = [0; 1200];
        for _ in 0..32 {
            let Ok((n, addr)) = self.socket.recv_from(&mut buf) else {
                break;
            };
            self.receive(addr, &buf[..n], &mut pcm);
            if self.closed {
                break;
            }
        }
        if self.peer.is_some() && self.last_rx.elapsed() > TTL {
            self.closed = true;
        }
        if self.closed && self.host {
            if let Some((_, peer)) = self.peer.take() {
                self.call.as_mut().unwrap().leave(peer);
            }
            self.remote = None;
            self.channel = None;
            self.last_tx = None;
            self.closed = false;
        }
        if self
            .last_tx
            .is_none_or(|t| t.elapsed() > Duration::from_millis(260))
        {
            if self.channel.is_some() {
                let mut status = vec![1, muted as u8];
                status.extend(name.as_bytes());
                self.control(&status);
            } else if let Some((addr, _)) = self.peer {
                let _ = self.socket.send_to(&self.first, addr);
            }
            self.last_tx = Some(Instant::now());
        }
    }
}
impl Drop for Local {
    fn drop(&mut self) {
        self.control(&[0]);
    }
}
pub fn display_name(name: &str) -> String {
    let n: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect();
    if n.is_empty() {
        "Ноу нейм".into()
    } else {
        n
    }
}
#[test]
fn two_windows() {
    let mut host = Local::new(None).unwrap();
    let mut guest = Local::new(Some(&host.link)).unwrap();
    for _ in 0..80 {
        guest.update("Гость", true, |_| {});
        host.update("Владелец", false, |_| {});
        if guest.remote.is_some() && host.remote.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(host.remote, Some(("Гость".into(), true)));
    assert_eq!(guest.remote, Some(("Владелец".into(), false)));
    let mut a = false;
    let mut b = false;
    for _ in 0..30 {
        let tone = std::array::from_fn(|i| {
            ((6000. * ((i / 2) as f32 * 0.08).sin()) as i16).to_le_bytes()[i % 2]
        });
        host.send(&tone);
        guest.send(&tone);
        let audible = |p: &[u8]| {
            p.len() == zvonilka_net::SIZE
                && p.as_chunks::<2>()
                    .0
                    .iter()
                    .any(|b| i16::from_le_bytes(*b).unsigned_abs() > 1000)
        };
        guest.update("Гость", false, |p| a |= audible(p));
        host.update("Владелец", false, |p| b |= audible(p));
        if a && b {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(a && b);
    drop(host);
    for _ in 0..30 {
        guest.update("Гость", false, |_| {});
        if guest.closed {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(guest.closed);
}
