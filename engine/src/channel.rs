//! Pairwise media encryption, independent of the selected network path.
//! Public keys must come from a trusted roster. A room URL alone is not one.
use crate::{Call, Path, Peer, SessionId};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::time::Instant;
use zeroize::Zeroizing;

const PROTOCOL: &str = "Noise_KK_25519_ChaChaPoly_BLAKE2s";
const TAG: usize = 16;
const SEQUENCE: usize = 8;
pub const MAX_PAYLOAD: usize = 1100;
pub const MAX_PACKET: usize = SEQUENCE + MAX_PAYLOAD + TAG;

pub struct DeviceKey {
    private: Zeroizing<Vec<u8>>,
    public: Peer,
}

struct Endpoints {
    session: SessionId,
    local: Peer,
    remote: Peer,
}

pub struct Handshake(HandshakeState, Endpoints);

impl DeviceKey {
    pub fn generate() -> Result<Self, snow::Error> {
        let keys = Builder::new(PROTOCOL.parse()?).generate_keypair()?;
        Ok(Self {
            private: Zeroizing::new(keys.private),
            public: keys.public.try_into().map_err(|_| snow::Error::Input)?,
        })
    }

    pub fn public(&self) -> Peer {
        self.public
    }

    fn setup<'a>(
        &'a self,
        session: &'a SessionId,
        peer: &'a Peer,
    ) -> Result<Builder<'a>, snow::Error> {
        if peer == &self.public {
            return Err(snow::Error::Input);
        }
        Builder::new(PROTOCOL.parse()?)
            .local_private_key(&self.private)?
            .remote_public_key(peer)?
            .prologue(session)
    }

    pub fn initiate(
        &self,
        session: SessionId,
        peer: Peer,
    ) -> Result<(Handshake, Vec<u8>), snow::Error> {
        let mut state = self.setup(&session, &peer)?.build_initiator()?;
        let message = send_handshake(&mut state)?;
        Ok((
            Handshake(
                state,
                Endpoints {
                    session,
                    local: self.public,
                    remote: peer,
                },
            ),
            message,
        ))
    }

    pub fn accept(
        &self,
        session: SessionId,
        peer: Peer,
        hello: &[u8],
    ) -> Result<(Channel, Vec<u8>), snow::Error> {
        let mut state = self.setup(&session, &peer)?.build_responder()?;
        read_handshake(&mut state, hello)?;
        let response = send_handshake(&mut state)?;
        let endpoints = Endpoints {
            session,
            local: self.public,
            remote: peer,
        };
        Ok((Channel::new(state, endpoints)?, response))
    }
}

fn send_handshake(state: &mut HandshakeState) -> Result<Vec<u8>, snow::Error> {
    let mut buf = vec![0; 128];
    let size = state.write_message(&[], &mut buf)?;
    buf.truncate(size);
    Ok(buf)
}

fn read_handshake(state: &mut HandshakeState, msg: &[u8]) -> Result<(), snow::Error> {
    if msg.len() != 48 || state.read_message(msg, &mut [0; 128])? != 0 {
        return Err(snow::Error::Input);
    }
    Ok(())
}

impl Handshake {
    pub fn finish(mut self, answer: &[u8]) -> Result<Channel, snow::Error> {
        read_handshake(&mut self.0, answer)?;
        Channel::new(self.0, self.1)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PacketError {
    NoRoute,
    Size,
    Replay,
    Authentication,
    Exhausted,
}

/// Retained across route changes. A duplicate arriving through the previous
/// path cannot play a second time. Accept out-of-order audio within 128 frames.
pub struct Channel {
    endpoints: Endpoints,
    noise: StatelessTransportState,
    next: u64,
    highest: u64,
    seen: u128,
}

impl Channel {
    fn new(state: HandshakeState, endpoints: Endpoints) -> Result<Self, snow::Error> {
        Ok(Self {
            endpoints,
            noise: state.into_stateless_transport_mode()?,
            next: 0,
            highest: 0,
            seen: 0,
        })
    }

    fn path(&self, call: &Call, now: Instant) -> Result<Path, PacketError> {
        let e = &self.endpoints;
        if e.session != call.id() {
            return Err(PacketError::NoRoute);
        }
        call.route(e.local, e.remote, now)
            .ok_or(PacketError::NoRoute)
    }

    /// Return a single selected route and an encrypted datagram in reusable storage.
    pub fn send<'a>(
        &mut self,
        call: &Call,
        now: Instant,
        frame: &[u8],
        out: &'a mut [u8; MAX_PACKET],
    ) -> Result<(Path, &'a [u8]), PacketError> {
        let route = self.path(call, now)?;
        let n = self.seal_into(b"media", frame, out)?;
        Ok((route, &out[..n]))
    }

    /// Accept a packet in flight during handover, but never after session teardown.
    pub fn receive<'a>(
        &mut self,
        call: &Call,
        now: Instant,
        packet: &[u8],
        out: &'a mut [u8; MAX_PACKET],
    ) -> Result<&'a [u8], PacketError> {
        self.path(call, now)?;
        let n = self.open_into(b"media", packet, out)?;
        Ok(&out[..n])
    }

    /// Control probes must also work before the first confirmed route.
    pub fn seal_probe(&mut self, frame: &[u8]) -> Result<Vec<u8>, PacketError> {
        let mut buf = [0; MAX_PACKET];
        let n = self.seal_into(b"probe", frame, &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    pub fn open_probe(&mut self, packet: &[u8]) -> Result<Vec<u8>, PacketError> {
        let mut buf = [0; MAX_PACKET];
        let n = self.open_into(b"probe", packet, &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    fn seal_into(
        &mut self,
        kind: &[u8],
        frame: &[u8],
        packet: &mut [u8; MAX_PACKET],
    ) -> Result<usize, PacketError> {
        if frame.is_empty() || frame.len() > MAX_PAYLOAD {
            return Err(PacketError::Size);
        }
        let seq = self.next;
        self.next = seq.checked_add(1).ok_or(PacketError::Exhausted)?;
        packet[..SEQUENCE].copy_from_slice(&seq.to_be_bytes());
        let n = self
            .noise
            .write_message_with_additional_data(seq, kind, frame, &mut packet[SEQUENCE..])
            .map_err(|_| PacketError::Authentication)?;
        Ok(SEQUENCE + n)
    }

    fn open_into(
        &mut self,
        kind: &[u8],
        packet: &[u8],
        clear: &mut [u8; MAX_PACKET],
    ) -> Result<usize, PacketError> {
        if !(SEQUENCE + TAG + 1..=SEQUENCE + TAG + MAX_PAYLOAD).contains(&packet.len()) {
            return Err(PacketError::Size);
        }
        let (header, ciphertext) = packet
            .split_first_chunk::<SEQUENCE>()
            .ok_or(PacketError::Size)?;
        let seq = u64::from_be_bytes(*header);
        let distance = self.highest.saturating_sub(seq);
        if distance >= 128 || (seq <= self.highest && (self.seen >> distance) & 1 != 0) {
            return Err(PacketError::Replay);
        }
        let count = self
            .noise
            .read_message_with_additional_data(seq, kind, ciphertext, clear)
            .map_err(|_| PacketError::Authentication)?;
        // Only authenticated input can advance the window.
        if seq > self.highest {
            let shift = seq - self.highest;
            self.seen = if shift >= 128 { 0 } else { self.seen << shift };
            self.highest = seq;
        }
        self.seen |= 1u128 << distance;
        Ok(count)
    }
}
