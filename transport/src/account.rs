//! Optional account API. The call path never waits for account availability.
use serde::{Deserialize, Serialize};
use std::time::Duration;
use std::{collections::BTreeMap, sync::Mutex};

// Only reuse entries explicitly returned for this authenticated account.
static PICTURES: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
fn prepare_sync(data: &mut serde_json::Value) {
    if let Ok(cache) = PICTURES.lock() {
        let tags: BTreeMap<_, _> = cache.iter().map(|(id, (tag, _))| (id, tag)).collect();
        data["avatar_tags"] = serde_json::json!(tags);
    }
}
fn finish_sync(v: &mut serde_json::Value) {
    if let Some(values) = v.get_mut("avatars").and_then(|a| a.as_object_mut())
        && let Ok(mut cache) = PICTURES.lock()
    {
        let mut next = BTreeMap::new();
        values.retain(|id, entry| {
            let Some(tag) = entry[0].as_str().map(str::to_owned) else {
                return false;
            };
            let pic = entry[1].as_str().map(str::to_owned).or_else(|| {
                cache
                    .get(id)
                    .filter(|(t, _)| *t == tag)
                    .map(|(_, s)| s.clone())
            });
            let Some(pic) = pic else { return false };
            next.insert(id.clone(), (tag, pic.clone()));
            *entry = serde_json::Value::String(pic);
            true
        });
        *cache = next;
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Code {
        email: String,
    },
    Verify {
        challenge: String,
        code: String,
    },
    Me {
        token: String,
    },
    Sync {
        token: String,
        data: serde_json::Value,
    },
    Logout {
        token: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Sent {
        challenge: String,
    },
    SignedIn {
        account_id: String,
        token: String,
        expires: u64,
    },
    Active {
        account_id: String,
        expires: u64,
    },
    SignedOut,
    Synced {
        data: Snapshot,
    },
    Error {
        message: String,
    },
}
impl Reply {
    fn error(msg: &str) -> Self {
        Self::Error {
            message: msg.into(),
        }
    }
}
const OFFLINE: &str = "Сервис аккаунтов недоступен. Повторите позже";
pub(crate) const HOST: &str = "https://zvonilka-accounts.moseenkowam.workers.dev";
pub fn enabled() -> bool {
    option_env!("ZVONILKA_ACCOUNTS") != Some("0")
}

impl Request {
    // Desktop and JNI invoke this on a separate thread. No secrets go in URLs or errors.
    pub fn run(self) -> Reply {
        if !enabled() {
            return Reply::error(OFFLINE);
        }
        self.call(HOST)
    }
    fn call(self, base: &str) -> Reply {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt
                .block_on(self.send(base))
                .unwrap_or_else(|| Reply::error(OFFLINE)),
            Err(_) => Reply::error(OFFLINE),
        }
    }
    async fn send(mut self, base: &str) -> Option<Reply> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(14))
            .build()
            .ok()?;
        let route = |path: &str| http.post(format!("{base}/v1/{path}"));
        if let Self::Sync { data, .. } = &mut self {
            prepare_sync(data);
        }
        let request = match &mut self {
            Self::Code { .. } => route("code").json(&self),
            Self::Verify { .. } => route("verify").json(&self),
            Self::Sync { token, data } => {
                let req = route("sync").bearer_auth(token);
                if let Some(bytes) = super::photo::upload(data) {
                    let mut packet = serde_json::to_vec(data).ok()?;
                    packet.push(b'\n');
                    packet.extend_from_slice(&bytes);
                    req.header("Content-Type", "application/octet-stream")
                        .body(packet)
                } else {
                    req.json(data)
                }
            }
            Self::Me { token } => route("me").bearer_auth(token),
            Self::Logout { token } => route("logout").bearer_auth(token),
        };
        let mut response = request.send().await.ok()?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(bytes) = response.chunk().await.ok()? {
            if body.len() + bytes.len() > 7 * 1024 * 1024 {
                return None;
            }
            body.extend_from_slice(&bytes);
        }
        let envelope = if response.headers().get("Content-Type")?.to_str().ok()?
            == "application/octet-stream"
        {
            let i = body.iter().position(|b| *b == b'\n')?;
            super::photo::stage(&body[i + 1..]);
            &body[..i]
        } else {
            &body
        };
        let mut v: serde_json::Value = serde_json::from_slice(envelope).ok()?;
        drop(body);
        if status != 200 {
            return Some(match status {
                401 => Reply::SignedOut,
                403 => Reply::error("Нет доступа к комнате"),
                409 if v["error"] == "room_link" => {
                    Reply::error("Ссылка устарела или комната заполнена")
                }
                409 if v["error"] == "room_limit" => Reply::error("Можно сохранить до 40 комнат"),
                400 if v["error"] == "room_title" => Reply::error("Введите название комнаты"),
                409 if v["error"] == "gone" => Reply::error("Приглашение уже недоступно"),
                409 if v["error"] == "not_present" => {
                    Reply::error("Добавить контакт можно только во время общего звонка")
                }
                409 => Reply::error("Приглашение недоступно. Попробуйте позже"),
                429 => Reply::error("Слишком много попыток. Повторите позже"),
                400 if v["error"] == "invalid_email" => Reply::error("Проверьте адрес почты"),
                400 => Reply::error("Код неверный или устарел"),
                _ => Reply::error(OFFLINE),
            });
        }
        let field = |k: &str, n: usize| {
            v[k].as_str()
                .filter(|s| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
        };
        Some(match self {
            Self::Sync { .. } => {
                finish_sync(&mut v);
                Reply::Synced {
                    data: serde_json::from_value(v).ok()?,
                }
            }
            Self::Code { .. } => Reply::Sent {
                challenge: field("challenge", 32)?,
            },
            Self::Verify { .. } => Reply::SignedIn {
                account_id: field("account_id", 32)?,
                token: field("token", 64)?,
                expires: v["expires"].as_u64()?,
            },
            Self::Me { .. } => Reply::Active {
                account_id: field("account_id", 32)?,
                expires: v["expires"].as_u64()?,
            },
            Self::Logout { .. } if v["ok"] == true => Reply::SignedOut,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local Miniflare with intercepted mail"]
    fn local_registration() {
        let Ok(port) = std::env::var("ZV_TEST_PORT") else {
            return;
        };
        let port = port.parse::<u16>().unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let email = "client@example.org".to_owned();
        let Reply::Sent { challenge } = (Request::Code { email }).call(&base) else {
            panic!("code")
        };
        let code = std::fs::read_to_string(std::env::var_os("ZV_TEST_INBOX").unwrap()).unwrap();
        let Reply::SignedIn {
            account_id, token, ..
        } = (Request::Verify { challenge, code }).call(&base)
        else {
            panic!("verify")
        };
        assert!(
            matches!(Request::Me{token:token.clone()}.call(&base), Reply::Active{account_id:id,..} if id==account_id)
        );
        use crate::{Internet, Mode, Policy};
        use serde_json::json;
        let (addr, stop) = crate::tests::rendezvous();
        let policy = Policy {
            mode: Mode::DirectOnly,
            quic: true,
            test_ws: Some(addr),
            ..Policy::default()
        };
        let a = Internet::open(None, "A", policy).unwrap();
        let b = Internet::open(Some(&a.link), "B", policy).unwrap();
        for _ in 0..200 {
            if !a.encounters().is_empty() && !b.encounters().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(a.encounters().len(), 1);
        assert_eq!(b.encounters().len(), 1);
        let Reply::Sent { challenge } = (Request::Code {
            email: "other@example.org".into(),
        })
        .call(&base) else {
            panic!("code b")
        };
        let code = std::fs::read_to_string(std::env::var_os("ZV_TEST_INBOX").unwrap()).unwrap();
        let Reply::SignedIn {
            account_id: other,
            token: second,
            ..
        } = (Request::Verify { challenge, code }).call(&base)
        else {
            panic!("login b")
        };
        let sync = |token: &str, data| match (Request::Sync {
            token: token.to_owned(),
            data,
        })
        .call(&base)
        {
            Reply::Synced { data } => data,
            Reply::Error { message } => panic!("sync: {message}"),
            _ => panic!("unexpected reply"),
        };
        sync(&second, json!({"name":"Alex","pairs":b.encounters()}));
        let state = sync(&token, json!({"name":"Alex","pairs":a.encounters()}));
        assert_eq!(state.people.len(), 1);
        assert!(state.people[0].id == other);
        let state = sync(
            &token,
            json!({"action":"add","target":other,"slot":state.people[0].slot}),
        );
        assert_eq!(state.contacts.len(), 1);
        sync(
            &token,
            json!({"action":"invite","room":room_id(&a.link),"link":a.link,"target":other}),
        );
        let state = sync(&second, json!({}));
        assert_eq!(state.contacts.len(), 0);
        let state = sync(&second, json!({"action":"accept","id":state.invites[0].id}));
        assert!(state.joined.as_deref() == Some(a.link.as_str()));
        let s = sync(
            &token,
            json!({"action":"room_create","title":"Тест","directory":true}),
        );
        let link = s.joined.unwrap();
        let other_room = sync(
            &second,
            json!({"action":"room_join","link":link,"directory":true}),
        );
        assert_eq!(other_room.rooms[0].owner, account_id);
        let x = Internet::open(Some(&link), "Alex", policy).unwrap();
        let y = Internet::open(Some(&link), "B", policy).unwrap();
        sync(&token, json!({"directory":true,"live":x.presence()}));
        let ys = sync(&second, json!({"directory":true,"live":y.presence()}));
        let xs = sync(&token, json!({"directory":true,"live":x.presence()}));
        assert_eq!(xs.rooms[0].count, 2);
        x.update_directory(&xs.rooms[0]);
        y.update_directory(&ys.rooms[0]);
        for _ in 0..180 {
            if x.status().path.is_some() && y.status().path.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(x.is_host() && !y.is_host());
        assert!(x.status().path.is_some() && y.status().path.is_some());
        let xs = sync(&token, json!({"directory":true,"live":null}));
        assert_eq!(xs.rooms[0].count, 1);
        drop(x);
        drop(y);
        stop.cancel();
        let mut alice = crate::chat::Chat::new(&account_id).unwrap();
        let mut bob = crate::chat::Chat::new(&other).unwrap();
        let exchange = |chat: &mut crate::chat::Chat, t: &str| {
            let packet = chat.wire();
            assert!(!packet.to_string().contains("Привет"));
            let state = sync(t, json!({"chat":packet}));
            assert_eq!(state.me, chat.me);
            assert!(state.chat.is_object());
            chat.merge(&state.chat);
        };
        assert!(alice.send(&other, "Alex", "Привет!"));
        exchange(&mut alice, &token);
        assert!(alice.pending());
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        exchange(&mut alice, &token);
        exchange(&mut bob, &second);
        assert_eq!(bob.lines.len(), 1);
        assert_eq!(bob.lines[0].text, "Привет!");
        assert!(bob.lines[0].unread);
        let stable = alice.lines[0].id.clone();
        assert!(bob.respond(&account_id, "Alex", "Ответ", &format!("-{stable}")));
        exchange(&mut bob, &second);
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        assert_eq!(alice.lines.len(), 2);
        assert!(!alice.lines[0].pending && !alice.lines[0].failed);
        assert_eq!(alice.lines[1].text, "Ответ");
        assert_eq!(alice.lines[1].reply, format!("+{stable}"));
        assert!(alice.act(&other, &stable, true, "edit", "Изменено"));
        for _ in 0..2 {
            exchange(&mut alice, &token);
        }
        exchange(&mut bob, &second);
        assert_eq!(bob.lines[0].text, "Изменено");
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        assert!(alice.act(&other, &stable, true, "delete", ""));
        for _ in 0..2 {
            exchange(&mut alice, &token);
        }
        exchange(&mut bob, &second);
        assert!(bob.lines[0].deleted && bob.lines[0].text.is_empty());
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        assert_eq!(alice.lines.len(), 1);
        let root = std::env::temp_dir().join(format!("zv-media-test-{}", std::process::id()));
        crate::photo::init(root.clone());
        let mut original = b"\x89PNG\r\n\x1a\n".to_vec();
        original.resize(crate::photo::MAX, 0x67);
        let photo = crate::photo::prepare(&original).unwrap();
        assert!(alice.attach(&other, "Alex", "Подпись", "", &photo));
        for _ in 0..2 {
            exchange(&mut alice, &token);
        }
        assert!(!alice.wire().to_string().contains(&photo));
        assert!(alice.wire()["packets"].as_array().unwrap().is_empty());
        assert!(alice.pending());
        crate::photo::remove(&photo);
        exchange(&mut bob, &second);
        assert_eq!(bob.lines.last().unwrap().text, "Подпись");
        assert_eq!(
            crate::photo::read(&bob.lines.last().unwrap().photo).unwrap(),
            original
        );
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        let photo_id = alice.lines.last().unwrap().id.clone();
        assert!(alice.act(&other, &photo_id, true, "delete", ""));
        for _ in 0..2 {
            exchange(&mut alice, &token);
        }
        exchange(&mut bob, &second);
        assert!(bob.lines.last().unwrap().deleted && bob.lines.last().unwrap().photo.is_empty());
        exchange(&mut bob, &second);
        exchange(&mut alice, &token);
        crate::photo::remove(&photo);
        let _ = std::fs::remove_dir(root.join("photos"));
        let _ = std::fs::remove_dir(root);
        sync(&second, json!({"action":"block","target":account_id}));
        assert!(alice.send(&other, "Alex", "Недоступно"));
        exchange(&mut alice, &token);
        assert!(alice.lines[1].failed);
        assert!(matches!(
            Request::Logout {
                token: token.clone()
            }
            .call(&base),
            Reply::SignedOut
        ));
        assert!(matches!(
            Request::Me { token }.call(&base),
            Reply::SignedOut
        ));
    }
}

#[derive(Clone)]
pub(super) struct Meeting {
    pub mine: String,
    pub other: String,
}
impl std::fmt::Debug for Meeting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Meeting")
    }
}
pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Person {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub slot: u32,
    #[serde(default)]
    pub blocked: u8,
    #[serde(default)]
    pub contact: u8,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Invitation {
    pub id: String,
    pub sender: String,
    pub name: String,
    pub ttl: u32,
}
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct SavedRoom {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub link: String,
    pub admin: u8,
    pub count: usize,
    pub members: Vec<RoomMember>,
}
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct RoomMember {
    pub id: String,
    pub name: String,
    pub admin: u8,
    pub key: String,
}
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Snapshot {
    #[serde(default)]
    pub avatars: BTreeMap<String, String>,
    #[serde(default)]
    pub more_avatars: bool,
    #[serde(default)]
    pub rooms: Vec<SavedRoom>,
    #[serde(default, rename = "liveError")]
    pub live_error: String,
    #[serde(default)]
    pub me: String,
    #[serde(default)]
    pub chat: serde_json::Value,
    #[serde(default)]
    pub name: String,
    pub contacts: Vec<Person>,
    pub invites: Vec<Invitation>,
    pub people: Vec<Person>,
    pub joined: Option<String>,
}
pub fn room_id(link: &str) -> String {
    use super::{B64, Digest, Engine, Sha256};
    B64.encode(Sha256::digest(link.as_bytes()))
}
impl super::Internet {
    pub fn encounters(&self) -> Vec<serde_json::Value> {
        self.participants()
            .into_iter()
            .filter_map(|p| {
                let m = p.state.meeting?;
                if !m.other.is_empty() && p.state.path.is_some() {
                    Some(serde_json::json!({"mine":m.mine,"other":m.other,"slot":p.id}))
                } else {
                    None
                }
            })
            .collect()
    }
}
