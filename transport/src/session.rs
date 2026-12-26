use super::*;
use crate::journal::Stage;
use crate::recovery::Recovery;
use std::time::Instant;
use tokio::time::{MissedTickBehavior, interval, sleep};
use zvonilka_core::{Channel, MAX_PACKET};

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Signal {
    Diag(journal::Message),
    Limits(Mode),
    Info(String, bool),
    Auth(u32, String, String),
    Candidate(u32, String),
    Ticket(String),
    IceAck(u32, u8),
    Ping(u64, bool),
    Pong(u64, bool),
    Bye,
}
pub enum Event {
    Stage(Path, Stage),
    Local(Signal),
    Up(Path, mpsc::Sender<Vec<u8>>, bool),
    Data(Path, Vec<u8>),
    Credentials(Option<relay::Credentials>, Option<journal::AccessError>),
    Down(Path),
}
const PATHS: [Path; 3] = [Path::Direct, Path::Turn, Path::WebSocket];
const TURN: usize = 1;
const WS: usize = 2;
const TTL: Duration = Duration::from_secs(3);
#[derive(Default)]
struct Lane {
    rtt: Option<u32>,
    tx: Option<mpsc::Sender<Vec<u8>>>,
    last: Option<Instant>,
    pending: std::collections::VecDeque<(u64, Instant)>,
    ok: Option<Instant>,
}
impl Lane {
    fn send(&self, kind: u8, data: &[u8]) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.try_send([&[23, kind][..], data].concat()).is_ok())
    }
    fn control(&self, ch: &mut Channel, s: &Signal) -> bool {
        if self.tx.is_some()
            && let Ok(json) = serde_json::to_vec(s)
            && let Ok(data) = ch.seal_probe(&json)
        {
            return self.send(3, &data);
        }
        false
    }
    fn probe(&mut self, ch: &mut Channel, muted: bool, changed: bool, standby: bool) {
        if self.tx.is_none() {
            return;
        }
        let delay = if standby {
            12000
        } else if self.ok.is_some_and(|t| t.elapsed() < TTL) {
            900
        } else {
            250
        };
        if !changed
            && self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(delay))
        {
            return;
        }
        let mut buf = [0; 8];
        if getrandom::fill(&mut buf).is_err() {
            return;
        }
        let id = u64::from_le_bytes(buf);
        let now = Instant::now();
        self.last = Some(now);
        if self.pending.len() >= 16 {
            self.pending.pop_front();
        }
        self.pending.push_back((id, now));
        self.control(ch, &Signal::Ping(id, muted));
    }
    fn answered(&mut self, id: u64) -> bool {
        let Some(i) = self.pending.iter().position(|(n, _)| *n == id) else {
            return false;
        };
        let (_, sent) = self.pending.remove(i).unwrap();
        if sent.elapsed() >= TTL {
            return false;
        }
        self.rtt = Some(sent.elapsed().as_millis() as u32);
        self.ok = Some(Instant::now());
        true
    }
}
// Separate inbox per ICE generation. Late events from a retired agent
// must never invalidate the new pair or a working TURN/WebSocket route.
struct Direct {
    recovery: Recovery,
    stop: CancellationToken,
    input: mpsc::Sender<Signal>,
    output: mpsc::Receiver<Event>,
}
impl Direct {
    fn new(e: &Endpoint, number: u32, parent: &CancellationToken) -> Self {
        let (input, rx) = mpsc::channel(64);
        let (tx, output) = mpsc::channel(128);
        let stop = parent.child_token();
        let mut policy = e.policy;
        if number > 1 {
            policy.direct_delay = Duration::ZERO;
        }
        if !policy.no_direct {
            ice::start(e.host, policy, None, rx, tx, stop.clone());
        }
        Self {
            input,
            output,
            recovery: Recovery::new(number),
            stop,
        }
    }
    fn restart(
        &mut self,
        e: &Endpoint,
        n: u32,
        parent: &CancellationToken,
        stats: &mut Status,
        source: &'static str,
    ) {
        *self = Self::new(e, n, parent);
        stats.stages[0] = Stage::Init;
        stats.candidates = [0; 2];
        stats.reflexive = [0; 2];
        stats.confirmed_candidates = 0;
        stats.rounds = n;
        stats.round_source = source;
        stats.direct = "повтор проверки";
    }

    async fn next(&mut self, inbox: &mut mpsc::Receiver<Event>) -> Option<Event> {
        tokio::select! {
            event=inbox.recv()=>event,
            Some(event)=self.output.recv()=>Some(event)
        }
    }
}
impl Drop for Direct {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Context {
    async fn pair(&self, prefer_http: bool) -> Fallible<(relay::Link, Peer, Channel)> {
        let mut statuses = self.status.subscribe();
        let pairing = relay::pair(&self.local, &self.status, prefer_http);
        tokio::pin!(pairing);
        loop {
            self.journal.record(
                &statuses.borrow_and_update(),
                self.audio.muted.load(Ordering::Relaxed),
            );
            tokio::select! {
                result=&mut pairing=>return result,
                _=statuses.changed()=>{}
            }
        }
    }
    pub async fn run(&mut self) {
        let mut failures = 0u32;
        let mut prefer_http = false;
        while !self.stop.is_cancelled() {
            let (socket, remote, ch) = tokio::select! {
                _=self.stop.cancelled()=>return,
                result=self.pair(prefer_http)=>match result{
                    Err(_)=>{
                        failures+=1;
                        prefer_http=false;
                        self.status.send_modify(|s|s.last_error="HTTPS · обмен ключами");
                        if !self.local.host&&failures>=5{break}
                        self.retry(failures).await;
                        continue
                    },
                    Ok(pair)=>pair,
                }
            };
            self.journal.bind(remote);
            let http = matches!(&socket, relay::Link::Https(_));
            self.status.send_modify(|s| {
                s.signal = if http { "HTTPS" } else { "WebSocket" };
                s.reason = "Проверяем маршруты…";
            });
            let (tx, rx) = mpsc::channel(64);
            let (events, inbox) = mpsc::channel(128);
            let stop = CancellationToken::new();
            let worker = tokio::spawn(socket.pump(rx, events.clone()));
            let start = Instant::now();
            let bye = self
                .exchange(remote, ch, tx, events, inbox, stop.clone())
                .await;
            self.journal.record(
                &self.status.borrow(),
                self.audio.muted.load(Ordering::Relaxed),
            );
            stop.cancel();
            worker.abort();
            prefer_http = !http && !bye && self.status.borrow().path.is_none();
            if bye && !self.local.host {
                break;
            }
            if bye
                || (start.elapsed() > Duration::from_secs(20) && self.status.borrow().received > 0)
            {
                failures = 0
            } else {
                failures += 1;
            }
            if !self.local.host && failures >= 5 {
                break;
            }
            self.retry(failures).await;
        }
        self.status.send_modify(|s| {
            s.path = None;
            s.remote = None;
            s.ended = true;
            s.reason = "Комната закрыта или недоступна";
        });
        self.journal.record(&self.status.borrow(), true);
    }
    async fn retry(&self, failures: u32) {
        self.audio.muted.store(true, Ordering::Relaxed);
        self.status.send_modify(|s| {
            *s = Status {
                mode: self.local.policy.mode,
                last_error: s.last_error,
                retries: s.retries + u32::from(failures > 0),
                reason: if failures > 0 {
                    "Нет связи. Повторяем…"
                } else {
                    "Ждём собеседника"
                },
                ..Default::default()
            }
        });
        tokio::select! {_=self.stop.cancelled()=>{},_=sleep(Duration::from_millis(500*failures.min(6) as u64))=>{}}
    }
    async fn exchange(
        &mut self,
        remote: Peer,
        mut ch: Channel,
        ws: mpsc::Sender<Vec<u8>>,
        events: mpsc::Sender<Event>,
        mut inbox: mpsc::Receiver<Event>,
        stop: CancellationToken,
    ) -> bool {
        let e = &self.local;
        let me = e.key.public();
        let mut call = Call::from_owner(e.owner, e.id);
        let Ok(mut codec) = media::Codec::new() else {
            return false;
        };
        if !call.admit(if e.host { remote } else { me }) {
            return false;
        }
        let mut lanes: [Lane; 3] = Default::default();
        lanes[WS].tx = Some(ws);
        // WS preserves ordering. Agree on the stricter mode before advertising
        // access or requesting any credentials. 0.6.0 ignores unknown signals.
        let mut mode = e.policy.mode;
        if mode != Mode::Auto {
            lanes[WS].control(&mut ch, &Signal::Limits(mode));
        }
        let mut pass = relay::pass(e);
        lanes[WS].control(&mut ch, &Signal::Info(e.name.clone(), pass.is_some()));
        let mut direct = Direct::new(e, 1, &stop);
        let (turn, trx) = mpsc::channel(64);
        let mut turn_rx = Some(trx);
        let mut stats = self.status.borrow().clone();
        let http = stats.signal == "HTTPS";
        if !e.policy.no_direct {
            stats.stages[0] = Stage::Init;
        }
        stats.direct = "проверка";
        stats.round_source = "вход";
        stats.mode = mode;
        stats.turn = if mode == Mode::Auto {
            "ожидание"
        } else {
            "отключён"
        };
        let mut peer_pass = None;
        let mut requested = false;
        let start = Instant::now();
        let mut live = start;
        let mut timer = interval(Duration::from_millis(50));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut muted = true;
        let mut buffer = [0; MAX_PACKET];
        while self.mic.try_recv().is_ok() {}
        loop {
            tokio::select! {
                _=self.stop.cancelled()=>{
                    for lane in &lanes{lane.control(&mut ch,&Signal::Bye);}
                    sleep(Duration::from_millis(80)).await;
                    return true
                },
                _=timer.tick()=>{
                    let m=self.audio.muted.load(Ordering::Relaxed);
                    for (i,lane) in lanes.iter_mut().enumerate(){
                        while lane.pending.front().is_some_and(|(_,t)| t.elapsed()>=TTL){
                            lane.pending.pop_front();
                            stats.metrics.timeouts[i]+=1;
                            lane.rtt=None;
                        }
                        stats.metrics.rtt_ms[i]=lane.rtt;
                        if i==WS&&http{continue}
                        let standby=stats.path.is_some_and(|p|p<PATHS[i]);
                        lane.probe(&mut ch,m,muted!=m,standby);
                    }
                    muted=m;
                    let now=Instant::now();
                    #[cfg(test)]
                    if e.policy.lose_direct && direct.recovery.number==1 &&
                        stats.path==Some(Path::Direct) && stats.received>=60 {
                        direct.stop.cancel();
                        lanes[0]=Lane::default();
                        call.lost(me,remote,Path::Direct);
                    }
                    let previous=stats.path;
                    stats.path=call.route(me,remote,now);
                    if previous==Some(Path::Direct) && stats.path!=previous {
                        stats.direct_losses+=1;
                        if stats.direct=="доступно" {stats.direct="потерян ответ";}
                    }
                    // Both endpoints can initiate a new round. A working relay
                    // carries encrypted ICE signalling even if HTTPS is idle.
                    let turn_ok=mode==Mode::Auto && lanes[TURN].tx.is_some() &&
                        lanes[TURN].ok.is_some_and(|t|t.elapsed()<TTL);
                    let ws_ok=lanes[WS].tx.as_ref().is_some_and(|tx|!tx.is_closed());
                    if stats.path==Some(Path::Direct) {
                        direct.recovery.confirmed(now);
                    } else if !e.policy.no_direct && (turn_ok||ws_ok) &&
                        direct.recovery.due(now,e.policy.retry_after) {
                        let n=direct.recovery.number.saturating_add(1);
                        direct.restart(e,n,&stop,&mut stats,"локально");
                        lanes[0]=Lane::default();
                        call.lost(me,remote,Path::Direct);
                    }
                    stats.rounds=direct.recovery.number;
                    let via_turn=turn_ok && (http || !ws_ok || stats.path==Some(Path::Turn));
                    let control=&lanes[if via_turn {TURN} else {WS}];
                    #[cfg(test)]
                    let skip=e.policy.drop_round==direct.recovery.number;
                    #[cfg(not(test))]
                    let skip=false;
                    if !skip {direct.recovery.flush(now,if via_turn {4} else {12},|signal|{
                        // Leave queue space for voice, pings and shutdown.
                        control.tx.as_ref().is_some_and(|tx|tx.capacity()>4) &&
                            control.control(&mut ch,signal)
                    });}
                    if http && mode!=Mode::DirectOnly && stats.path.is_none()&&live.elapsed()>Duration::from_secs(7){
                        stats.reason="HTTPS · ждём голосовой канал…";
                    }
                    if mode==Mode::DirectOnly && stats.path.is_none(){
                        stats.reason=if live.elapsed()>Duration::from_secs(6){"Нет прямой связи · повторяем…"}else{"Проверяем прямую связь…"};
                    }
                    if stats.remote.is_none()&&start.elapsed()>Duration::from_secs(if http{10}else{4}){
                        self.status.send_modify(|s|s.last_error=if http{"HTTPS · нет данных участника"}else{"WebSocket · нет данных участника"});
                        return false
                    }
                    if stats.path.is_some(){live=Instant::now();}
                    else if mode==Mode::DirectOnly&&lanes[WS].ok.is_some_and(|t|t.elapsed()<TTL){ /* signalling only */ }
                    else if live.elapsed()>Duration::from_secs(if http{25}else{10}){
                        self.status.send_modify(|s|s.last_error="Не подтверждён голосовой маршрут");
                        return false
                    }
                    if mode==Mode::Auto && !e.policy.no_turn && !requested && peer_pass.is_some() && start.elapsed()>Duration::from_millis(300)
                        &&stats.path!=Some(Path::Direct) && (e.host||peer_pass==Some(false)){
                        if let Some(token)=pass.take(){
                            requested=true;
                            stats.turn="запрос";
                            relay::request(e.room.clone(),token,events.clone(),stop.clone());
                        }else if peer_pass==Some(false){stats.turn="нет доступа";}
                    }
                    stats.metrics.gaps=codec.gaps;
                    stats.metrics.late=codec.late;
                    self.journal.record(&stats,muted);
                    self.status.send_replace(stats.clone());
                    let index=PATHS.iter().position(|p|Some(*p)==stats.path).unwrap_or(WS);
                    let lane=&lanes[index];
                    if stats.remote.is_some() && lane.tx.as_ref().is_some_and(|q|q.capacity()>4){
                        self.journal.send(http && index==WS,|msg|lane.control(&mut ch,&Signal::Diag(msg)));
                    }
                },
                Some(frame)=self.mic.recv()=>{
                    if self.audio.muted.load(Ordering::Relaxed)||stats.path.is_none(){continue}
                    let mut payload=[0;512];
                    if let Some(n)=codec.encode(frame,&mut payload)
                    &&let Ok((path,packet))=ch.send(&call,Instant::now(),&payload[..n],&mut buffer)
                    && let Some(i)=PATHS.iter().position(|p|*p==path)
                    {if lanes[i].send(4,packet){stats.sent+=1;}else{stats.metrics.send_drops+=1;}}
                },
                Some(event)=direct.next(&mut inbox)=>match event{
                    Event::Local(signal)=>{
                        match signal {
                            Signal::Auth(1..,..)|Signal::Candidate(1..,_)=>direct.recovery.local(signal,&mut stats),
                            _=>{lanes[WS].control(&mut ch,&signal);}
                        }
                    },
                    Event::Credentials(creds,error)=>{
                        stats.turn_access_error=error;
                        if let (Some(c),Some(rx))=(creds,turn_rx.take()){
                            stats.turn="проверка";
                            stats.stages[1]=Stage::Init;
                            ice::start(e.host,e.policy,Some(c),rx,events.clone(),stop.clone());
                        }else{stats.turn="ошибка получения доступа";}
                    },
                    Event::Stage(path,stage)=>{
                        stats.stages[usize::from(path==Path::Turn)]=stage;
                        self.journal.record(&stats,muted);
                    },
                    Event::Up(path,tx,tls)=>{
                        let i=PATHS.iter().position(|p|*p==path).unwrap();
                        lanes[i].tx=Some(tx);
                        if path==Path::Turn{stats.tls=tls;}
                        stats.stages[i]=Stage::Connected;
                        self.journal.record(&stats,muted);
                    },
                    Event::Down(path)=>{
                        let i=PATHS.iter().position(|p|*p==path).unwrap();
                        call.lost(me,remote,path);
                        lanes[i]=Lane::default();
                        if i==0{stats.direct="нет ответа";}
                        if i==1{stats.turn="нет ответа";}
                        if i==WS {stats.signal_down=true;}else{stats.stages[i]=stats.stages[i].down();}
                        self.journal.record(&stats,muted);
                    },
                    Event::Data(path,data)=>{
                        let i=PATHS.iter().position(|p|*p==path).unwrap();
                        let [23,kind,packet @ ..]=data.as_slice()else{continue};
                        if path==Path::Turn && mode!=Mode::Auto{continue}
                        if *kind==4{
                            if path==Path::WebSocket&&(http||mode==Mode::DirectOnly||e.policy.no_wss_media){continue}
                            if let Ok(bytes)=ch.receive(&call,Instant::now(),packet,&mut buffer)
                            &&let Some(frame)=codec.decode(bytes){
                                stats.received+=1;
                                if self.out.try_send(frame).is_err(){stats.metrics.playback_drops+=1;}
                            }else{stats.metrics.rejected_audio+=1;}
                            continue
                        }
                        if *kind!=3{continue}
                        let Ok(plain)=ch.open_probe(packet)else{continue};
                        let Ok(signal)=serde_json::from_slice::<Signal>(&plain)else{continue};
                        match signal{
                            Signal::Diag(msg)=>self.journal.receive(msg,lanes[i].rtt),
                            Signal::Ping(id,m)=>{
                                if let Some((_,mute))=&mut stats.remote{*mute=m;}
                                lanes[i].control(&mut ch,&Signal::Pong(id,self.audio.muted.load(Ordering::Relaxed)));
                            },
                            Signal::Pong(id,m) if lanes[i].answered(id)=>{
                                if let Some((_,mute))=&mut stats.remote{*mute=m;}
                                if i==WS&&(http||mode==Mode::DirectOnly){continue}
                                if i==WS&&(e.policy.no_wss_media||start.elapsed()<Duration::from_millis(700)){
                                    lanes[i].ok=None;
                                    continue
                                }
                                call.confirm(e.id,me,remote,path,Instant::now(),TTL);
                                if i==0{stats.direct="доступно";}
                                if i==1{stats.turn="доступно";}
                            },
                            Signal::Bye=>return true,
                            Signal::Limits(limit) if i==WS&&peer_pass.is_none()=>{
                                mode=mode.max(limit);
                                stats.mode=mode;
                                if mode!=Mode::Auto{pass=None;stats.turn="отключён";}
                                if mode==Mode::DirectOnly{call.lost(me,remote,Path::WebSocket);}
                            },
                            Signal::Info(name,can_turn) if i==WS&&peer_pass.is_none()=>{
                                peer_pass=Some(can_turn);
                                stats.remote=Some((display_name(&name),true));
                            },
                            Signal::Ticket(ticket) if i==WS&&mode==Mode::Auto&&peer_pass==Some(true)&&!requested&&!e.policy.no_turn && ticket.len()==43&&B64.decode(&ticket).is_ok()=>{
                                requested=true;
                                stats.turn="запрос";
                                relay::request(e.room.clone(),ticket,events.clone(),stop.clone());
                            },
                            Signal::Auth(0,..)|Signal::Candidate(0,_)=>{
                                if i==WS && mode==Mode::Auto&&!e.policy.no_turn{let _=turn.try_send(signal);}
                            }
                            Signal::Auth(..)|Signal::Candidate(..)|Signal::IceAck(..)
                                if (i==WS||i==TURN) && !e.policy.no_direct=>{
                                if let Signal::Auth(t,ref u,ref p)=signal
                                    && !u.is_empty() && u.len()<=128 && !p.is_empty() && p.len()<=256
                                    && direct.recovery.can_adopt(t,Instant::now()){
                                    direct.restart(e,t,&stop,&mut stats,"собеседник");
                                    lanes[0]=Lane::default();
                                    call.lost(me,remote,Path::Direct);
                                    if stats.path==Some(Path::Direct){stats.direct_losses+=1;}
                                    stats.path=call.route(me,remote,Instant::now());
                                }
                                direct.recovery.accept(signal,&direct.input,&mut stats);
                            },
                            _=>{}
                        }
                    }
                }
            }
        }
    }
}
