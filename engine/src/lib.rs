//! Shared voice room and media transport core.
//! No UI, audio devices, platform networking or account service in this layer.
mod channel;
mod room;

pub use channel::{Channel, DeviceKey, Handshake, MAX_PACKET, MAX_PAYLOAD, PacketError};
pub use room::{Call, Path, Peer, SessionId};
