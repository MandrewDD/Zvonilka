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
        if frames >= 180 || (frames >= 50 && state.remote.is_none()) {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    println!(
        "Windows decoded {frames} audible frames\n{}",
        host.status().report()
    );
    assert!(frames >= 50);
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
