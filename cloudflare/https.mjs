import { DurableObject } from "cloudflare:workers";

const response = (data, status = 200) => Response.json(data, {
  status, headers: { "Cache-Control": "no-store" }
});
const encoded = (s, length) => typeof s === "string" && s.length === length && /^[\w-]+$/.test(s);
const valid = x => {
  if (!x || typeof x !== "object") return false;
  if (x.op === "poll") return true;
  if (!encoded(x.id, 22)) return false;
  if (x.op === "offer") return encoded(x.data, 107); // initiator public key + Noise first message
  if (x.op === "answer") return encoded(x.data, 64);
  if (x.op === "read") return true;
  return x.op === "sync" && typeof x.host === "boolean" &&
    [x.seq,x.ack].every(i=>Number.isSafeInteger(i) && i>=0) &&
    Array.isArray(x.frames) && x.frames.length<=16 &&
    x.frames.every(f=>typeof f==="string" && f.length>=35 && f.length<=1500 &&
      /^[\w-]+$/.test(f) && /^Fw[M-P]/.test(f)); // 23,3: encrypted control only
};

export default {
  async fetch(req,env) {
    if (new URL(req.url).pathname==="/v1/watch" && req.headers.get("Upgrade")?.toLowerCase()==="websocket"){
      const key=req.headers.get("X-Zv-Room");
      if(!encoded(key,43))return response(null,400);
      if(!(await env.LIMIT.limit({key:req.headers.get("CF-Connecting-IP")||"local"})).success)return response(null,429);
      return env.SIGNALS.getByName(key).fetch(req);
    }
    if (new URL(req.url).pathname !== "/v1/signal" || req.method !== "POST") return response(null,404);
    const key = req.headers.get("X-Zv-Room");
    if (!encoded(key,43) || !/^\d+$/.test(req.headers.get("Content-Length")||"") ||
        Number(req.headers.get("Content-Length"))>26000) return response(null,400);
    if (!(await env.LIMIT.limit({key:req.headers.get("CF-Connecting-IP")||"local"})).success)
      return response(null,429);
    return env.SIGNALS.getByName(key).fetch(req);
  }
};

// A short-lived rendezvous and two ordered queues. Cursors make a retry
// idempotent even if the client lost the response after a write.
export class Mailbox extends DurableObject {
  async fetch(req) {
    if(req.headers.get("Upgrade")?.toLowerCase()==="websocket"){
      if(this.ctx.getWebSockets().length>=4)return response(null,429);
      const [client,server]=Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server);
      return new Response(null,{status:101,webSocket:client});
    }
    const x=await req.json().catch(()=>null);
    if (!valid(x)) return response(null,400);
    const store=this.ctx.storage, kv=store.kv;
    const now=Date.now();
    let s=kv.get("pair");
    if (s && s.until<=now) s=null;
    if (x.op==="poll") {
      return response(s && !s.answer ? {id:s.id, data:s.offer} : {});
    }
    if (x.op==="offer") {
      if (s?.id===x.id) return response({});
      if (s && !s.answer && s.until>now+12000) return response(null,409);
      const queue=()=>({base:0,frames:[]});
      s={id:x.id,offer:x.data,answer:null,host:queue(),guest:queue(),until:now+24000};
      kv.put("pair",s);
      await store.setAlarm(s.until);
      for(const ws of this.ctx.getWebSockets())try{ws.send("sync");}catch{}
      return response({});
    }
    if (!s || x.id!==s.id) return response(null,410);
    if (x.op==="read") return response({data:s.answer});
    if (x.op==="answer") {
      if (s.answer && s.answer!==x.data) return response(null,409);
      s.answer=x.data;
      s.until=now+90000;
      kv.put("pair",s);
      return response({});
    }
    if (!s.answer) return response(null,409);
    const mine=x.host?s.host:s.guest, peer=x.host?s.guest:s.host;
    const end=mine.base+mine.frames.length;
    if (x.seq>end || x.ack>peer.base+peer.frames.length || x.ack<peer.base)
      return response(null,409);
    const add=x.frames.slice(end-x.seq);
    if (mine.frames.length+add.length>48) return response(null,429);
    const trim=x.ack-peer.base;
    peer.frames.splice(0,trim);
    peer.base=x.ack;
    mine.frames.push(...add);
    if (trim || add.length || s.until-now<45000) {
      s.until=now+90000;
      kv.put("pair",s);
    }
    return response({frames:peer.frames.slice(0,16)});
  }
  webSocketMessage(ws){ws.close(1008,"Read only");}
  webSocketClose(ws){if(ws.readyState===2)ws.close(1000);}
  async alarm() {
    const store=this.ctx.storage;
    const s=store.kv.get("pair");
    if (s && s.until>Date.now()) await store.setAlarm(s.until);
    else store.kv.delete("pair");
  }
}
