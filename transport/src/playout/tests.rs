use super::*;
use crate::media::Codec;

fn packets(count: usize) -> Vec<Vec<u8>> {
    let mut enc = Codec::new().unwrap();
    let mut phase = 0f64;
    (0..count)
        .map(|k| {
            let mut frame = [0; SAMPLES * 2];
            for (i, pair) in frame.chunks_exact_mut(2).enumerate() {
                let t = (k * SAMPLES + i) as f64 / RATE as f64;
                phase += std::f64::consts::TAU * (160. + 25. * (t * 10.).sin()) / RATE as f64;
                let x = (phase.sin() + 0.4 * (phase * 3.).sin() + 0.22 * (phase * 7.).sin())
                    * (8000. + 4000. * (t * 22.).sin());
                pair.copy_from_slice(&(x as i16).to_le_bytes());
            }
            let mut buf = [0; 512];
            let n = enc.encode(frame, &mut buf).unwrap();
            buf[..n].to_vec()
        })
        .collect()
}
fn audible(p: &Block) -> bool {
    p.chunks_exact(2)
        .any(|x| i16::from_le_bytes([x[0], x[1]]).unsigned_abs() > 100)
}
#[test]
fn recover_reordering_and_bursts_on_the_same_trace() {
    let frames = packets(200);
    let mut old = Codec::new().unwrap();
    let mut new = Playout::new().unwrap();
    let start = Instant::now();
    let mut arrivals = Vec::new();
    for (i, p) in frames.iter().enumerate() {
        if [15, 43, 44, 86, 138].contains(&i) {
            continue;
        }
        let delay = if [7, 26, 72, 109, 175].contains(&i) {
            2
        } else {
            0
        };
        arrivals.push((i + delay, p));
    }
    arrivals.sort_by_key(|(i, _)| *i);
    let mut old_audio = 0;
    let mut new_audio = 0;
    for tick in 0..202 {
        let now = start + Duration::from_millis(tick as u64 * FRAME);
        for (_, packet) in arrivals.iter().filter(|(at, _)| *at == tick) {
            if old.decode(packet).is_some_and(|p| audible(&p)) {
                old_audio += 1
            }
            assert!(new.push(packet, now));
        }
        if let Some(p) = new.render(now) {
            assert!(tick >= 2);
            if audible(&p) {
                new_audio += 1;
            }
        }
    }
    println!(
        "200 frames, 5 lost, 5 reordered: old {old_audio}, buffered {new_audio}, FEC attempts {}, explicit PLC {}",
        new.fec, new.plc
    );
    assert_eq!((old_audio, new_audio), (190, 200));
    assert_eq!((new.gaps, new.late, new.fec, new.plc), (5, 0, 4, 1));
    assert_eq!(new.next, 201);
}
#[test]
fn encoder_really_sends_recovery_data() {
    let frames = packets(100);
    let mut different = 0;
    for group in frames.chunks_exact(10) {
        let mut a = Decoder::new(RATE, Channels::Mono).unwrap();
        let mut b = Decoder::new(RATE, Channels::Mono).unwrap();
        let mut x = [0; SAMPLES];
        let mut y = [0; SAMPLES];
        for p in &group[..8] {
            a.decode(&p[4..], &mut x, false).unwrap();
            b.decode(&p[4..], &mut y, false).unwrap();
        }
        assert_eq!(x, y);
        a.decode(&group[9][4..], &mut x, true).unwrap();
        b.decode(&[], &mut y, false).unwrap();
        if x != y {
            different += 1
        }
    }
    println!("Recovery differs from PLC in {different}/10 windows");
    assert!(different > 0);
}
#[test]
fn idle_does_not_spend_sequence_numbers_or_conceal_forever() {
    let p = packets(3);
    let mut b = Playout::new().unwrap();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert!(b.push(&p[0], at(0)));
    assert!(!b.push(&p[0], at(1)));
    assert!(b.render(at(39)).is_none());
    assert!(b.render(at(40)).is_some());
    assert!(!b.push(&p[0], at(50)));
    for t in (60..=100).step_by(20) {
        assert!(b.render(at(t)).is_some());
    }
    assert!(b.render(at(120)).is_none());
    assert!(b.render(at(1000)).is_none());
    assert!(b.push(&p[1], at(1100)));
    assert!(b.render(at(1140)).is_some());
    assert_eq!((b.next, b.gaps, b.late, b.plc), (3, 0, 2, 3));
    assert!(b.render(at(1160)).is_some());
    assert!(b.push(&p[2], at(1170)));
    assert!(b.render(at(1180)).is_some());
    assert_eq!((b.next, b.gaps), (4, 0));
    assert!(b.target > MIN);
}
#[test]
fn jitter_increases_delay_then_stable_arrivals_reduce_it() {
    let mut b = Playout::new().unwrap();
    let start = Instant::now();
    for i in 0..60 {
        b.observe(i, start + Duration::from_millis((i / 3) * 60));
    }
    assert_eq!(b.target, MAX);
    for i in 60..600 {
        b.observe(i, start + Duration::from_millis(i * FRAME));
    }
    assert_eq!(b.target, MIN);
}
#[test]
fn wait_for_late_packet_when_jitter_rises_mid_stream() {
    let p = packets(5);
    let mut b = Playout::new().unwrap();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    assert!(b.push(&p[0], at(0)));
    assert!(b.render(at(40)).is_some());
    b.target = 3;
    assert!(b.push(&p[2], at(55)));
    assert!(b.render(at(60)).is_some());
    assert_eq!(b.next, 2);
    assert!(b.push(&p[1], at(70)));
    assert!(b.render(at(80)).is_some());
    assert!(b.render(at(100)).is_some());
    assert_eq!((b.next, b.gaps, b.fec), (4, 0, 0));
}

#[test]
fn flood_and_sequence_wrap_are_bounded() {
    let mut b = Playout::new().unwrap();
    let mut p = packets(1).pop().unwrap();
    let start = Instant::now();
    assert!(!b.push(&[], start));
    for n in [u32::MAX - 1, u32::MAX, 0, 1] {
        p[..4].copy_from_slice(&n.to_be_bytes());
        assert!(b.push(&p, start));
    }
    for i in 2..6 {
        assert!(b.render(start + Duration::from_millis(i * FRAME)).is_some());
    }
    assert_eq!(b.next, u32::MAX as u64 + 3);
    for n in 2..80u32 {
        p[..4].copy_from_slice(&n.to_be_bytes());
        assert!(b.push(&p, start));
        assert!(b.packets.len() <= LIMIT);
    }
    assert!(b.drops > 0);
}
