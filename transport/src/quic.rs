//! An ephemeral Iroh endpoint shared by the room. No public address
//! publishing. Only direct IP paths carry application datagrams.
use super::*;
use iroh::{EndpointAddr, RelayMode, endpoint::Connection};
use session::{Event, Signal};
use tokio::{
    sync::broadcast,
    time::{sleep, timeout},
};
const ALPN: &[u8] = b"zvonilka/voice/1";
#[derive(Clone)]
pub(super) struct Hub {
    ep: watch::Receiver<Option<iroh::Endpoint>>,
    incoming: broadcast::Sender<Connection>,
    relay: bool,
}
impl Hub {
    pub fn new(policy: Policy, stop: CancellationToken) -> Self {
        let (ready, ep) = watch::channel(None);
        let (incoming, _) = broadcast::channel(16);
        let relay = policy.test_ws.is_none() && policy.mode != Mode::DirectOnly;
        let hub = Self {
            ep,
            incoming: incoming.clone(),
            relay,
        };
        if policy.quic {
            tokio::spawn(async move {
                let mode = if relay {
                    RelayMode::Default
                } else {
                    RelayMode::Disabled
                };
                let Ok(ep) = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
                    .alpns(vec![ALPN.to_vec()])
                    .relay_mode(mode)
                    .bind()
                    .await
                else {
                    return;
                };
                ready.send_replace(Some(ep.clone()));
                let limit = Arc::new(tokio::sync::Semaphore::new(16));
                loop {
                    tokio::select! {
                        _=stop.cancelled()=>break,
                        next=ep.accept()=>{
                            let Some(c)=next else{break};
                            let Ok(slot)=limit.clone().try_acquire_owned()else{c.refuse();continue};
                            let tx=incoming.clone();
                            tokio::spawn(async move{
                                let _slot=slot;
                                if let Ok(Ok(conn))=timeout(Duration::from_secs(8),async{c.await}).await{let _=tx.send(conn);}
                            });
                        }
                    }
                }
                ep.close().await;
            });
        }
        hub
    }
    pub fn changed(&self) {
        if let Some(ep) = self.ep.borrow().clone() {
            tokio::spawn(async move {
                ep.network_change().await;
            });
        }
    }
    pub fn advert(&self) -> Option<Signal> {
        let a = self.ep.borrow().as_ref()?.addr();
        let ips = a
            .ip_addrs()
            .filter(|a| valid(a))
            .take(10)
            .copied()
            .collect();
        Some(Signal::Quic(
            B64.encode(a.id.as_bytes()),
            ips,
            a.relay_urls().next().map(ToString::to_string),
        ))
    }
    pub fn start(
        &self,
        host: bool,
        events: mpsc::Sender<Event>,
        stop: CancellationToken,
    ) -> watch::Sender<Option<EndpointAddr>> {
        let (tx, mut rx) = watch::channel(None::<EndpointAddr>);
        let mut incoming = self.incoming.subscribe();
        let mut ready = self.ep.clone();
        let work = async move {
            let Ok(ep) = ready
                .wait_for(Option::is_some)
                .await
                .map(|p| p.clone().unwrap())
            else {
                return;
            };
            loop {
                let Ok(addr) = rx
                    .wait_for(Option::is_some)
                    .await
                    .map(|a| a.clone().unwrap())
                else {
                    return;
                };
                if addr.id == ep.id() {
                    return;
                }
                let conn = if host {
                    match incoming.recv().await {
                        Ok(c) if c.remote_id() == addr.id => c,
                        _ => continue,
                    }
                } else {
                    match timeout(Duration::from_secs(10), ep.connect(addr, ALPN)).await {
                        Ok(Ok(c)) => c,
                        _ => {
                            sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                    }
                };
                pump(conn, &events).await;
                let _ = events.send(Event::Down(Path::Iroh)).await;
                sleep(Duration::from_millis(650)).await;
            }
        };
        tokio::spawn(async move {
            tokio::select! {_=stop.cancelled()=>{},_=work=>{}}
        });
        tx
    }
    pub fn address(
        &self,
        key: String,
        ips: Vec<std::net::SocketAddr>,
        relay: Option<String>,
    ) -> Option<EndpointAddr> {
        let id = iroh::EndpointId::from_bytes(&B64.decode(key).ok()?.try_into().ok()?).ok()?;
        let mut addr = EndpointAddr::new(id);
        for ip in ips.into_iter().filter(valid).take(10) {
            addr = addr.with_ip_addr(ip);
        }
        if self.relay
            && let Some(url) = relay.and_then(|s| s.parse().ok())
            && iroh::defaults::prod::default_relay_map().contains(&url)
        {
            addr = addr.with_relay_url(url);
        }
        Some(addr)
    }
}
fn valid(a: &std::net::SocketAddr) -> bool {
    let ip = a.ip().to_canonical();
    a.port() >= 1024
        && !ip.is_multicast()
        && !ip.is_unspecified()
        && !ip.is_loopback()
        && match ip {
            std::net::IpAddr::V4(v) => !v.is_broadcast() && !v.is_link_local(),
            std::net::IpAddr::V6(v) => !v.is_unicast_link_local(),
        }
}
fn direct(c: &Connection) -> bool {
    c.paths().iter().any(|p| p.is_selected() && p.is_ip())
}
async fn pump(c: Connection, events: &mpsc::Sender<Event>) {
    let mut timer = tokio::time::interval(Duration::from_millis(100));
    let mut up = false;
    let (_, mut rx) = mpsc::channel::<Vec<u8>>(16);
    loop {
        tokio::select! {
            _=timer.tick()=>{
                if direct(&c)!=up{
                    up=!up;
                    let event=if up{
                        let tx; (tx,rx)=mpsc::channel(16);
                        Event::Up(Path::Iroh,tx.clone(),false)
                    }else{Event::Down(Path::Iroh)};
                    if events.send(event).await.is_err(){break}
                }
            },
            b=c.read_datagram()=>match b{
                Ok(data)if data.len()<=1150&&direct(&c)=>{
                    if events.send(Event::Data(Path::Iroh,data.to_vec())).await.is_err(){break}
                }
                Err(_)=>break,_=>{}
            },
            Some(v)=rx.recv(),if up=>{if direct(&c)&&c.send_datagram(v.into()).is_err(){break}}
        }
    }
}
