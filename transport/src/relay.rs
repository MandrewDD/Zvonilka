use super::*;
use futures_util::{SinkExt, StreamExt};
use session::{Event, Signal};
use tokio::time::timeout;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use zvonilka_core::Channel;

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

async fn hello(s: &mut Socket, len: usize) -> Fallible<Vec<u8>> {
    match s.next().await.ok_or("closed")?? {
        Message::Binary(b) if b.len() == len + 1 && b[0] == 22 => Ok(b[1..].to_vec()),
        _ => Err("invalid handshake".into()),
    }
}

pub enum Link {
    Socket(Socket),
    Https(https::Http),
}
impl Link {
    pub async fn pump(self, rx: mpsc::Receiver<Vec<u8>>, events: mpsc::Sender<Event>) {
        match self {
            Self::Socket(s) => pump(s, rx, events).await,
            Self::Https(h) => h.pump(rx, events).await,
        }
    }
}

pub async fn pair(
    e: &Endpoint,
    status: &watch::Sender<Status>,
    prefer_http: bool,
) -> Fallible<(Link, Peer, Channel)> {
    let ws = async {
        let (s, p, c) = websocket(e, status).await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((Link::Socket(s), p, c))
    };
    if e.policy.test_ws.is_some() {
        return ws.await;
    }
    if e.host {
        // A phone unable to upgrade to WebSocket can still reach a waiting host.
        // Continue listening on both paths, even after a failed WS handshake.
        let listener = async {
            let mut attempt = 0;
            loop {
                if let Ok((s, p, c)) = websocket(e, status).await {
                    return Ok((Link::Socket(s), p, c));
                }
                failed_ws(status);
                attempt = (attempt + 1).min(4);
                tokio::time::sleep(Duration::from_millis(900 * attempt)).await;
            }
        };
        tokio::select! {
            result=listener=>result,
            result=https::Http::host(e,status)=>{
                let (h,p,c)=result?;Ok((Link::Https(h),p,c))
            }
        }
    } else {
        if !prefer_http {
            if let Ok(Ok(connected)) = timeout(Duration::from_secs(4), ws).await {
                return Ok(connected);
            }
            failed_ws(status);
        }
        let (h, p, c) = https::Http::guest(e, status).await?;
        Ok((Link::Https(h), p, c))
    }
}
fn failed_ws(status: &watch::Sender<Status>) {
    status.send_modify(|s| {
        s.last_error = if s.reason == "Устанавливаем связь…" {
            "WebSocket · обмен ключами"
        } else {
            "WebSocket · ожидание или подключение"
        };
        if s.waiting_http {
            s.signal = "HTTPS";
            s.reason = "Ждём собеседника";
        } else {
            s.reason = "Нет связи. Повторяем…";
            s.signal = "";
        }
        s.retries += 1;
    });
}
async fn websocket(
    e: &Endpoint,
    status: &watch::Sender<Status>,
) -> Fallible<(Socket, Peer, Channel)> {
    #[cfg(test)]
    if e.policy.block_ws {
        return Err("simulated connection failure".into());
    }
    let role = if e.host { "host" } else { "guest" };
    let url = if let Some(addr) = e.policy.test_ws {
        format!("ws://{addr}/v1/{role}")
    } else {
        format!("wss://zvonilka-groups.moseenkowam.workers.dev/v1/{role}")
    };
    let mut req = url.into_client_request()?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", e.room.parse()?);
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(1472))
        .max_frame_size(Some(1472));
    let (mut s, res) = timeout(
        Duration::from_secs(8),
        connect_async_with_config(req, Some(cfg), true),
    )
    .await??;
    if res
        .headers()
        .get("Sec-WebSocket-Protocol")
        .map(|h| h.as_bytes())
        != Some(e.room.as_bytes())
    {
        return Err("protocol".into());
    }
    status.send_modify(|s| s.signal = "WebSocket");
    if e.host {
        status.send_modify(|s| s.reason = "Ждём собеседника");
    }
    loop {
        match timeout(Duration::from_secs(if e.host { 18 } else { 7 }), s.next()).await {
            Ok(Some(Ok(Message::Text(t)))) if t == "ready" => break,
            Err(_) if e.host => {
                timeout(Duration::from_secs(3), s.send(Message::Text("ping".into()))).await??;
                match timeout(Duration::from_secs(5), s.next()).await? {
                    Some(Ok(Message::Text(t))) if t == "ready" => break,
                    Some(Ok(Message::Text(t))) if t == "pong" => continue,
                    _ => return Err("waiting".into()),
                }
            }
            _ => return Err("pairing".into()),
        }
    }
    status.send_modify(|s| s.reason = "Устанавливаем связь…");
    #[cfg(test)]
    if e.policy.break_hello {
        return Err("simulated handshake failure".into());
    }
    timeout(Duration::from_secs(6), async {
        if e.host {
            let msg = hello(&mut s, 80).await?;
            let peer = msg[..32].try_into()?;
            let (ch, reply) = e.key.accept(e.id, peer, &msg[32..])?;
            s.send(Message::Binary([&[22][..], &reply].concat().into()))
                .await?;
            Ok((s, peer, ch))
        } else {
            let (h, first) = e.key.initiate(e.id, e.owner)?;
            s.send(Message::Binary(
                [&[22][..], &e.key.public(), &first].concat().into(),
            ))
            .await?;
            let ch = h.finish(&hello(&mut s, 48).await?)?;
            Ok((s, e.owner, ch))
        }
    })
    .await?
}
pub async fn pump(
    mut socket: Socket,
    mut rx: mpsc::Receiver<Vec<u8>>,
    events: mpsc::Sender<Event>,
) {
    loop {
        tokio::select! {
            packet=rx.recv()=>if let Some(p)=packet{
                if !matches!(timeout(Duration::from_secs(2),socket.send(Message::Binary(p.into()))).await,Ok(Ok(()))){break}
            }else{break},
            item=socket.next()=>match item{
                Some(Ok(Message::Binary(b)))=>if events.send(Event::Data(Path::WebSocket,b.to_vec())).await.is_err(){break},
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>{},
                _=>break,
            }
        }
    }
    let _ = events.send(Event::Down(Path::WebSocket)).await;
}

pub fn pass(e: &Endpoint) -> Option<String> {
    if e.policy.mode != Mode::Auto || e.policy.no_turn || (e.host && e.policy.guest_only_pass) {
        return None;
    }
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let p = std::fs::read_to_string(dir.join("Zvonilka/turn-pilot-pass")).ok()?;
    let p = p.trim();
    (p.len() == 64 && p.bytes().all(|c| c.is_ascii_hexdigit())).then(|| p.to_owned())
}

#[derive(Clone, serde::Deserialize)]
pub struct Credentials {
    pub username: String,
    pub credential: String,
    ticket: Option<String>,
}
pub fn request(room: String, token: String, events: mpsc::Sender<Event>, stop: CancellationToken) {
    tokio::spawn(async move {
        let fetch = async {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()?;
            client
                .post("https://zvonilka-turn-pilot.moseenkowam.workers.dev/v1/ice")
                .bearer_auth(token)
                .header("X-Turn-Room", room)
                .send()
                .await?
                .error_for_status()?
                .json::<Credentials>()
                .await
        };
        tokio::select! {
            _=stop.cancelled()=>{},
            result=fetch=> {
                let error=result.as_ref().err().map(journal::AccessError::from);
                let mut creds=result.ok();
                if let Some(ticket)=creds.as_mut().and_then(|c|c.ticket.take()){
                    let _=events.send(Event::Local(Signal::Ticket(ticket))).await;
                }
                let _=events.send(Event::Credentials(creds,error)).await;
            }
        }
    });
}
