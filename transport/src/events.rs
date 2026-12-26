//! Read-only invalidations. A sync after each upgrade covers events during a reconnect.
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest},
};
type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
pub(crate) struct Watch {
    ws: Socket,
    next: Instant,
}
impl Watch {
    pub(crate) async fn open(url: &str, headers: &[(&'static str, &str)]) -> Option<Self> {
        let mut req = url.into_client_request().ok()?;
        for &(name, val) in headers {
            req.headers_mut().insert(name, val.parse().ok()?);
        }
        let cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_frame_size(Some(256))
            .max_message_size(Some(256));
        let (ws, _) = timeout(
            Duration::from_secs(5),
            connect_async_with_config(req, Some(cfg), true),
        )
        .await
        .ok()?
        .ok()?;
        Some(Self {
            ws,
            next: Instant::now() + Duration::from_secs(45),
        })
    }
    pub(crate) async fn wait(&mut self, limit: Duration) -> Option<()> {
        let end = Instant::now() + limit;
        let mut ping = false;
        loop {
            match timeout_at(self.next.min(end), self.ws.next()).await {
                Ok(Some(Ok(Message::Text(t)))) if t == "sync" => return Some(()),
                Ok(Some(Ok(Message::Pong(_)))) => {
                    ping = false;
                    self.next = Instant::now() + Duration::from_secs(45);
                }
                Ok(Some(Ok(Message::Ping(_)))) => continue,
                Err(_) if Instant::now() >= end => return Some(()),
                Err(_) if !ping => {
                    timeout(
                        Duration::from_secs(4),
                        self.ws.send(Message::Ping(Default::default())),
                    )
                    .await
                    .ok()?
                    .ok()?;
                    ping = true;
                    self.next = Instant::now() + Duration::from_secs(10);
                }
                _ => return None,
            }
        }
    }
}
#[derive(Default)]
struct State {
    online: AtomicBool,
    changed: AtomicBool,
}
struct Subscription {
    token: String,
    key: String,
    flags: Arc<State>,
    stop: CancellationToken,
}
static LIVE: Mutex<Option<Subscription>> = Mutex::new(None);
impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.cancel()
    }
}
pub fn stop() {
    LIVE.lock().unwrap().take();
}
pub fn start(token: &str, key: &str) {
    if !account::enabled() || token.len() != 64 {
        return;
    }
    let mut slot = LIVE.lock().unwrap();
    if slot
        .as_ref()
        .is_some_and(|s| s.token == token && s.key == key)
    {
        return;
    }
    let flags = Arc::new(State::default());
    let stop = CancellationToken::new();
    *slot = Some(Subscription {
        token: token.to_owned(),
        key: key.to_owned(),
        flags: flags.clone(),
        stop: stop.clone(),
    });
    let auth = format!("Bearer {token}");
    let key = key.to_owned();
    let _=std::thread::Builder::new().name("zv-events".into()).spawn(move||{
        #[allow(deprecated)]
        let _=rustls::crypto::ring::default_provider().install_default();
        let Ok(rt)=tokio::runtime::Builder::new_current_thread().enable_all().build()else{return};
        rt.block_on(async{
            tokio::select!{
                _=stop.cancelled()=>{},
                _=async{
                    let mut delay=2;
                    let url=account::HOST.replacen("https://","wss://",1)+"/v1/events";
                    loop{
                        if let Some(mut ws)=Watch::open(&url,&[("authorization",&auth),("x-zv-key",&key)]).await{
                            let started=Instant::now();
                            flags.online.store(true,Ordering::Release);
                            flags.changed.store(true,Ordering::Release);
                            while ws.wait(Duration::from_secs(900)).await.is_some(){flags.changed.store(true,Ordering::Release);}
                            flags.online.store(false,Ordering::Release);
                            flags.changed.store(true,Ordering::Release);
                            if started.elapsed()>Duration::from_secs(30){delay=2;}
                        }
                        tokio::time::sleep(Duration::from_secs(delay)).await;
                        delay=(delay*2).min(120);
                    }
                }=>{}
            }
        })
    });
}
pub(super) fn invalidate() {
    if let Some(s) = LIVE.lock().unwrap().as_ref() {
        s.flags.changed.store(true, Ordering::Release);
    }
}
pub fn changed() -> bool {
    LIVE.lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.flags.changed.swap(false, Ordering::AcqRel))
}
pub fn online() -> bool {
    LIVE.lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.flags.online.load(Ordering::Acquire))
}
pub fn interval(recent: bool, busy: bool, connected: bool) -> u64 {
    if recent {
        2
    } else if busy {
        10
    } else if connected {
        900
    } else {
        12
    }
}
#[test]
fn idle_budget() {
    assert_eq!(3600 / interval(false, false, true), 4);
    assert!(interval(false, false, false) < 18);
    assert!(interval(false, true, true) < 17);
    assert_eq!(interval(true, false, true), 2);
}
