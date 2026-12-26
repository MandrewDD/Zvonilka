//! HTTPS rendezvous is only for handshake and encrypted control packets.
//! The voice path stays ICE (direct or relay). No polling per voice frame.
use super::*;
use serde_json::{Value, json};
use session::Event;
use tokio::time::{Instant, sleep, timeout};
use zvonilka_core::Channel;
const URL: &str = "https://zvonilka-https.moseenkowam.workers.dev/v1/signal";

pub struct Http {
    client: reqwest::Client,
    key: String,
    id: String,
    host: bool,
}
type Pair = (Http, Peer, Channel);

impl Http {
    fn new(e: &Endpoint) -> Fallible<Self> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| "random")?;
        let key = B64.encode(
            Sha256::new()
                .chain_update(b"zvonilka/https/1")
                .chain_update(e.id)
                .chain_update(e.owner)
                .finalize(),
        );
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .pool_idle_timeout(Duration::from_secs(24))
            .build()?;
        Ok(Self {
            client,
            key,
            id: B64.encode(id),
            host: e.host,
        })
    }

    fn pair_key(&self) -> String {
        B64.encode(
            Sha256::new()
                .chain_update(b"zvonilka/queue/1")
                .chain_update(&self.key)
                .chain_update(&self.id)
                .finalize(),
        )
    }

    async fn post(&self, body: &Value) -> Fallible<Value> {
        let res = self
            .client
            .post(URL)
            .header("X-Zv-Room", &self.key)
            .json(body)
            .send()
            .await?
            .error_for_status()?;
        Ok(res.json().await?)
    }
    async fn retry(&self, body: Value) -> Fallible<Value> {
        for delay in [0, 300, 900] {
            sleep(Duration::from_millis(delay)).await;
            if let Ok(v) = self.post(&body).await {
                return Ok(v);
            }
        }
        Err("https request".into())
    }

    pub async fn host(e: &Endpoint, status: &watch::Sender<Status>) -> Fallible<Pair> {
        let mut http = Self::new(e)?;
        let mut watch = None;
        let mut retry_at = Instant::now();
        let url = URL
            .replace("https://", "wss://")
            .replace("/signal", "/watch");
        loop {
            let res = http.post(&json!({"op":"poll"})).await;
            status.send_if_modified(|s| {
                let changed = s.waiting_http != res.is_ok();
                s.waiting_http = res.is_ok();
                if !s.waiting_http && s.signal == "HTTPS" {
                    s.signal = "";
                    s.reason = "Нет связи. Повторяем…";
                }
                changed
            });
            let poll_failed = res.is_err();
            if let Ok(v) = res {
                status.send_if_modified(|s| {
                    if s.signal.is_empty() {
                        s.signal = "HTTPS";
                        s.reason = "Ждём собеседника";
                        true
                    } else {
                        false
                    }
                });
                if let (Some(id), Some(data)) = (v["id"].as_str(), v["data"].as_str()) {
                    http.id = id.to_owned();
                    let raw = B64.decode(data)?;
                    if raw.len() != 80 {
                        return Err("offer".into());
                    }
                    let peer = raw[..32].try_into()?;
                    let (channel, response) = e.key.accept(e.id, peer, &raw[32..])?;
                    status.send_modify(|s| {
                        s.signal = "HTTPS";
                        s.reason = "Согласование по HTTPS…";
                    });
                    // A subsequent join may replace the room offer. Move both queues
                    // to the pair mailbox before publishing the reply.
                    let answer = json!({"op":"answer","id":http.id,"data":B64.encode(response)});
                    let private = http.pair_key();
                    let common = std::mem::replace(&mut http.key, private.clone());
                    http.retry(json!({"op":"offer","id":http.id,"data":data}))
                        .await?;
                    http.retry(answer.clone()).await?;
                    http.key = common;
                    http.retry(answer).await?;
                    http.key = private;
                    return Ok((http, peer, channel));
                }
            }
            // The HTTPS-only guest still posts an offer. Subscribe first, then
            // recheck the mailbox once to cover the upgrade race.
            if poll_failed {
                sleep(Duration::from_secs(2)).await;
                continue;
            }
            if watch.is_none() && Instant::now() >= retry_at {
                watch = events::Watch::open(&url, &[("x-zv-room", &http.key)]).await;
                retry_at = Instant::now() + Duration::from_secs(120);
                if watch.is_some() {
                    continue;
                }
            }
            if let Some(ws) = watch.as_mut() {
                if ws.wait(Duration::from_secs(600)).await.is_none() {
                    watch = None;
                }
            } else {
                sleep(Duration::from_secs(4)).await;
            }
        }
    }

    pub async fn guest(e: &Endpoint, status: &watch::Sender<Status>) -> Fallible<Pair> {
        status.send_modify(|s| {
            s.signal = "HTTPS";
            s.reason = "Пробуем через HTTPS…";
        });
        let mut http = Self::new(e)?;
        let (handshake, hello) = e.key.initiate(e.id, e.owner)?;
        let offer = B64.encode([&e.key.public()[..], &hello].concat());
        timeout(Duration::from_secs(19), async {
            http.retry(json!({"op":"offer","id":http.id,"data":offer}))
                .await?;
            loop {
                sleep(Duration::from_millis(450)).await;
                let result = http.retry(json!({"op":"read","id":http.id})).await?;
                if let Some(answer) = result["data"].as_str() {
                    let ch = handshake.finish(&B64.decode(answer)?)?;
                    http.key = http.pair_key();
                    return Ok((http, e.owner, ch));
                }
            }
        })
        .await?
    }

    pub async fn pump(self, mut rx: mpsc::Receiver<Vec<u8>>, events: mpsc::Sender<Event>) {
        let (mut seq, mut ack) = (0u64, 0u64);
        let mut quiet = Instant::now();
        let mut delay = 0;
        loop {
            let mut batch = Vec::new();
            tokio::select! {
                _=sleep(Duration::from_millis(delay))=>{},
                packet=rx.recv()=>if let Some(p)=packet{batch.push(p)}else{break}
            }
            if !batch.is_empty() {
                sleep(Duration::from_millis(25)).await;
            }
            while batch.len() < 16 {
                match rx.try_recv() {
                    Ok(p) => batch.push(p),
                    Err(_) => break,
                }
            }
            if batch.iter().any(|p| !p.starts_with(&[23, 3])) {
                break;
            }
            let frames: Vec<_> = batch.iter().map(|b| B64.encode(b)).collect();
            let msg = json!({"op":"sync","host":self.host,"id":self.id,"seq":seq,"ack":ack,"frames":frames});
            let Ok(v) = self.retry(msg).await else { break };
            let Some(incoming) = v["frames"].as_array() else {
                break;
            };
            if !batch.is_empty() || !incoming.is_empty() {
                quiet = Instant::now();
            }
            seq += batch.len() as u64;
            for encoded in incoming {
                let Ok(packet) = B64.decode(encoded.as_str().unwrap_or("")) else {
                    return;
                };
                if !packet.starts_with(&[23, 3]) {
                    return;
                }
                if events
                    .send(Event::Data(Path::WebSocket, packet))
                    .await
                    .is_err()
                {
                    return;
                }
                ack += 1;
            }
            delay = if incoming.len() == 16 {
                0
            } else if quiet.elapsed().as_secs() < 4 {
                230
            } else if quiet.elapsed().as_secs() < 12 {
                900
            } else {
                10000
            };
        }
        let _ = events.send(Event::Down(Path::WebSocket)).await;
    }
}
