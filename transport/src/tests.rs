use super::*;
use std::{thread::sleep, time::Instant};
fn check(policy: Policy, wanted: &[Path]) {
    check_pair(policy, policy, wanted, false)
}
fn check_pair(host_policy: Policy, policy: Policy, wanted: &[Path], https: bool) {
    let host = Internet::open(None, "host", host_policy).unwrap();
    let guest = Internet::open(Some(&host.link), "guest", policy).unwrap();
    host.journal.share(true);
    guest.journal.share(true);
    let sources = [host.input(), guest.input()];
    let sinks = [host.output(), guest.output()];
    let mut previous = [None; 2];
    let mut played = [0; 2];
    host.mute(false);
    guest.mute(false);
    let start = Instant::now();
    let mut step = 0;
    let mut n = 0;
    while start.elapsed() < Duration::from_secs(42) {
        n += 1;
        let s = [host.status(), guest.status()];
        for i in 0..2 {
            if s[i].path != previous[i] || n % 200 == 0 {
                println!("{}ms {i} {}", start.elapsed().as_millis(), s[i].report());
                if let Some(error) = s[i].turn_access_error {
                    println!("TURN access {error:?}");
                }
                previous[i] = s[i].path;
            }
            let b = std::array::from_fn(|j| {
                (((((j / 2) as f32)
                    * (if i == 0 { 0.15708 } else { 0.31416 })
                    * (1.0 + (n % 11) as f32 * 0.032))
                    .sin()
                    * 4500.) as i16)
                    .to_le_bytes()[j % 2]
            });
            if s[i].path.is_some() {
                if https {
                    assert_eq!(s[i].signal, "HTTPS");
                    assert_ne!(s[i].path, Some(Path::WebSocket));
                }
                if i == 0 {
                    host.mute(false)
                } else {
                    guest.mute(false)
                }
            }
            sources[i].push(b);
            if let Some(frame) = sinks[i].pop()
                && s[i].path == Some(wanted[step])
                && frame
                    .chunks_exact(2)
                    .any(|a| i16::from_le_bytes([a[0], a[1]]).unsigned_abs() > 800)
            {
                played[i] += 1;
            }
        }
        if played.iter().all(|x| *x >= 25)
            && host.journal.peer_count() > 0
            && guest.journal.peer_count() > 0
        {
            if step > 0
                && wanted[step] == Path::Direct
                && (host_policy.retry_after.is_some() || host_policy.lose_direct)
            {
                for state in &s {
                    assert_eq!(state.rounds, state.peer_round);
                    assert!(state.rounds >= 2);
                    assert!(state.candidates[1] > 0);
                    if host_policy.drop_round == 2 {
                        assert_eq!(state.rounds, 3);
                    }
                }
                if host_policy.drop_round == 2 {
                    assert_eq!(s[1].round_source, "собеседник");
                }
                if policy.block_ws && policy.retry_after != host_policy.retry_after {
                    assert_eq!(s[0].round_source, "собеседник");
                }
            }
            println!(
                "{}ms decoded audio frames {:?}",
                start.elapsed().as_millis(),
                played
            );
            step += 1;
            if step == wanted.len() {
                if policy.tls_only {
                    assert!(s.iter().all(|x| x.tls));
                }
                drop(host);
                for _ in 0..60 {
                    if guest.status().ended {
                        return;
                    }
                    sleep(Duration::from_millis(50));
                }
                panic!("owner left but guest still present")
            }
            played = [0; 2];
        }
        sleep(Duration::from_millis(20));
    }
    panic!("failed at {:?}: {played:?}", wanted[step])
}
#[test]
#[ignore]
fn internet_turn_retry() {
    check(
        Policy {
            direct_delay: Duration::from_secs(60),
            retry_after: Some(Duration::from_secs(5)),
            guest_only_pass: true,
            ..Default::default()
        },
        &[Path::Turn, Path::Direct],
    );
}
#[test]
#[ignore]
fn internet_direct() {
    check(
        Policy {
            no_turn: true,
            no_wss_media: true,
            ..Default::default()
        },
        &[Path::Direct],
    );
}
#[test]
#[ignore]
fn internet_turn() {
    check(
        Policy {
            no_direct: true,
            no_wss_media: true,
            guest_only_pass: true,
            ..Default::default()
        },
        &[Path::Turn],
    );
}
#[test]
#[ignore]
fn internet_tls() {
    check(
        Policy {
            no_direct: true,
            no_wss_media: true,
            tls_only: true,
            ..Default::default()
        },
        &[Path::Turn],
    );
}
#[test]
#[ignore]
fn internet_upgrade() {
    check(
        Policy {
            direct_delay: Duration::from_secs(4),
            no_turn: true,
            ..Default::default()
        },
        &[Path::WebSocket, Path::Direct],
    );
}
#[test]
fn link_is_private() {
    let (a, link) = Endpoint::new(None, "", Policy::default()).unwrap();
    let (b, _) = Endpoint::new(Some(&link), "x", Policy::default()).unwrap();
    assert!(
        a.room == b.room && a.id == b.id && a.owner == b.owner && a.key.public() != b.key.public()
    );
    assert!(!link.contains(&a.room));
    assert!(Endpoint::new(Some("zvonilka://join/zv3_"), "", Policy::default()).is_err());
}
#[test]
fn opus_preserves_upper_band() {
    // A 10 kHz tone used to alias to 6 kHz in the 16 kHz pipeline.
    let mut codec = media::Codec::new().unwrap();
    let mut high = 0.;
    let mut alias = 0.;
    let mut received = 0;
    for t in 0..60 {
        let tone = |i: usize, f: f64| std::f64::consts::TAU * f * i as f64 / RATE as f64;
        let frame = std::array::from_fn(|i| {
            let x = 5000. * tone(i / 2, 10000.).sin()
                + 4000. * tone(i / 2, 200. + 50. * (t % 4) as f64).sin();
            (x as i16).to_le_bytes()[i % 2]
        });
        let mut packet = [0; 512];
        let n = codec.encode(frame, &mut packet).unwrap();
        let decoded = codec.decode(&packet[..n]).unwrap();
        if t < 20 {
            continue;
        }
        let magnitude = |f| {
            let (mut a, mut b) = (0., 0.);
            for (i, bytes) in decoded.as_chunks::<2>().0.iter().enumerate() {
                let x = i16::from_le_bytes(*bytes) as f64;
                let (sin, cos) = tone(i, f).sin_cos();
                a += x * sin;
                b += x * cos;
            }
            a.hypot(b) * 2. / SAMPLES as f64
        };
        high += magnitude(10000.);
        alias += magnitude(6000.);
        received += 1;
    }
    assert!(
        high > 1000. * received as f64 && high > alias * 10.,
        "10 kHz {high}, 6 kHz {alias}"
    );
}

#[test]
fn silence() {
    let mut c = media::Codec::new().unwrap();
    let mut out = [0; 512];
    for _ in 0..20 {
        c.encode([0; SIZE], &mut out);
    }
    assert!(c.encode([0; SIZE], &mut out).is_none());
}

#[test]
#[ignore]
fn one_guest_disables_turn_for_both() {
    // Even the host with a valid pilot pass must not allocate TURN.
    for mode in [Mode::NoTurn, Mode::DirectOnly] {
        let host = Internet::open(
            None,
            "host",
            Policy {
                no_direct: true,
                ..Default::default()
            },
        )
        .unwrap();
        let guest = Internet::start_with_mode(Some(&host.link), "guest", mode).unwrap();
        host.mute(false);
        guest.mute(false);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(if mode == Mode::DirectOnly { 9 } else { 4 }) {
            host.input().push([66; SIZE]);
            guest.input().push([66; SIZE]);
            for client in [&host, &guest] {
                let s = client.status();
                if s.remote.is_some() {
                    assert_eq!(s.mode, mode);
                    assert_eq!(s.turn, "отключён");
                    if mode == Mode::DirectOnly {
                        assert_eq!(s.path, None);
                        assert_eq!(s.sent + s.received, 0);
                    }
                }
            }
            sleep(Duration::from_millis(20));
        }
        for client in [&host, &guest] {
            let s = client.status();
            assert!(s.remote.is_some(), "{}", s.report());
            if mode == Mode::DirectOnly {
                assert!(s.reason.contains("Нет прямой"));
            } else {
                assert_eq!(s.path, Some(Path::WebSocket));
            }
        }
    }
}

#[test]
#[ignore]
fn https_guest_offline_ws_direct() {
    let p = Policy {
        mode: Mode::DirectOnly,
        ..Default::default()
    };
    check_pair(
        p,
        Policy {
            block_ws: true,
            ..p
        },
        &[Path::Direct],
        true,
    );
}
#[test]
#[ignore]
fn https_host_offline_ws_turn() {
    let p = Policy {
        no_direct: true,
        guest_only_pass: true,
        ..Default::default()
    };
    check_pair(
        Policy {
            block_ws: true,
            ..p
        },
        p,
        &[Path::Turn],
        true,
    );
}
#[test]
#[ignore]
fn https_break_after_ready() {
    let p = Policy {
        mode: Mode::NoTurn,
        ..Default::default()
    };
    check_pair(
        p,
        Policy {
            break_hello: true,
            ..p
        },
        &[Path::Direct],
        true,
    );
}

#[test]
#[ignore]
fn recovery_guest_starts_after_idle_https_over_turn_tls() {
    // Let HTTPS enter its ten-second idle polling interval while speech continues.
    let p = Policy {
        tls_only: true,
        direct_delay: Duration::from_secs(60),
        retry_after: Some(Duration::from_secs(55)),
        ..Default::default()
    };
    check_pair(
        p,
        Policy {
            block_ws: true,
            retry_after: Some(Duration::from_secs(18)),
            ..p
        },
        &[Path::Turn, Path::Direct],
        true,
    );
}

#[test]
#[ignore]
fn recovery_guest_catches_up_after_missing_round_two() {
    let p = Policy {
        direct_delay: Duration::from_secs(60),
        no_turn: true,
        ..Default::default()
    };
    check_pair(
        Policy {
            drop_round: 2,
            retry_after: Some(Duration::from_secs(4)),
            ..p
        },
        Policy {
            retry_after: Some(Duration::from_secs(55)),
            ..p
        },
        &[Path::WebSocket, Path::Direct],
        false,
    );
}

#[test]
#[ignore]
fn recovery_after_active_direct_loss() {
    let p = Policy {
        no_turn: true,
        ..Default::default()
    };
    check_pair(
        Policy {
            lose_direct: true,
            ..p
        },
        p,
        &[Path::Direct, Path::WebSocket, Path::Direct],
        false,
    );
}

#[test]
#[ignore]
fn journal_one_way_and_revoke_during_call() {
    let a = Internet::start(None, "PrivateHostName").unwrap();
    let b = Internet::start(Some(&a.link), "PrivateGuestName").unwrap();
    let wait = |check: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(18));
            sleep(Duration::from_millis(40));
        }
    };
    wait(&|| a.status().path.is_some() && b.status().path.is_some());
    assert_eq!((a.journal.peer_count(), b.journal.peer_count()), (0, 0));
    a.journal.share(true);
    wait(&|| b.journal.peer_count() > 0);
    assert_eq!(a.journal.peer_count(), 0);
    let json = b.journal.export();
    assert!(!json.contains("Private") && !json.contains("zv4_"));
    let data: serde_json::Value = serde_json::from_str(&json).unwrap();
    let rows = data["timeline"].as_array().unwrap();
    assert!(
        rows.windows(2)
            .all(|p| p[0]["t_ms"].as_i64() <= p[1]["t_ms"].as_i64())
    );
    assert!(rows.iter().any(|e| e["side"] == "host"));
    assert!(rows.iter().any(|e| e["side"] == "guest"));
    a.journal.share(false);
    wait(&|| b.journal.peer_count() == 0);
    assert!(a.status().path.is_some() && b.status().path.is_some());
}
