import {execFile} from "node:child_process";
import {promisify} from "node:util";
import {mkdtempSync,writeFileSync,unlinkSync,rmdirSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import assert from "node:assert/strict";
import {randomBytes,generateKeyPairSync} from "node:crypto";
import {readFileSync} from "node:fs";
import {Miniflare,Response,convertV4MiniflareOptions} from "miniflare";
import worker from "./accounts.mjs";

const read=name=>readFileSync(new URL(name,import.meta.url),"utf8");
const config=JSON.parse(read("accounts.jsonc"));
const inbox=new Map(),pushes=[];
const fakeKey=generateKeyPairSync("rsa",{modulusLength:2048}).privateKey.export({format:"pem",type:"pkcs8"});
let mailbox;
const mf=new Miniflare(convertV4MiniflareOptions({
  modules:["accounts-entry.mjs","accounts.mjs","saved.mjs"].map(path=>({path,type:"ESModule",contents:read(path)})),
  durableObjects:{CHAT:{className:"ChatBox",useSQLite:true}},
  compatibilityDate:config.compatibility_date,
  d1Databases:["DB"],ratelimits:Object.fromEntries(config.ratelimits.map(({name,...limit})=>[name,limit])),
  bindings:{FCM_SERVICE:JSON.stringify({project_id:"local-only",client_email:"local@example.invalid",private_key:fakeKey}),AUTH_SECRET:randomBytes(32).toString("hex"),MAIL_FROM:"test@example.invalid",RESEND_API_KEY:"fake-key"},
  outboundService:async request=>{
    if(request.url==="https://oauth2.googleapis.com/token"){
      return new Response(JSON.stringify({access_token:"locally-intercepted"}));
    }
    if(request.url==="https://fcm.googleapis.com/v1/projects/local-only/messages:send"){
      pushes.push((await request.json()).message);
      return new Response("{}");
    }
    assert.equal(request.url,"https://api.resend.com/emails");
    assert.equal(request.headers.get("Authorization"),"Bearer fake-key");
    const {text,to}=await request.json();
    assert.equal(to.length,1);
    if(to[0]==="fail@example.org")return new Response("",{status:500});
    inbox.set(to[0],text.match(/\b\d{6}\b/)[0]);
    if(mailbox)writeFileSync(mailbox,inbox.get(to[0]),{mode:0o600});
    return new Response("{}");
  }
}));
let ip=1;
async function post(path,body={},status=200,token="",address="192.0.2."+ip++){
  const headers={"Content-Type":"application/json","CF-Connecting-IP":address};
  if(token) headers.Authorization="Bearer "+token;
  const r=await mf.dispatchFetch("https://local.test/v1/"+path,{method:"POST",headers,body:JSON.stringify(body)});
  const result=await r.json();
  assert.equal(r.headers.get("Cache-Control"),"no-store");
  assert.equal(r.status,status,path+" "+r.status+" "+(result.error??""));
  return result;
}
try{
  const DB=await mf.getD1Database("DB");
  for(const sql of read("accounts.sql").split(";")) if(sql.trim()) await DB.prepare(sql).run();
  const count=async table=>(await DB.prepare("SELECT COUNT(*) AS n FROM "+table).first()).n;
  const email="person@example.org";
  await post("code",{email:"bad\naddress"},400);
  await post("code",{email:"a".repeat(1500)},400);
  await post("code",{email:"fail@example.org"},503);
  const start=await post("code",{email:" Person@example.ORG "});
  assert.deepEqual(Object.keys(start).sort(),["challenge","valid_for"]);
  assert.equal(await count("accounts"),0);
  await post("code",{email},429);
  const answer={challenge:start.challenge,code:inbox.get(email)};
  assert.match(answer.code,/^\d{6}$/);
  const first=await post("verify",answer);
  await post("verify",answer,400);
  assert.equal((await post("me",{},200,first.token)).account_id,first.account_id);
  await post("me",{},401);
  assert.equal(await count("accounts"),1);
  await DB.prepare("UPDATE challenges SET created=created-65").run();
  const next=await post("code",{email});
  const second=await post("verify",{challenge:next.challenge,code:inbox.get(email)});
  assert.equal(first.account_id,second.account_id);
  assert.notEqual(first.token,second.token);
  await post("logout",{},200,first.token);
  await post("me",{},401,first.token);
  await post("me",{},200,second.token);
  assert.equal(await count("accounts"),1);
  const dump=JSON.stringify((await DB.prepare("SELECT * FROM accounts JOIN sessions ON accounts.id=sessions.account_id").all()).results);
  assert.ok(!dump.includes(email)&&!dump.includes(second.token));
  const retryMail="more@example.org";
  const {challenge}=await post("code",{email:retryMail});
  const right=inbox.get(retryMail);
  for(let n=0;n<5;n++)await post("verify",{challenge,code:right==="123456"?"123455":"123456"},400);
  await post("verify",{challenge,code:right},400);
  const expired=await post("code",{email:"old@example.org"});
  await DB.prepare("UPDATE challenges SET created=created-301").run();
  await post("verify",{challenge:expired.challenge,code:inbox.get("old@example.org")},400);
  const race=await post("code",{email:"race@example.org"});
  const results=await Promise.all([1,2].map(()=>mf.dispatchFetch("https://local.test/v1/verify",{
    method:"POST",headers:{"Content-Type":"application/json"},
    body:JSON.stringify({challenge:race.challenge,code:inbox.get("race@example.org")})
  })));
  assert.deepEqual(results.map(r=>r.status).sort(),[200,400]);
  assert.equal(await count("sessions"),2);
  assert.equal(await count("accounts"),2);
  for(let i=0;i<6;i++)await post("code",{email:"rate"+i+"@example.org"},i<5?200:429,"","192.0.2.222");
  await DB.prepare("UPDATE sessions SET expires=0").run();
  await DB.prepare("UPDATE challenges SET created=0").run();
  await post("me",{},401,second.token);
  await worker.scheduled(null,{DB});
  assert.equal(await count("sessions"),0);
  assert.equal(await count("challenges"),0);
  assert.equal(await count("accounts"),2);
  async function login(email){
    const c=await post("code",{email});
    return post("verify",{challenge:c.challenge,code:inbox.get(email)});
  }
  const a=await login("a@example.net"),b=await login("b@example.net");
  await DB.prepare("UPDATE challenges SET created=created-62").run();
  const b2=await login("b@example.net");
  const sync=(client,msg={},status=200)=>post("sync",msg,status,client.token);
  const mine="a".repeat(32),other="b".repeat(32);
  const add={action:"add",slot:1,target:b.account_id};
  await sync(a,{name:"Alex",pairs:[{slot:1,mine,other}]});
  await sync(a,add,409);
  const old=await DB.prepare("SELECT until FROM encounters").first();
  await sync(a,{pairs:[{slot:1,mine,other}]});
  assert.equal((await DB.prepare("SELECT until FROM encounters").first()).until,old.until);
  await sync(a,{pairs:[{slot:1,mine,other},{slot:1,mine,other}]},400);
  await sync(b,{name:"Alex",pairs:[{slot:7,mine:other,other:mine}]});
  assert.equal((await sync(a,add)).contacts.length,1);
  assert.equal((await sync(b)).contacts.length,0);
  assert.equal((await sync(b2,{name:"Other"})).name,"Alex");
  const sample=edge=>Buffer.from([255,216,255,192,0,11,8,0,edge,0,edge,1,1,17,0,255,217]).toString("base64");
  const avatar=sample(96);
  await sync(b,{action:"avatar",avatar:sample(97)},400);
  await sync(b,{action:"avatar",avatar:"not-an-image"},400);
  await sync(b,{action:"avatar",avatar,directory:true,live:null});
  const portraits=(await sync(a,{avatar_tags:{}})).avatars;
  assert.equal(portraits[b.account_id][1],avatar);
  assert.equal((await sync(a,{avatar_tags:{[b.account_id]:portraits[b.account_id][0]}})).avatars[b.account_id][1],null);
  assert.equal((await sync(b2,{avatar_tags:{}})).avatars[b.account_id][1],avatar);
  await sync(b,{action:"avatar",avatar:""});
  assert.deepEqual((await sync(a,{avatar_tags:{}})).avatars,{});
  console.log("OK: profile images, multi-device sync, cache tags, removal");
  await sync(a,{pairs:[]});
  await sync(a,add,409);
  const inv={action:"invite",target:b.account_id,link:"zvonilka://join/zv5_"+"k".repeat(64),room:(await import("node:crypto")).createHash("sha256").update("zvonilka://join/zv5_"+"k".repeat(64)).digest("base64url")};
  await sync(a,{...inv,room:"R".repeat(43)},400);
  await sync(b,{...inv,target:a.account_id},409);
  await sync(b,{push:"p".repeat(64)});
  const wakePacket={chat:{key:"a".repeat(43),acks:[],to:b.account_id,ids:["f".repeat(32)],packets:[]}};
  const wakeStart=pushes.length;
  await sync(a,wakePacket);await sync(a,wakePacket);
  await new Promise(r=>setTimeout(r,120));
  assert.equal(pushes.length,wakeStart+1);
  assert.deepEqual(pushes.at(-1).data,{sync:"chat"});
  assert.equal(pushes.at(-1).notification,undefined);
  await sync(b,{chat:{key:"b".repeat(43),acks:[]}});
  const queued={chat:{...wakePacket.chat,packets:[{id:"f".repeat(32),dest:"b".repeat(43),body:"a".repeat(70)}]}};
  await sync(a,queued);await sync(a,queued);
  await new Promise(r=>setTimeout(r,120));
  assert.equal(pushes.length,wakeStart+2);
  assert.deepEqual(pushes.at(-1).data,{sync:"chat"});
  const sleeping=await sync(b,{chat:{key:"b".repeat(43),acks:[]}});
  assert.equal(sleeping.chat.inbox[0].id,"f".repeat(32));
  await sync(b,{chat:{key:"b".repeat(43),acks:[{id:"f".repeat(32),from:a.account_id}]}});
  const receipt=(await sync(a,queued)).chat;
  assert.deepEqual(receipt.delivered,["f".repeat(32)]);
  assert.equal(receipt.devices["f".repeat(32)],"b".repeat(43));
  console.log("OK: sleeping recipient, data-only wake, no duplicate FCM, ACK");
  const sub=token=>mf.dispatchFetch("https://local.test/v1/events",{headers:{Upgrade:"websocket",Authorization:"Bearer "+token,"X-Zv-Key":"b".repeat(43)}});
  assert.equal((await sub("0".repeat(64))).status,401);
  const channel=(await sub(b.token)).webSocket;
  channel.accept();
  const event=()=>new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(new Error("event timeout")),2500);
    channel.addEventListener("message",e=>{clearTimeout(timer);resolve(e.data)},{once:true});
  });
  const packet=event(), mid="c".repeat(32);
  const sent=await sync(a,{chat:{key:"a".repeat(43),acks:[],to:b.account_id,ids:[mid],packets:[{id:mid,dest:"b".repeat(43),body:"a".repeat(70)}]}});
  assert.equal(sent.chat.key,"b".repeat(43));
  assert.equal(await packet,"sync");
  assert.equal((await sync(b,{chat:{key:"b".repeat(43),acks:[]}})).chat.inbox[0].id,mid);
  const replaced=event(),editId="e".repeat(32);
  await sync(a,{chat:{key:"a".repeat(43),acks:[],to:b.account_id,ids:[editId],
      packets:[{id:editId,replaces:mid,dest:"b".repeat(43),body:"c".repeat(70)}]}});
  assert.equal(await replaced,"sync");
  assert.deepEqual((await sync(b,{chat:{key:"b".repeat(43),acks:[]}})).chat.inbox.map(p=>p.id),[editId]);
  const arrival=event();
  await sync(a,inv);
  assert.equal(await arrival,"sync");
  channel.close();
  console.log("OK: authenticated websocket, chat key, encrypted packet and invite wake");
  const msg=(await sync(b)).invites[0];
  assert.ok(msg.id&&!msg.link);
  assert.equal((await sync(b2)).invites[0].id,msg.id);
  assert.ok(!(await DB.prepare("SELECT sealed FROM invites").first()).sealed.includes(inv.link));
  const accept={action:"accept",id:msg.id};
  await sync(a,accept,409);
  const concurrent=await Promise.all([b,b2].map(client=>mf.dispatchFetch("https://local.test/v1/sync",{
    method:"POST",headers:{"Content-Type":"application/json","Authorization":"Bearer "+client.token},
    body:JSON.stringify(accept)
  })));
  assert.deepEqual(concurrent.map(r=>r.status).sort(),[200,409]);
  assert.equal((await concurrent.find(r=>r.ok).json()).joined,inv.link);
  await sync(b,accept,409);
  assert.equal((await sync(b)).invites.length,0);
  await sync(a,inv);await sync(a,{room:""});
  assert.equal((await sync(b)).invites.length,0);
  await sync(a,inv);await sync(b,{action:"block",target:a.account_id});
  await sync(a,inv,409);
  assert.equal((await sync(b2)).invites.length,0);
  await sync(b2,{action:"unblock",target:a.account_id});
  await sync(a,inv);
  await sync(b2,{action:"decline",id:(await sync(b2)).invites[0].id});
  await sync(a,inv);
  await DB.prepare("UPDATE invites SET until=0").run();
  assert.equal((await sync(b)).invites.length,0);
  assert.equal((await sync(a,{action:"remove",target:b.account_id})).contacts.length,0);
  console.log("OK: live encounters, one-way contacts, invites, multiple devices, block, close, expiry");
  const get=(who,x={},code=200)=>sync(who,{directory:true,...x},code);
  const created=await get(a,{action:"room_create",title:"Вечерняя"});
  const room=created.rooms[0],id=room.id;
  assert.equal(created.joined,room.link);
  assert.equal(room.owner,a.account_id);
  await get(b,{action:"room_enter",id},403);
  await sync(a,{name:"Alex",pairs:[{slot:1,mine,other}]});
  await sync(a,add);
  const savedInvite={action:"invite",target:b.account_id,link:room.link,room:(await import("node:crypto")).createHash("sha256").update(room.link).digest("base64url")};
  await sync(a,savedInvite);
  const received=(await sync(b)).invites[0];
  assert.equal((await get(b,{action:"accept",id:received.id})).joined,room.link);
  assert.equal((await get(b,{action:"room_join",link:room.link})).joined,room.link);
  await get(b,{action:"room_rotate",id},403);
  const rotated=(await get(a,{action:"room_rotate",id})).rooms[0];
  assert.notEqual(rotated.link,room.link);
  await get(b,{action:"room_join",link:room.link},409);
  await get(a,{action:"room_admin",id,target:b.account_id,enabled:true});
  assert.equal((await get(b,{action:"room_rename",id,title:"Ночь"})).rooms[0].title,"Ночь");
  await get(b,{action:"room_delete",id},403);
  const live={id,key:"X".repeat(43)};
  assert.equal((await get(b,{live})).rooms[0].count,1);
  assert.equal((await get(b2)).rooms[0].count,1);
  assert.equal((await get(a,{live:{id,key:"Y".repeat(43)}})).rooms[0].members[0].key,live.key);
  assert.equal((await get(b,{live:null})).rooms[0].count,1);
  assert.equal((await get(a,{live:null})).rooms[0].count,0);
  assert.equal((await get(b,{action:"room_forget",id})).rooms.length,0);
  assert.equal((await get(b,{live})).liveError,id);
  assert.equal((await get(a,{action:"room_delete",id})).rooms.length,0);
  console.log("OK: permanent rooms, owner/admin, link rotation, multi-device list, presence, departure and removal");
  if(process.argv[2]){
    const dir=mkdtempSync(join(tmpdir(),"zv-mail-"));
    mailbox=join(dir,"test");
    try {
      const {stdout}=await promisify(execFile)(process.argv[2],["--ignored","--exact","account::tests::local_registration"],{
        env:{...process.env,ZV_TEST_INBOX:mailbox,ZV_TEST_PORT:(await mf.ready).port},timeout:30000
      });
      assert.match(stdout,/1 passed/);
      console.log("OK: Rust client → local Worker → D1");
    }finally{
      try{unlinkSync(mailbox);}catch{}
      rmdirSync(dir);
    }
  }
  console.log("OK: signup, login, isolation, replay, race, limits, expiry, logout and cleanup (local D1, intercepted mail)");
}finally{await mf.dispose();}
