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
    let peers = room.net.participants();
    let text = json!({
        "pairs":room.net.encounters(),
        "live":room.net.presence(),
        "leader":room.net.is_host(),
        "room":if room.net.host||room.net.saved_id.is_some(){zvonilka_net::account::room_id(&room.net.link)}else{String::new()},
        "owner":peers.iter().find(|p|p.owner).map(|p|p.name.as_str()).unwrap_or(""),
        "peers":peers.iter().map(|p|json!({"id":p.id,"name":p.name,"leader":room.net.saved_id.is_some()&&p.owner,"muted":p.muted,"route":p.state.label(),"volume":p.volume,"received":p.state.received,"level":p.bars.iter().copied().fold(0f32,f32::max)})).collect::<Vec<_>>(),
        "name":s.remote.as_ref().map(|r|r.0.as_str()).unwrap_or(""),
        "muted":s.remote.as_ref().is_none_or(|r|r.1),
        "ready":s.path.is_some(),"micMuted":room.net.is_muted(),
        "ended":s.ended,
        "peerEvents":room.net.journal.peer_count(),
        "route":s.label(),
        "mode":s.mode.label(),
        "report":room.net.report(),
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

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_init(
    env: JNIEnv,
    _: JClass,
    context: jni::objects::JObject,
) {
    static CONTEXT: std::sync::OnceLock<jni::objects::GlobalRef> = std::sync::OnceLock::new();
    if let (Ok(vm), Ok(global)) = (env.get_java_vm(), env.new_global_ref(context)) {
        CONTEXT.get_or_init(|| {
            // The VM and the global Application reference outlive the DNS resolver.
            unsafe {
                zvonilka_net::install_android_jni_context(
                    vm.get_java_vm_pointer().cast(),
                    global.as_obj().as_raw().cast(),
                );
            }
            global
        });
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_volume(
    _: JNIEnv,
    _: JClass,
    id: jint,
    value: jint,
) {
    if let Ok(lock) = ROOM.lock()
        && let Some(r) = lock.as_ref()
    {
        r.net.set_volume(id as u32, value.clamp(0, 150) as u32);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_networkChanged(_: JNIEnv, _: JClass) {
    if let Ok(lock) = ROOM.lock()
        && let Some(r) = lock.as_ref()
    {
        r.net.network_changed();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_accounts(_: JNIEnv, _: JClass) -> jboolean {
    zvonilka_net::account::enabled() as jboolean
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_account(
    mut env: JNIEnv,
    _: JClass,
    input: JString,
) -> jstring {
    let request = env
        .get_string(&input)
        .ok()
        .map(String::from)
        .and_then(|s| serde_json::from_str::<zvonilka_net::account::Request>(&s).ok());
    request
        .and_then(|r| {
            let result = r.run();
            if let zvonilka_net::account::Reply::Synced { data } = &result
                && let Ok(mut lock) = ROOM.lock()
                && let Some(room) = lock.as_mut()
                && let Some(s) = data
                    .rooms
                    .iter()
                    .find(|r| Some(&r.id) == room.net.saved_id.as_ref())
            {
                room.net.update_directory(s);
                room.net.link = s.link.clone();
            }
            serde_json::to_string(&result).ok()
        })
        .map_or(std::ptr::null_mut(), |s| string(&env, &s))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_events(_: JNIEnv, _: JClass) -> jint {
    use zvonilka_net::events;
    (events::online() as jint) | ((events::changed() as jint) << 1)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_watch(
    mut env: JNIEnv,
    _: JClass,
    token: JString,
    key: JString,
) {
    let Ok(t) = env.get_string(&token).map(String::from) else {
        return;
    };
    if t.is_empty() {
        zvonilka_net::events::stop();
        return;
    }
    if let Ok(k) = env.get_string(&key) {
        zvonilka_net::events::start(&t, &String::from(k));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_photoDir(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
) {
    if let Ok(dir) = env.get_string(&path) {
        zvonilka_net::photo::init(String::from(dir).into());
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_packPhoto(
    env: JNIEnv,
    _: JClass,
    bytes: JByteArray,
) -> jstring {
    env.convert_byte_array(bytes)
        .ok()
        .and_then(|x| zvonilka_net::photo::prepare(&x))
        .map_or(std::ptr::null_mut(), |s| string(&env, &s))
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_photoBytes(
    mut env: JNIEnv,
    _: JClass,
    handle: JString,
) -> jni::sys::jbyteArray {
    let Some(id) = env.get_string(&handle).ok().map(String::from) else {
        return std::ptr::null_mut();
    };
    zvonilka_net::photo::read(&id)
        .and_then(|b| env.byte_array_from_slice(&b).ok())
        .map_or(std::ptr::null_mut(), |a| a.into_raw())
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_forgetPhoto(
    mut env: JNIEnv,
    _: JClass,
    handle: JString,
) {
    if let Ok(id) = env.get_string(&handle) {
        zvonilka_net::photo::remove(&String::from(id));
    }
}

// Local-only cache adapter. Java stores the returned cache under Android
// Keystore protection. Only the separate wire object goes to the Worker.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_zvonilka_app_Native_chat(
    mut env: JNIEnv,
    _: JClass,
    cache: JString,
    command: JString,
) -> jstring {
    use zvonilka_net::chat::Chat;
    let result = (|| {
        let state: String = env.get_string(&cache).ok()?.into();
        let cmd: String = env.get_string(&command).ok()?.into();
        let cmd: serde_json::Value = serde_json::from_str(&cmd).ok()?;
        let me = cmd["me"].as_str()?;
        let mut chat: Chat = if state.is_empty() {
            Chat::new(me)?
        } else {
            serde_json::from_str(&state).ok()?
        };
        if me != chat.me {
            return None;
        }
        let dirty = match cmd["op"].as_str()? {
            "send" => {
                if !chat.attach(
                    cmd["peer"].as_str()?,
                    cmd["name"].as_str()?,
                    cmd["text"].as_str()?,
                    cmd["reply"].as_str().unwrap_or(""),
                    cmd["photo"].as_str().unwrap_or(""),
                ) {
                    return None;
                }
                true
            }
            op @ ("local" | "retry" | "cancel" | "edit" | "delete") => {
                if !chat.act(
                    cmd["peer"].as_str()?,
                    cmd["id"].as_str()?,
                    cmd["mine"].as_bool()?,
                    op,
                    cmd["text"].as_str().unwrap_or(""),
                ) {
                    return None;
                }
                true
            }
            "read" => chat.read(cmd["peer"].as_str()?),
            "sync" => chat.merge(&cmd["chat"]),
            "open" => false,
            _ => return None,
        };
        let mut data = json!({"dirty":dirty||state.is_empty(),"cache":serde_json::to_string(&chat).ok()?,
            "wire":chat.wire(),"pending":chat.pending(),"recent":chat.recent()});
        if dirty || cmd["op"] == "open" {
            for line in &mut chat.lines {
                if line.caption().is_empty() {
                    line.text.clear();
                }
            }
            data["lines"] = json!(chat.lines);
        }
        Some(data.to_string())
    })();
    result.map_or(std::ptr::null_mut(), |s| string(&env, &s))
}
