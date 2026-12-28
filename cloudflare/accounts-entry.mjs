import {DurableObject} from "cloudflare:workers";
export {default} from "./accounts.mjs";

// A rendezvous point per recipient. Only short-lived encrypted packets,
// delivery receipts and device public keys. Losing the object is safe:
// the sender owns the outbox until a recipient saves and acknowledges.
export class ChatBox extends DurableObject {
  devices=new Map();
  pending=new Map();
  receipts=new Map();
  // Coalesce retries until a sleeping device supplies a key. A new
  // encrypted packet gets its own wake so a cold start need not poll.
  wakeAfter=0;
  packetWakeAfter=0;

  fetch(request){
    const device=request.headers.get("X-Device");
    if(!device||request.headers.get("Upgrade")!=="websocket")return new Response(null,{status:400});
    this.revoke(device);
    if(this.ctx.getWebSockets().length>=16)return new Response(null,{status:429});
    const [client,server]=Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server,[device]);
    server.serializeAttachment({device,key:request.headers.get("X-Key"),expires:Number(request.headers.get("X-Expiry"))});
    return new Response(null,{status:101,webSocket:client});
  }
  revoke(device){
    for(const ws of this.ctx.getWebSockets(device))ws.close(1000,"Session changed");
    this.devices.delete(device);
  }
  webSocketMessage(ws){ws.close(1008,"Read only");}
  webSocketClose(ws,code,reason){if(ws.readyState===2)ws.close(1000);}
  sockets(now){
    const open=[];
    for(const ws of this.ctx.getWebSockets()){
      if(ws.readyState!==1)continue;
      const info=ws.deserializeAttachment();
      if(info.expires<=now){ws.close(1000,"Expired");continue;}
      open.push({ws,...info});
    }
    return open;
  }
  changed(except){
    for(const {device,ws} of this.sockets(Math.floor(Date.now()/1000))){
      if(device!==except)try{ws.send("sync");}catch{}
    }
  }
  prune(now){
    for(const entries of [this.devices,this.pending,this.receipts]){
      for(const [id,v] of entries)if(v.until<=now)entries.delete(id);
    }
  }

  poll(device,key,acks,now,images=false){
    this.prune(now);
    if(this.devices.size>=12&&!this.devices.has(device))this.devices.delete(this.devices.keys().next().value);
    this.devices.set(device,{key,until:now+24});
    for(const a of acks){
      const k=a.from+":"+a.id;
      const item=this.pending.get(k);
      if(!item||item.dest!==key||item.device!==device)continue;
      this.pending.delete(k);
      this.receipts.set(k,{until:now+90,dest:item.dest});
      if(this.receipts.size>512)this.receipts.delete(this.receipts.keys().next().value);
    }
    const inbox=[];
    for(const p of this.pending.values()){
      if(p.device!==device||p.dest!==key||p.photo&&!images)continue;
      inbox.push({from:p.from,name:p.name,id:p.id,body:p.body,key:p.key,photo:p.photo});
      if(p.photo)break;
      if(inbox.length>=12)break;
    }
    return inbox;
  }

  deliver(from,name,key,ids,packets,now){
    this.prune(now);
    const delivered=ids.filter(id=>this.receipts.has(from+":"+id));
    // Socket attachments survive hibernation, unlike the volatile packet queue.
    const live=this.sockets(now);
    for(const {device,key} of live)if(key&&!this.devices.has(device))this.devices.set(device,{key,until:now+1});
    const devices=Array.from(this.devices.entries()).sort((a,b)=>b[1].until-a[1].until);
    const confirmed=Object.fromEntries(delivered.map(id=>[id,this.receipts.get(from+":"+id).dest]));
    let queuedOffline=false,missingDevice=false;
    for(const packet of packets){
      if(typeof packet.replaces==="string"&&/^[a-f0-9]{32}$/.test(packet.replaces)){
        this.pending.delete(from+":"+packet.replaces);
      }
      const {id,dest,body}=packet;
      const k=from+":"+id;
      if(this.receipts.has(k)||this.pending.has(k)||this.pending.size>=96)continue;
      const receiver=devices.find(([,d])=>d.key===dest);
      if(!receiver){missingDevice=true;continue;}
      const device=receiver[0];
      if(!live.some(s=>s.device===device&&s.key===dest))queuedOffline=true;
      const photo=packet.photo;
      if(photo&&Array.from(this.pending.values()).filter(p=>p.photo).length>=3)continue;
      this.pending.set(k,{device,from,name,key,dest,body,id,photo,until:now+(photo?60:18)});
    }
    for(const {ws,device} of live)if(packets.some(p=>this.pending.get(from+":"+p.id)?.device===device)){
      try{ws.send("sync");}catch{}
    }
    const keyOut=devices[0]?.[1].key||"";
    const needKey=!keyOut&&ids.some(id=>!delivered.includes(id));
    const wake=((needKey||missingDevice)&&now>=this.wakeAfter)||
      (queuedOffline&&now>=this.packetWakeAfter);
    if(wake){
      this.wakeAfter=now+45;
      if(queuedOffline)this.packetWakeAfter=now+2;
    }
    const held=ids.filter(id=>this.pending.get(from+":"+id)?.photo);
    return {key:keyOut,delivered,devices:confirmed,wake,held};
  }
}
