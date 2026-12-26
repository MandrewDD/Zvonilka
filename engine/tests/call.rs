use std::net::UdpSocket;
use std::time::{Duration, Instant};
use zvonilka_core::{
    Call, Channel, DeviceKey, MAX_PACKET, MAX_PAYLOAD, PacketError, Path, SessionId,
};

const TTL: Duration = Duration::from_secs(12);

fn keys() -> DeviceKey {
    DeviceKey::generate().unwrap()
}
fn connect(a: &DeviceKey, b: &DeviceKey, id: SessionId) -> (Channel, Channel) {
    let (init, hello) = a.initiate(id, b.public()).unwrap();
    let (right, response) = b.accept(id, a.public(), &hello).unwrap();
    (init.finish(&response).unwrap(), right)
}

fn socket() -> UdpSocket {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    sock
}

fn transfer(from: &UdpSocket, to: &UdpSocket, bytes: &[u8]) -> Vec<u8> {
    let mut data = [0; 1200];
    assert_eq!(
        from.send_to(bytes, to.local_addr().unwrap()).unwrap(),
        bytes.len()
    );
    let (size, source) = to.recv_from(&mut data).unwrap();
    assert_eq!(source, from.local_addr().unwrap());
    data[..size].to_vec()
}

#[test]
fn ten_members_exchange_datagrams_in_both_directions() {
    let participants: Vec<_> = (0..10).map(|_| (keys(), socket())).collect();
    let mut call = Call::start(participants[0].0.public()).unwrap();
    for (key, _) in &participants[1..] {
        assert!(call.admit(key.public()));
    }
    let mut links = Vec::new();
    let now = Instant::now();
    for (i, (left, a)) in participants.iter().enumerate() {
        for (right, b) in &participants[i + 1..] {
            let (mut tx, mut rx) = connect(left, right, call.id());
            let first = tx.seal_probe(&[1; 80]).unwrap();
            assert_eq!(rx.open_probe(&transfer(a, b, &first)).unwrap(), [1; 80]);
            let reply = rx.seal_probe(&[2; 80]).unwrap();
            assert_eq!(tx.open_probe(&transfer(b, a, &reply)).unwrap(), [2; 80]);
            assert!(call.confirm(
                call.id(),
                left.public(),
                right.public(),
                Path::Direct,
                now,
                TTL
            ));
            links.push((a, b, tx, rx));
        }
    }
    assert_eq!(links.len(), 45);
    // All 45 sessions remain open. Use a deterministic clock; this is a
    // functional test, not a measurement of throughput or audio latency.
    let mut packet = [0; MAX_PACKET];
    let mut clear = [0; MAX_PACKET];
    let mut delivered = 0;
    for tick in 0..50u8 {
        let at = now + Duration::from_millis(u64::from(tick) * 20);
        for (a, b, tx, rx) in &mut links {
            let (path, data) = tx.send(&call, at, &[tick; 80], &mut packet).unwrap();
            assert_eq!(path, Path::Direct);
            assert_eq!(
                rx.receive(&call, at, &transfer(a, b, data), &mut clear)
                    .unwrap(),
                [tick; 80]
            );
            let (path, data) = rx.send(&call, at, &[255 - tick; 80], &mut packet).unwrap();
            assert_eq!(path, Path::Direct);
            assert_eq!(
                tx.receive(&call, at, &transfer(b, a, data), &mut clear)
                    .unwrap(),
                [255 - tick; 80]
            );
            delivered += 2;
        }
    }
    assert_eq!(delivered, 4500);
}

#[test]
fn automatic_relay_then_direct_and_back() {
    let (owner, left, right, helper) = (keys(), keys(), keys(), keys());
    let (a, b, h) = (left.public(), right.public(), helper.public());
    let mut call = Call::start(owner.public()).unwrap();
    for p in [a, b, h] {
        assert!(call.admit(p));
    }
    let now = Instant::now();
    let id = call.id();
    let via = Path::PeerRelay(h);
    assert!(call.confirm(id, a, b, Path::Turn, now, TTL));
    assert_eq!(call.route(a, b, now), Some(Path::Turn));
    assert!(call.confirm(id, a, h, Path::Direct, now, TTL));
    assert!(!call.confirm(id, a, b, via, now, TTL));
    assert!(call.confirm(id, b, h, Path::Direct, now, TTL));
    assert_eq!(call.helpers(a, b, now).collect::<Vec<_>>(), vec![h]);
    assert_eq!(call.route(a, b, now), Some(Path::Turn));
    let (mut tx, mut rx) = connect(&left, &right, id);
    let (_, mut helper_channel) = connect(&left, &helper, id);
    let (sa, sb, sh) = (socket(), socket(), socket());
    let packet = tx.seal_probe(b"ping").unwrap();
    let forwarded = transfer(&sa, &sh, &packet);
    assert_eq!(
        helper_channel.open_probe(&forwarded),
        Err(PacketError::Authentication)
    );
    assert_eq!(
        rx.open_probe(&transfer(&sh, &sb, &forwarded)).unwrap(),
        b"ping"
    );
    let ack = rx.seal_probe(b"pong").unwrap();
    assert_eq!(
        tx.open_probe(&transfer(&sh, &sa, &transfer(&sb, &sh, &ack)))
            .unwrap(),
        b"pong"
    );
    assert!(call.confirm(id, a, b, via, now, TTL));
    assert_eq!(call.route(b, a, now), Some(via));
    let mut buffer = [0; MAX_PACKET];
    let mut output = [0; MAX_PACKET];
    let (route, packet1) = tx.send(&call, now, b"via helper", &mut buffer).unwrap();
    assert_eq!(route, via);
    let encrypted = transfer(&sa, &sh, packet1);
    assert_eq!(
        helper_channel.receive(&call, now, &encrypted, &mut output),
        Err(PacketError::Authentication)
    );
    let delivered = transfer(&sh, &sb, &encrypted);
    assert_eq!(rx.open_probe(&delivered), Err(PacketError::Authentication));
    assert_eq!(
        rx.receive(&call, now, &delivered, &mut output).unwrap(),
        b"via helper"
    );
    let later = now + Duration::from_secs(8);
    assert!(call.confirm(id, a, b, Path::Direct, later, TTL));
    assert_eq!(call.route(a, b, later), Some(Path::Direct));
    let (route, packet2) = tx.send(&call, later, b"direct", &mut buffer).unwrap();
    assert_eq!(route, Path::Direct);
    assert_eq!(
        rx.receive(&call, later, &transfer(&sa, &sb, packet2), &mut output)
            .unwrap(),
        b"direct"
    );
    assert_eq!(
        rx.receive(&call, later, &delivered, &mut output),
        Err(PacketError::Replay)
    );
    assert_eq!(rx.open_probe(&packet), Err(PacketError::Replay));
    call.lost(a, b, Path::Direct);
    assert_eq!(call.route(a, b, later), Some(via));
    call.lost(b, h, Path::Direct);
    assert!(call.confirm(id, b, h, Path::Direct, later, TTL));
    assert_eq!(call.route(a, b, later), Some(Path::Turn));
    assert!(call.confirm(id, a, b, via, later, TTL));
    call.leave(h);
    assert_eq!(call.route(a, b, later), Some(Path::Turn));
    assert_eq!(call.route(a, b, now + TTL), None);
}

#[test]
fn owner_exit_closes_session_and_old_data_cannot_reopen_it() {
    let (a, b) = (keys(), keys());
    let mut call = Call::start(a.public()).unwrap();
    let id = call.id();
    let now = Instant::now();
    let (_, hello) = a.initiate(id, b.public()).unwrap();
    assert!(call.admit(b.public()));
    assert!(call.confirm(id, a.public(), b.public(), Path::WebSocket, now, TTL));
    let (mut tx, mut rx) = connect(&a, &b, id);
    let mut buf = [0; MAX_PACKET];
    let mut output = [0; MAX_PACKET];
    let (route, packet) = tx.send(&call, now, b"late", &mut buf).unwrap();
    assert_eq!(route, Path::WebSocket);
    call.leave(a.public());
    assert_eq!(
        rx.receive(&call, now, packet, &mut output),
        Err(PacketError::NoRoute)
    );
    assert_eq!(
        tx.send(&call, now, b"closed", &mut buf),
        Err(PacketError::NoRoute)
    );
    assert!(!call.is_open());
    assert!(!call.admit(a.public()));
    assert_eq!(call.route(a.public(), b.public(), now), None);
    let mut new = Call::start(a.public()).unwrap();
    assert!(new.admit(b.public()));
    assert_ne!(new.id(), id);
    assert!(!new.confirm(id, a.public(), b.public(), Path::Direct, now, TTL));
    assert!(b.accept(new.id(), a.public(), &hello).is_err());
    assert!(b.accept(id, keys().public(), &hello).is_err());
}

#[test]
fn reordering_duplicates_and_invalid_input() {
    let (mut tx, mut rx) = connect(&keys(), &keys(), [42; 16]);
    assert_eq!(tx.seal_probe(&[1; MAX_PAYLOAD + 1]), Err(PacketError::Size));
    let first = tx.seal_probe(b"one").unwrap();
    let next = tx.seal_probe(b"two").unwrap();
    let mut corrupt = next.clone();
    corrupt[0] = 7;
    assert_eq!(rx.open_probe(&corrupt), Err(PacketError::Authentication));
    assert_eq!(rx.open_probe(&next).unwrap(), b"two");
    assert_eq!(rx.open_probe(&first).unwrap(), b"one");
    assert_eq!(rx.open_probe(&first), Err(PacketError::Replay));
    let stale = tx.seal_probe(b"late").unwrap();
    for _ in 0..128 {
        tx.seal_probe(b"dropped").unwrap();
    }
    let current = tx.seal_probe(&[1; MAX_PAYLOAD]).unwrap();
    assert_eq!(rx.open_probe(&current).unwrap(), [1; MAX_PAYLOAD]);
    assert_eq!(rx.open_probe(&stale), Err(PacketError::Replay));
}
