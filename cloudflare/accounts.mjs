// Separate from room signalling. Do not log request/response bodies or mail errors.
import {saved} from "./saved.mjs";
const utf8 = new TextEncoder();
const json = (body, status = 200) => Response.json(body, {
  status, headers: {"Cache-Control":"no-store"}
});
const error = (reason, status) => json({error:reason},status);
const hex = bytes => Array.from(new Uint8Array(bytes), x=>x.toString(16).padStart(2,"0")).join("");
const random = size => hex(crypto.getRandomValues(new Uint8Array(size)));
const clock = () => Math.floor(Date.now()/1000);
const lifetime = 90 * 86400;
// Both clients re-encode profile images as small square JPEGs. Reject
// unexpected sizes at the boundary, before storing anything in D1.
function avatarSizeOK(jpeg){
  if(typeof jpeg!=="string"||jpeg.length>8192||!/^\/9j\/[A-Za-z0-9+/]+={0,2}$/.test(jpeg))return false;
  let raw;
  try{raw=atob(jpeg);}catch{return false;}
  const word=i=>(raw.charCodeAt(i)<<8)|raw.charCodeAt(i+1);
  if(word(raw.length-2)!==0xffd9)return false;
  for(let i=2;i+10<raw.length;){
    const marker=word(i),size=word(i+2);
    if(size<2||i+2+size>raw.length||marker===0xffda)return false;
    if(marker===0xffc0||marker===0xffc2){
      const edge=word(i+5);
      return edge>0&&edge<=96&&edge===word(i+7);
    }
    i+=size+2;
  }
  return false;
}
const db = (env,sql,...params) => env.DB.prepare(sql).bind(...params);
const digest = async token => hex(await crypto.subtle.digest("SHA-256",utf8.encode(token)));

async function keyed(env, purpose, value) {
  const key = await crypto.subtle.importKey("raw",utf8.encode(env.AUTH_SECRET),
    {name:"HMAC",hash:"SHA-256"},false,["sign"]);
  return hex(await crypto.subtle.sign("HMAC",key,utf8.encode(purpose+"|"+value)));
}
function otp() {
  let n;
  do { n=crypto.getRandomValues(new Uint32Array(1))[0]; } while(n>=4294000000);
  return String(n%1000000).padStart(6,"0");
}
function normalize(value) {
  if(typeof value!=="string") return null;
  const mail=value.trim().toLowerCase();
  if(mail.length>254 || mail.includes("..") || mail.startsWith(".") || mail.includes(".@")) return null;
  return /^[a-z0-9._%+-]{1,64}@[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$/.test(mail) ? mail : null;
}
async function deliver(env, email, code) {
  if(!env.RESEND_API_KEY || !env.MAIL_FROM) throw new Error("mail unavailable");
  const res=await fetch("https://api.resend.com/emails",{
    method:"POST",redirect:"manual",signal:AbortSignal.timeout(8000),
    headers:{"Authorization":"Bearer "+env.RESEND_API_KEY,"Content-Type":"application/json"},
    body:JSON.stringify({from:env.MAIL_FROM,to:[email],subject:"Код входа в Звонилку",
      text:"Ваш код входа в Звонилку — "+code+". Он действует 5 минут. Не сообщайте его другим людям. Если вы не запрашивали код, проигнорируйте это письмо."})
  });
  if(!res.ok) throw new Error("mail unavailable");
}

async function start(env, input, now, send) {
  const email=normalize(input.email);
  if(!email) return error("invalid_email",400);
  const mailbox=await keyed(env,"mail",email);
  const challenge=random(16), code=otp();
  const proof=await keyed(env,"otp",challenge+":"+code);
  // One conditional insert also serializes concurrent requests from other IPs.
  // Keep the reservation after redemption for the full rate-limit window.
  const day=Math.floor(now/86400)*86400;
  const result=await db(env,`INSERT INTO challenges(id,email_key,proof,created)
    SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM challenges WHERE email_key=? AND created>?)
    AND (SELECT COUNT(*) FROM challenges WHERE email_key=? AND created>?)<5
    AND (SELECT COUNT(*) FROM challenges WHERE created>=?)<100`,
    challenge,mailbox,proof,now,mailbox,now-60,mailbox,now-3600,day).run();
  if(!result.meta.changes) return error("slow_down",429);
  try { await send(env,email,code); }
  catch {
    await db(env,"UPDATE challenges SET proof='',attempts=5 WHERE id=?",challenge).run();
    return error("unavailable",503);
  }
  return json({challenge,valid_for:300});
}

async function finish(env, input, now) {
  const {challenge,code}=input;
  if(typeof challenge!=="string" || !/^[0-9a-f]{32}$/.test(challenge) ||
     typeof code!=="string" || !/^\d{6}$/.test(code)) return error("invalid_code",400);
  const proof=await keyed(env,"otp",challenge+":"+code);
  const token=random(32), hash=await digest(token), claim=random(16);
  // Every statement in this D1 batch is in the same transaction. The per-request
  // claim only exists on success, so races and retries cannot mint extra sessions.
  const [, , session]=await env.DB.batch([
    db(env,`UPDATE challenges SET attempts=attempts+1,
      claim=CASE WHEN proof=? THEN ? ELSE NULL END
      WHERE id=? AND created>? AND attempts<5 AND claim IS NULL`,
      proof,claim,challenge,now-300),
    db(env,`INSERT INTO accounts(id,email_key,created)
      SELECT ?,email_key,? FROM challenges WHERE id=? AND claim=?
      ON CONFLICT(email_key) DO NOTHING`,random(16),now,challenge,claim),
    db(env,`INSERT INTO sessions(digest,account_id,expires)
      SELECT ?,a.id,? FROM accounts a JOIN challenges c ON c.email_key=a.email_key
      WHERE c.id=? AND c.claim=? RETURNING account_id,expires`,hash,now+lifetime,challenge,claim),
    db(env,"UPDATE challenges SET proof='',claim='',attempts=5 WHERE id=? AND claim=?",challenge,claim)
  ]);
  if(!session.results.length) return error("invalid_code",400);
  return json({...session.results[0],token});
}

async function session(env,request,path,now) {
  const token=/^Bearer ([0-9a-f]{64})$/.exec(request.headers.get("Authorization")||"")?.[1];
  if(!token) return error("unauthorized",401);
  const hash=await digest(token);
  if(path==="/v1/logout") {
    const old=await db(env,"DELETE FROM sessions WHERE digest=? RETURNING account_id",hash).first();
    if(old&&env.CHAT)await env.CHAT.getByName(old.account_id).revoke(hash);
    return json({ok:true});
  }
  const current=await db(env,"SELECT account_id,expires FROM sessions WHERE digest=? AND expires>?",hash,now).first();
  return current ? json(current) : error("unauthorized",401);
}

export async function handle(request,env,send=deliver,now=clock(),ctx) {
  try {
    const path=new URL(request.url).pathname;
    if(path==="/v1/events"&&request.method==="GET"&&request.headers.get("Upgrade")?.toLowerCase()==="websocket"){
      if(!(await env.SYNC_LIMIT.limit({key:request.headers.get("CF-Connecting-IP")||"local"})).success)return error("slow_down",429);
      const token=/^Bearer ([0-9a-f]{64})$/.exec(request.headers.get("Authorization")||"")?.[1];
      if(!token)return error("unauthorized",401);
      const device=await digest(token);
      const row=await db(env,"SELECT account_id,expires FROM sessions WHERE digest=? AND expires>?",device,now).first();
      if(!row)return error("unauthorized",401);
      const key=request.headers.get("X-Zv-Key")||"";
      if(key&&!/^[a-zA-Z0-9_-]{43}$/.test(key))return error("invalid",400);
      return env.CHAT.getByName(row.account_id).fetch("https://chat.local/events",{headers:{Upgrade:"websocket","X-Device":device,"X-Key":key,"X-Expiry":String(row.expires)}});
    }
    if(request.method!=="POST" || !["/v1/code","/v1/verify","/v1/me","/v1/logout","/v1/sync"].includes(path)) return error("not_found",404);
    if(!env.AUTH_SECRET || env.AUTH_SECRET.length<32) return error("unavailable",503);
    const key=request.headers.get("CF-Connecting-IP")||"local";
    const limiter=path==="/v1/sync"?env.SYNC_LIMIT:path==="/v1/code"?env.MAIL_LIMIT:env.AUTH_LIMIT;
    if(!(await limiter.limit({key})).success) return error("slow_down",429);
    if(path==="/v1/me" || path==="/v1/logout") return await session(env,request,path,now);
    const type=request.headers.get("Content-Type")?.toLowerCase();
    const binary=path==="/v1/sync"&&type==="application/octet-stream";
    const max=binary?65537+4194332:path==="/v1/sync"?65536:1024;
    if(binary&&!/^Bearer [0-9a-f]{64}$/.test(request.headers.get("Authorization")||""))return error("unauthorized",401);
    if(!binary&&!type?.startsWith("application/json") ||
       !request.body || Number(request.headers.get("Content-Length"))>max) return error("invalid",400);
    const reader=request.body.getReader();
    const bytes=new Uint8Array(max);
    let used=0;
    for(;;){
      const {done,value}=await reader.read();
      if(done) break;
      if(used+value.length>bytes.length){await reader.cancel();return error("invalid",400);}
      bytes.set(value,used);used+=value.length;
    }
    const end=binary?bytes.subarray(0,used).indexOf(10):used;
    if(end<1||end>65536||binary&&(used-end-1<31||used-end-1>4194332))return error("invalid",400);
    let input;
    try{input=JSON.parse(new TextDecoder().decode(bytes.subarray(0,end)));}
    catch{return error("invalid",400);}
    if(!input || typeof input!=="object") return error("invalid",400);
    if(path==="/v1/sync"){
      const packets=input.chat?.packets;
      const blobs=Array.isArray(packets)?packets.filter(p=>p?.photo!==undefined):[];
      if(blobs.length!==(binary?1:0)||binary&&blobs[0].photo!==true)return error("invalid",400);
      if(binary)blobs[0].photo=bytes.slice(end+1,used);
      return await sync(env,request,input,now,ctx);
    }
    return path==="/v1/code"?await start(env,input,now,send):await finish(env,input,now);
  } catch {return error("unavailable",503);}
}
export default {
  fetch(request,env,ctx){return handle(request,env,deliver,clock(),ctx);},
  async scheduled(_,env){
    const now=clock();
    await env.DB.batch([
      db(env,"DELETE FROM challenges WHERE created<=?",now-86400),
      db(env,"DELETE FROM encounters WHERE until<=?",now),
      db(env,"DELETE FROM presence WHERE until<=?",now),
      db(env,"DELETE FROM invites WHERE until<=?",now),
      db(env,"DELETE FROM sessions WHERE expires<=?",now)
    ]);
  }
};

// A contact can only be created from a fresh, reciprocal pair of random
// challenges exchanged inside the authenticated voice channel.
const isId=x=>typeof x==="string"&&/^[0-9a-f]{32}$/.test(x);
const roomPattern=/^zvonilka:\/\/join\/zv5_[\w-]{64}$/;
async function protectLink(env,id,value,open=false){
  const key=await crypto.subtle.importKey("raw",Uint8Array.from((await keyed(env,"invite","v1")).match(/../g),s=>parseInt(s,16)),"AES-GCM",false,["encrypt","decrypt"]);
  const data=open?Uint8Array.from(atob(value),c=>c.charCodeAt(0)):utf8.encode(value);
  const iv=open?data.slice(0,12):crypto.getRandomValues(new Uint8Array(12));
  const alg={name:"AES-GCM",iv,additionalData:utf8.encode(id)};
  if(open)return new TextDecoder().decode(await crypto.subtle.decrypt(alg,key,data.slice(12)));
  return btoa(String.fromCharCode(...iv,...new Uint8Array(await crypto.subtle.encrypt(alg,key,data))));
}
const matches=`SELECT e.slot,s.account_id AS id,p.name FROM encounters e
 JOIN encounters r ON r.mine=e.other AND r.other=e.mine
 JOIN sessions s ON s.digest=r.device JOIN profiles p ON p.account=s.account_id
 WHERE e.device=? AND e.until>? AND r.until>? AND s.expires>? AND s.account_id<>?`;
async function sync(env,request,x,now,ctx){
  const token=/^Bearer ([0-9a-f]{64})$/.exec(request.headers.get("Authorization")||"")?.[1];
  if(!token)return error("unauthorized",401);
  const device=await digest(token);
  const self=await db(env,"SELECT account_id FROM sessions WHERE digest=? AND expires>?",device,now).first();
  if(!self)return error("unauthorized",401);
  const me=self.account_id, q=(sql,...args)=>db(env,sql,...args);
  if(x.action!==undefined&&typeof x.action!=="string")return error("invalid",400);
  const action=x.action||"poll",target=x.target,work=[],wake=new Set();
  let joined=null;
  if(x.name!==undefined){
    if(typeof x.name!=="string")return error("invalid",400);
    const name=Array.from(x.name.replace(/[\p{Cc}\p{Cf}]/gu,"").trim()).slice(0,24).join("")||"Ноу нейм";
    work.push(q("INSERT INTO profiles(account,name) VALUES(?,?) ON CONFLICT(account) DO UPDATE SET name=excluded.name WHERE ?=1 AND name<>excluded.name",me,name,action==="rename"?1:0));
  }
  if(x.push!==undefined){
    if(typeof x.push!=="string"||!/^[a-zA-Z0-9:_-]{30,2048}$/.test(x.push))return error("invalid",400);
    work.push(q("INSERT OR REPLACE INTO push_devices(device,registration) VALUES(?,?)",device,x.push));
  }
  if(x.pairs!==undefined){
    if(!Array.isArray(x.pairs)||x.pairs.length>9)return error("invalid",400);
    const slots=new Set(),nonces=new Set();
    for(const pair of x.pairs){
      if(!pair)return error("invalid",400);
      const {slot,mine,other}=pair;
      if(!Number.isSafeInteger(slot)||slot<1||!isId(mine)||!isId(other)||mine===other||
         slots.has(slot)||nonces.has(mine))return error("invalid",400);
      slots.add(slot);nonces.add(mine);
    }
    // Never rewrite a whole room on each poll. Renew each unchanged pair
    // only when the remaining lease drops below 17 seconds.
    const pairs=JSON.stringify(x.pairs);
    work.push(q(`DELETE FROM encounters WHERE device=? AND NOT EXISTS
      (SELECT 1 FROM json_each(?) j WHERE j.value->>'slot'=encounters.slot AND j.value->>'mine'=encounters.mine)`,device,pairs));
    if(x.pairs.length)work.push(q(`INSERT INTO encounters(device,mine,other,slot,until)
      SELECT ?,value->>'mine',value->>'other',value->>'slot',? FROM json_each(?) WHERE true
      ON CONFLICT(device,slot) DO UPDATE SET other=excluded.other,until=excluded.until
      WHERE encounters.other<>excluded.other OR encounters.until<?`,device,now+28,pairs,now+17));
  }
  if(x.room!==undefined){
    if(x.room!==""&&!/^[\w-]{43}$/.test(x.room))return error("invalid",400);
    const old=await q("SELECT recipient FROM invites WHERE device=? AND room<>? AND until>?",device,x.room,now).all();
    old.results.forEach(v=>wake.add(v.recipient));
    work.push(q("DELETE FROM invites WHERE device=? AND (room<>? OR until<=?)",device,x.room,now));
    if(x.room)work.push(q("UPDATE invites SET until=min(created+120,?) WHERE device=? AND room=? AND until>? AND until<?",now+28,device,x.room,now,now+17));
  }
  if(work.length)await env.DB.batch(work);
  let directory={};
  if(x.directory===true||action.startsWith("room_")){
    directory=await saved(env,me,device,x,now,ctx);
    if(directory instanceof Response)return directory;
    joined=directory.joined;
  }
  if(action==="avatar"){
    const jpeg=x.avatar;
    if(jpeg!==""&&!avatarSizeOK(jpeg))return error("invalid",400);
    if(jpeg)await q("INSERT OR REPLACE INTO avatars(account,rev,jpeg) VALUES(?,?,?)",me,random(8),jpeg).run();
    else await q("DELETE FROM avatars WHERE account=?",me).run();
    if(ctx&&env.CHAT){
      const listeners=await q("SELECT owner FROM book WHERE target=? AND contact=1 AND blocked=0 LIMIT 20",me).all();
      for(const row of listeners.results)ctx.waitUntil(env.CHAT.getByName(row.owner).changed(""));
    }
  }else if(["add","remove","block","unblock","invite"].includes(action)){
    if(!isId(target)||target===me)return error("invalid",400);
    if(action==="add"){
      const a=await q(`INSERT INTO book(owner,target,contact) SELECT ?,id,1 FROM (${matches}) WHERE id=? AND slot=?
        AND (SELECT count(*) FROM book WHERE owner=?)<200
        ON CONFLICT(owner,target) DO UPDATE SET contact=1`,me,device,now,now,now,me,target,x.slot,me).run();
      if(!a.meta.changes)return error("not_present",409);
    }else if(action==="remove"||action==="unblock"){
      await env.DB.batch([
        q("UPDATE book SET "+(action==="remove"?"contact":"blocked")+"=0 WHERE owner=? AND target=?",me,target),
        q("DELETE FROM book WHERE owner=? AND target=? AND contact=0 AND blocked=0",me,target),
        q("DELETE FROM invites WHERE sender=? AND recipient=?",me,target)
      ]);
      if(action==="remove")wake.add(target);
    }else if(action==="block"){
      const r=await q(`INSERT INTO book(owner,target,blocked) SELECT ?,?,1 WHERE
        EXISTS(SELECT 1 FROM book WHERE (owner=? AND target=?) OR (owner=? AND target=? AND contact=1)) OR
        EXISTS(SELECT 1 FROM invites WHERE recipient=? AND sender=? AND until>?) OR
        EXISTS(SELECT 1 FROM (${matches}) WHERE id=?)
        ON CONFLICT(owner,target) DO UPDATE SET blocked=1`,me,target,me,target,target,me,me,target,now,device,now,now,now,me,target).run();
      if(!r.meta.changes)return error("not_present",409);
      await q("DELETE FROM invites WHERE sender=? AND recipient=?",target,me).run();wake.add(me);
    }else{
      const savedLink=typeof x.link==="string"&&/^zvonilka:\/\/room\/([a-f0-9]{32})\/([a-f0-9]{32})$/.exec(x.link);
      const member=savedLink&&await q("SELECT 1 FROM members m JOIN rooms r ON r.id=m.room WHERE room=? AND account=? AND invite=?",savedLink[1],me,savedLink[2]).first();
      if(typeof x.link!=="string"||(!roomPattern.test(x.link)&&!member)||x.room!==b64url(await crypto.subtle.digest("SHA-256",utf8.encode(x.link))))return error("invalid",400);
      const id=random(16),sealed=await protectLink(env,id,x.link);
      const result=await q(`INSERT INTO invites(id,sender,device,recipient,room,sealed,created,until)
        SELECT ?,?,?,?,?,?,?,? WHERE EXISTS(SELECT 1 FROM book WHERE owner=? AND target=? AND contact=1)
        AND NOT EXISTS(SELECT 1 FROM book WHERE owner=? AND target=? AND blocked=1)
        AND NOT EXISTS(SELECT 1 FROM invites WHERE sender=? AND recipient=? AND created>?)
        AND (SELECT COUNT(*) FROM invites WHERE sender=? AND until>?)<9
        ON CONFLICT(sender,recipient) DO UPDATE SET id=excluded.id,device=excluded.device,room=excluded.room,
        sealed=excluded.sealed,created=excluded.created,until=excluded.until`,
        id,me,device,target,x.room,sealed,now,now+28,me,target,target,me,me,target,now-10,me,now).run();
      if(!result.meta.changes)return error("unavailable_contact",409);
      wake.add(target);
    }
  }else if(action==="accept"||action==="decline"){
    if(!isId(x.id))return error("invalid",400);
    const row=await q(`DELETE FROM invites WHERE id=? AND recipient=? AND until>?
        AND NOT EXISTS(SELECT 1 FROM book WHERE owner=? AND target=invites.sender AND blocked=1)
        RETURNING sealed`,x.id,me,now,me).first();
    if(!row)return error("gone",409);
    if(action==="accept")joined=await protectLink(env,x.id,row.sealed,true);
    if(joined?.startsWith("zvonilka://room/")){
      directory=await saved(env,me,device,{action:"room_join",link:joined},now,ctx);
      if(directory instanceof Response)return directory;
    }
    wake.add(me);
  }else if(action!=="poll" && !action.startsWith("room_") && !(action==="rename" && typeof x.name==="string"))return error("invalid",400);
  if(env.CHAT&&ctx){
    if(action!=="poll")ctx.waitUntil(env.CHAT.getByName(me).changed(device));
    for(const user of wake)ctx.waitUntil(env.CHAT.getByName(user).changed(""));
  }
  if(ctx&&env.FCM_SERVICE)for(const user of wake)ctx.waitUntil(notify(env,user,now).catch(()=>{}));
  const [profile,book,inbox,people]=await env.DB.batch([
    q("SELECT name FROM profiles WHERE account=?",me),
    q("SELECT target AS id,name,contact,blocked FROM book JOIN profiles ON account=target WHERE owner=? ORDER BY name,target LIMIT 400",me),
    q(`SELECT i.id,sender,name,i.until-? AS ttl FROM invites i JOIN profiles ON account=sender
       WHERE recipient=? AND i.until>? AND NOT EXISTS(SELECT 1 FROM book WHERE owner=? AND target=i.sender AND blocked=1)
       ORDER BY created DESC LIMIT 32`,now,me,now,me),
    q(matches,device,now,now,now,me)
  ]);
  const name=profile.results[0]?.name||"";
  // A chat outage must not turn a successfully claimed invitation into an error.
  let chat=null;
  if(x.chat&&name&&env.CHAT)try{chat=await exchange(env,me,name,device,x.chat,now,ctx);}catch{}
  const out={...directory,me,name,contacts:book.results,invites:inbox.results,people:people.results,joined,chat};
  if(x.avatar_tags&&typeof x.avatar_tags==="object"){
    const ids=[...new Set([me,...book.results.filter(p=>p.contact&&!p.blocked).map(p=>p.id),...people.results.map(p=>p.id),...inbox.results.map(p=>p.sender)])];
    const known=ids.map(id=>[id,typeof x.avatar_tags[id]==="string"?x.avatar_tags[id]:""]);
    const rows=await q(`SELECT a.account,a.rev,CASE WHEN a.rev=json_extract(j.value,'$[1]') THEN NULL ELSE a.jpeg END AS pic
      FROM json_each(?) j JOIN avatars a ON a.account=json_extract(j.value,'$[0]')
      WHERE NOT EXISTS(SELECT 1 FROM book WHERE blocked=1 AND ((owner=? AND target=a.account) OR (owner=a.account AND target=?)))`,JSON.stringify(known),me,me).all();
    out.avatars={};
    let sent=0;
    for(const row of rows.results){
      if(row.pic&&++sent>8){out.more_avatars=true;continue;}
      out.avatars[row.account]=[row.rev,row.pic];
    }
  }
  const withPhoto=chat?.inbox?.find(p=>p.photo);
  if(withPhoto){
    const blob=withPhoto.photo;
    delete withPhoto.photo;
    return new Response(new Blob([JSON.stringify(out),"\n",blob]),{headers:{"Content-Type":"application/octet-stream","Cache-Control":"no-store"}});
  }
  return json(out);
}

// HTTP v1 data-only invalidation. The app fetches the actual inbox using
// its own session before posting a notification. No link or nickname in FCM.
let cachedAccess;
const b64url=bytes=>btoa(String.fromCharCode(...new Uint8Array(bytes))).replaceAll("+","-").replaceAll("/","_").replace(/=+$/,"");
async function access(service,now){
  if(cachedAccess?.email===service.client_email && cachedAccess.until>now)return cachedAccess.token;
  const jwt=x=>b64url(utf8.encode(JSON.stringify(x)));
  const endpoint="https://oauth2.googleapis.com/token";
  const unsigned=jwt({alg:"RS256",typ:"JWT"})+"."+jwt({iss:service.client_email,scope:"https://www.googleapis.com/auth/firebase.messaging",aud:endpoint,iat:now,exp:now+3600});
  const data=Uint8Array.from(atob(service.private_key.replace(/-----[^-]+-----|\s/g,"")),c=>c.charCodeAt(0));
  const privateKey=await crypto.subtle.importKey("pkcs8",data,{name:"RSASSA-PKCS1-v1_5",hash:"SHA-256"},false,["sign"]);
  const signature=await crypto.subtle.sign("RSASSA-PKCS1-v1_5",privateKey,utf8.encode(unsigned));
  const reply=await fetch(endpoint,{method:"POST",redirect:"manual",body:new URLSearchParams({
    grant_type:"urn:ietf:params:oauth:grant-type:jwt-bearer",assertion:unsigned+"."+b64url(signature)
  })});
  if(!reply.ok)throw Error("notification service");
  const {access_token}=await reply.json();
  cachedAccess={email:service.client_email,until:now+3300,token:access_token};
  return access_token;
}
async function notify(env,account,now,kind="invites"){
  const devices=await db(env,`SELECT registration FROM push_devices JOIN sessions ON device=digest
    WHERE account_id=? AND expires>? ORDER BY expires DESC LIMIT 10`,account,now).all();
  if(!devices.results.length)return;
  const service=JSON.parse(env.FCM_SERVICE);
  const auth=await access(service,now);
  for(const {registration} of devices.results){
    const res=await fetch("https://fcm.googleapis.com/v1/projects/"+encodeURIComponent(service.project_id)+"/messages:send",{
      method:"POST",redirect:"manual",headers:{Authorization:"Bearer "+auth,"Content-Type":"application/json"},
      body:JSON.stringify({message:{token:registration,data:{sync:kind},android:{priority:"high",ttl:"25s",collapse_key:kind}}})
    });
    if(res.status===404 && (await res.json()).error?.details?.some(v=>v.errorCode==="UNREGISTERED"))
      await db(env,"DELETE FROM push_devices WHERE registration=?",registration).run();
    else await res.body?.cancel();
  }
}

// A one-way contact may start a conversation. Replying does not add a contact.
// Check both block lists before forwarding and again before delivery.
async function exchange(env,me,name,device,x,now,ctx){
  const validKey=k=>typeof k==="string"&&/^[\w-]{43}$/.test(k);
  if(!validKey(x.key)||!Array.isArray(x.acks)||x.acks.length>12||
     !x.acks.every(a=>isId(a?.from)&&isId(a?.id)))return null;
  const chat=env.CHAT.getByName(me);
  let inbox=await chat.poll(device,x.key,x.acks,now,x.images===true);
  const target=x.to;
  if(!inbox.length&&!target)return {inbox};
  const peers=new Set(inbox.map(p=>p.from));
  if(isId(target)&&target!==me)peers.add(target);
  const allowed=await db(env,`SELECT value AS id FROM json_each(?) j WHERE
    EXISTS(SELECT 1 FROM book WHERE contact=1 AND ((owner=? AND target=j.value) OR (owner=j.value AND target=?)))
    AND NOT EXISTS(SELECT 1 FROM book WHERE blocked=1 AND ((owner=? AND target=j.value) OR (owner=j.value AND target=?)))`,
    JSON.stringify([...peers]),me,me,me,me).all();
  const ok=new Set(allowed.results.map(r=>r.id));
  inbox=inbox.filter(p=>ok.has(p.from));
  if(!target||!isId(target))return {inbox};
  if(!ok.has(target))return {inbox,to:target,denied:true};
  if(!Array.isArray(x.ids)||x.ids.length>4||!x.ids.every(isId)||!Array.isArray(x.packets)||x.packets.length>4||
    !x.packets.every(p=>isId(p?.id)&&x.ids.includes(p.id)&&validKey(p.dest)&&typeof p.body==="string"&&/^[\w-]{64,3400}$/.test(p.body)))return {inbox};
  const result=await env.CHAT.getByName(target).deliver(me,name,x.key,x.ids,x.packets,now);
  if(result.wake&&env.FCM_SERVICE&&ctx)ctx.waitUntil(notify(env,target,now,"chat").catch(()=>{}));
  return {inbox,to:target,key:result.key,delivered:result.delivered,devices:result.devices,held:result.held};
}
