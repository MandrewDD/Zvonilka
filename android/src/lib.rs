//! One active room per Android process. The service owns Java audio devices.
//! Handles never cross JNI. Drop the transport outside the audio lock.
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JString},
    sys::{jboolean, jint, jstring},
};
use serde_json::json;
use std::sync::Mutex;
use zvonilka_net::{AudioIn, AudioOut, Internet, Microphone, Mode, SIZE};

struct Room {
    net: Internet,
    mic: AudioIn,
    speaker: AudioOut,
    processor: Microphone,
}

static ROOM: Mutex<Option<Room>> = Mutex::new(None);

fn string(env: &JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_open(
    mut env: JNIEnv,
    _: JClass,
    link: JString,
    name: JString,
    mode: jint,
) -> jstring {
    let Ok(link) = env.get_string(&link).map(String::from) else {
        return std::ptr::null_mut();
    };
    let Ok(name) = env.get_string(&name).map(String::from) else {
        return std::ptr::null_mut();
    };
    let mode = match mode {
        1 => Mode::NoTurn,
        2 => Mode::DirectOnly,
        _ => Mode::Auto,
    };
    let Ok(mut room) = ROOM.lock() else {
        return std::ptr::null_mut();
    };
    if room.is_some() {
        return std::ptr::null_mut();
    }
    let Ok(net) =
        Internet::start_with_mode((!link.is_empty()).then_some(link.as_str()), &name, mode)
    else {
        return std::ptr::null_mut();
    };
    let Some(processor) = Microphone::new(true, true) else {
        return std::ptr::null_mut();
    };
    let out = string(&env, &net.link);
    if !out.is_null() {
        *room = Some(Room {
            processor,
            mic: net.input(),
            speaker: net.output(),
            net,
        });
    }
    out
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_state(env: JNIEnv, _: JClass) -> jstring {
    let Ok(lock) = ROOM.lock() else {
        return std::ptr::null_mut();
    };
    let Some(room) = lock.as_ref() else {
        return std::ptr::null_mut();
    };
    let s = room.net.status();
    let text = json!({
        "name":s.remote.as_ref().map(|r|r.0.as_str()).unwrap_or(""),
        "muted":s.remote.as_ref().is_none_or(|r|r.1),
        "ready":s.path.is_some(),"micMuted":room.net.is_muted(),
        "ended":s.ended,
        "peerEvents":room.net.journal.peer_count(),
        "route":s.label(),
        "mode":s.mode.label(),
        "report":s.report(),
        "received":s.received,"sent":s.sent
    });
    string(&env, &text.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_mute(_: JNIEnv, _: JClass, mute: jboolean) {
    if let Ok(lock) = ROOM.lock()
        && let Some(room) = lock.as_ref()
    {
        room.net.mute(mute != 0);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_filters(
    _: JNIEnv,
    _: JClass,
    noise: jboolean,
    gain: jboolean,
) {
    if let Ok(mut lock) = ROOM.lock()
        && let Some(room) = lock.as_mut()
        && let Some(processor) = Microphone::new(noise != 0, gain != 0)
    {
        room.processor = processor;
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_capture(
    env: JNIEnv,
    _: JClass,
    data: JByteArray,
) {
    let mut block = [0i8; SIZE];
    if env.get_byte_array_region(&data, 0, &mut block).is_ok()
        && let Ok(mut lock) = ROOM.try_lock()
        && let Some(room) = lock.as_mut()
        && !room.net.is_muted()
    {
        let mut block = block.map(|v| v as u8);
        room.processor.process(&mut block);
        room.mic.push(block);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_play(
    env: JNIEnv,
    _: JClass,
    data: JByteArray,
) -> jboolean {
    if let Ok(lock) = ROOM.try_lock()
        && let Some(room) = lock.as_ref()
        && let Some(block) = room.speaker.pop()
    {
        return env
            .set_byte_array_region(&data, 0, &block.map(|v| v as i8))
            .is_ok() as jboolean;
    }
    0
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_leave(_: JNIEnv, _: JClass) {
    let previous = ROOM.lock().ok().and_then(|mut lock| lock.take());
    drop(previous);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_share(_: JNIEnv, _: JClass, enabled: jboolean) {
    if let Ok(lock) = ROOM.lock()
        && let Some(room) = lock.as_ref()
    {
        room.net.journal.share(enabled != 0);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_journal(env: JNIEnv, _: JClass) -> jstring {
    let log = ROOM
        .lock()
        .ok()
        .and_then(|lock| lock.as_ref().map(|r| r.net.journal.clone()));
    log.map_or(std::ptr::null_mut(), |j| string(&env, &j.export()))
}
