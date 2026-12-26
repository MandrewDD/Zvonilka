//! Counterpart for the Android instrumented network check. No audio devices.
use std::{
    env, fs,
    thread::sleep,
    time::{Duration, Instant},
};
use zvonilka_net::{Internet, Microphone, SIZE};
fn main() {
    let path = env::args_os().nth(1).expect("temporary invitation path");
    let sample = env::args_os().nth(2).map(|path| fs::read(path).unwrap());
    let mut mic = Microphone::new(true, true).unwrap();
    let mut pos = 0;
    let host = Internet::start(None, "Windows").unwrap();
    host.journal.share(true);
    let extra = env::args_os().nth(3).filter(|s| s == "3").map(|_| {
        let c = Internet::start(Some(&host.link), "Windows2").unwrap();
        c.journal.share(true);
        c.mute(false);
        c
    });
    let mut group_ok = false;
    let mut windows_to_android = 0;
    fs::write(&path, &host.link).unwrap();
    host.mute(false);
    let (source, sink) = (host.input(), host.output());
    let start = Instant::now();
    let mut frames = 0;
    let mut n = 0;
    let mut last = None;
    while start.elapsed() < Duration::from_secs(40) {
        n += 1;
        let state = host.status();
        if last != state.path {
            println!("{}", state.report());
            last = state.path;
        }
        if state.path.is_some() {
            host.mute(false);
            let b = std::array::from_fn(|j| {
                ((((j / 2) as f32 * (0.22 + (n % 9) as f32 * 0.012)).sin() * 3800.) as i16)
                    .to_le_bytes()[j % 2]
            });
            if let Some(c) = &extra {
                c.input().push(b);
                let _ = c.output().pop();
                if [c, &host].iter().all(|w| {
                    let peers = w.participants();
                    peers.len() == 2 && peers.iter().all(|p| p.state.received >= 50)
                }) {
                    group_ok = true;
                }
                if let Some(p) = host.participants().iter().find(|p| p.name == "Android") {
                    windows_to_android = windows_to_android.max(p.state.sent);
                }
            }
            if let Some(pcm) = sample.as_ref() {
                let mut speech = pcm[pos..pos + SIZE].try_into().unwrap();
                mic.process(&mut speech);
                source.push(speech);
                pos += SIZE;
                if pos + SIZE > pcm.len() {
                    pos = 0;
                }
            } else {
                source.push(b);
            }
        }
        if let Some(b) = sink.pop()
            && b.chunks_exact(2)
                .any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 600)
        {
            frames += 1;
        }
        if extra.is_some() {
            if group_ok && windows_to_android >= 100 && host.participants().len() == 1 {
                break;
            }
        } else if frames >= 180 || (frames >= 50 && state.remote.is_none()) {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    println!(
        "Windows decoded {frames} audible frames\n{}",
        host.status().report()
    );
    assert!(frames >= 50);
    if extra.is_some() {
        assert!(group_ok);
        println!("Both Windows clients decoded both peers");
    }
    let data: serde_json::Value = serde_json::from_str(&host.journal.export()).unwrap();
    println!("Windows received {} remote events", data["peer_events"]);
    assert!(data["peer_events"].as_u64().unwrap() > 0);
    assert!(
        data["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["os"] == "Android" && e["side"] == "guest")
    );
}
