use super::*;
use crate::journal::Stage;
use relay::Credentials;
use session::{Event, Signal};
use tokio::time::{sleep, timeout};
use webrtc_ice::{
    agent::{Agent, agent_config::AgentConfig},
    candidate::{Candidate, CandidateType, candidate_base::unmarshal_candidate},
    mdns::MulticastDnsMode,
    network_type::NetworkType,
    url::Url,
};
use webrtc_util::Conn;

pub type Inbox = mpsc::Receiver<Signal>;
pub fn start(
    host: bool,
    policy: Policy,
    creds: Option<Credentials>,
    rx: Inbox,
    events: mpsc::Sender<Event>,
    stop: CancellationToken,
) {
    let path = if creds.is_some() {
        Path::Turn
    } else {
        Path::Direct
    };
    tokio::spawn(async move {
        let init = async {
            if creds.is_none() {
                sleep(policy.direct_delay).await;
            }
            agent(host, policy, creds).await
        };
        let result = tokio::select! {
            _=stop.cancelled()=>return,
            result=init=>result
        };
        if let Ok(agent) = result {
            tokio::select! {
                _=stop.cancelled()=>{},
                _=run(&agent,path,host,rx,events.clone())=>{}
            }
            let _ = agent.close().await;
        }
        let _ = events.send(Event::Down(path)).await;
    });
}

async fn agent(host: bool, policy: Policy, creds: Option<Credentials>) -> Fallible<Agent> {
    let mut config = AgentConfig {
        is_controlling: !host,
        multicast_dns_mode: MulticastDnsMode::Disabled,
        check_interval: Duration::from_millis(200),
        max_binding_requests: Some(120),
        failed_timeout: Some(Duration::from_secs(50)),
        relay_acceptance_min_wait: Some(Duration::ZERO),
        ..Default::default()
    };
    let relay = creds.is_some();
    if let Some(c) = creds {
        config.candidate_types = vec![CandidateType::Relay];
        config.network_types = vec![NetworkType::Udp4];
        for addr in [
            "turn:turn.cloudflare.com:3478?transport=udp",
            "turns:turn.cloudflare.com:443?transport=tcp",
        ] {
            if policy.tls_only && !addr.starts_with("turns:") {
                continue;
            }
            let mut url = Url::parse_url(addr)?;
            url.username = c.username.clone();
            url.password = c.credential.clone();
            config.urls.push(url);
        }
    } else {
        config.network_types = vec![NetworkType::Udp4, NetworkType::Udp6];
        config.candidate_types = vec![CandidateType::Host, CandidateType::ServerReflexive];
        for addr in [
            "stun:stun.cloudflare.com:3478",
            "stun:stun.l.google.com:19302",
        ] {
            if policy.test_ws.is_none() {
                config.urls.push(Url::parse_url(addr)?);
            }
        }
    }
    let agent = Agent::new(config).await?;
    if relay {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::CryptoProvider::get_default()
                .ok_or("provider")?
                .clone(),
        )
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        agent.set_turn_tls_config(Some(Arc::new(config)));
    }
    Ok(agent)
}
fn valid(c: &dyn Candidate, relay: bool) -> bool {
    let Ok(ip) = c.address().parse::<std::net::IpAddr>() else {
        return false;
    };
    let ip = ip.to_canonical();
    !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_unspecified()
        && !matches!(ip,std::net::IpAddr::V4(v) if v.is_broadcast()||v.is_link_local())
        && matches!(c.network_type(), NetworkType::Udp4 | NetworkType::Udp6)
        && c.port() >= 1024
        && c.component() == 1
        && if relay {
            c.candidate_type() == CandidateType::Relay
        } else {
            matches!(
                c.candidate_type(),
                CandidateType::Host | CandidateType::ServerReflexive
            )
        }
}
async fn run(
    agent: &Agent,
    path: Path,
    host: bool,
    mut rx: Inbox,
    events: mpsc::Sender<Event>,
) -> Fallible<()> {
    let relay = path == Path::Turn;
    let (user, password) = agent.get_local_user_credentials().await;
    events
        .send(Event::Local(Signal::Auth(
            u32::from(!relay),
            user,
            password,
        )))
        .await
        .map_err(|_| "closed")?;
    let tx = events.clone();
    agent.on_candidate(Box::new(move |c| {
        let tx = tx.clone();
        Box::pin(async move {
            if let Some(c) = c.filter(|c| valid(c.as_ref(), relay)) {
                let _ = tx
                    .send(Event::Local(Signal::Candidate(
                        u32::from(!relay),
                        c.marshal(),
                    )))
                    .await;
            }
        })
    }));
    let _ = events.send(Event::Stage(path, Stage::Gather)).await;
    agent.gather_candidates()?;
    let Some(Signal::Auth(_, u, p)) = rx.recv().await else {
        return Err("credentials".into());
    };
    if u.is_empty() || u.len() > 128 || p.is_empty() || p.len() > 256 {
        return Err("credentials".into());
    }
    let candidates = async {
        let mut count = 0;
        while let Some(msg) = rx.recv().await {
            if let Signal::Candidate(_, s) = msg
                && count < 48
                && s.len() < 512
                && s.is_ascii()
            {
                count += 1;
                if let Ok(candidate) = unmarshal_candidate(&s)
                    && valid(&candidate, relay)
                {
                    let c: Arc<dyn Candidate + Send + Sync> = Arc::new(candidate);
                    let _ = agent.add_remote_candidate(&c);
                }
            }
        }
    };
    let transfer = async {
        let _ = events.send(Event::Stage(path, Stage::Checks)).await;
        let (_keep, cancel) = mpsc::channel(1);
        let conn: Arc<dyn Conn + Send + Sync> = if host {
            agent.accept(cancel, u, p).await?
        } else {
            agent.dial(cancel, u, p).await?
        };
        let tls = agent
            .get_selected_candidate_pair()
            .is_some_and(|p| p.local.relay_protocol() == "tls");
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(12);
        events
            .send(Event::Up(path, tx, tls))
            .await
            .map_err(|_| "closed")?;
        let mut buf = [0; 1500];
        loop {
            tokio::select! {
                packet=rx.recv()=>{
                    let Some(packet)=packet else{break};
                    let stage=match timeout(Duration::from_secs(2),conn.send(&packet)).await {
                        Ok(Ok(_))=>continue,
                        Ok(Err(_))=>Stage::SendFailed,
                        Err(_)=>Stage::SendTimeout,
                    };
                    let _=events.send(Event::Stage(path,stage)).await;
                    break
                },
                result=conn.recv(&mut buf)=>match result{
                    Ok(n) if n>0=>{
                        if events.send(Event::Data(path,buf[..n].to_vec())).await.is_err(){break}
                    },
                    _=>{
                        let _=events.send(Event::Stage(path,Stage::ReceiveFailed)).await;
                        break
                    }
                }
            }
        }
        Ok(())
    };
    tokio::select! {_=candidates=>Ok(()),result=transfer=>result}
}
