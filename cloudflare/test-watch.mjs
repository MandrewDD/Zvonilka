import {Miniflare,convertV4MiniflareOptions} from "miniflare";
import {readFileSync} from "node:fs";
import assert from "node:assert/strict";
const mf=new Miniflare(convertV4MiniflareOptions({
 modules:[{path:"https.mjs",type:"ESModule",contents:readFileSync(new URL("https.mjs",import.meta.url),"utf8")}],
 durableObjects:{SIGNALS:{className:"Mailbox",useSQLite:true}},
 compatibilityDate:"2026-03-01",ratelimits:{LIMIT:{namespace_id:"45834",simple:{limit:360,period:60}}}
}));
try{
 const headers={"X-Zv-Room":"X".repeat(43)};
 const ws=(await mf.dispatchFetch("https://local.test/v1/watch",{headers:{...headers,Upgrade:"websocket"}})).webSocket;
 ws.accept();
 const event=new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>reject(Error("Missing offer event")),2000);
   ws.addEventListener("message",e=>{clearTimeout(timer);resolve(e.data)});
 });
 const post=body=>mf.dispatchFetch("https://local.test/v1/signal",{method:"POST",headers,body:JSON.stringify(body)});
 const id="a".repeat(22),data="b".repeat(107);
 assert.equal((await post({op:"offer",id,data})).status,200);
 assert.equal(await event,"sync");
 assert.deepEqual(await (await post({op:"poll"})).json(),{id,data});
 ws.close();
 console.log("OK: HTTPS-only guest wakes subscribed host");
}finally{await mf.dispose()}
