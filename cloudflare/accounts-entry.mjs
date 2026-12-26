import {DurableObject} from "cloudflare:workers";
export {default} from "./accounts.mjs";

// A rendezvous point per recipient. Only short-lived encrypted packets,
// delivery receipts and device public keys. Losing the object is safe:
// the sender owns the outbox until a recipient saves and acknowledges.
export class ChatBox extends DurableObject {
  devices=new Map();
  pending=new Map();
  receipts=new Map();

  prune(now){
    for(const entries of [this.devices,this.pending,this.receipts]){
      for(const [id,v] of entries)if(v.until<=now)entries.delete(id);
    }
  }

  poll(device,key,acks,now){
    this.prune(now);
    if(this.devices.size>=12&&!this.devices.has(device))this.devices.delete(this.devices.keys().next().value);
    this.devices.set(device,{key,until:now+24});
    for(const a of acks){
      const k=a.from+":"+a.id;
      const item=this.pending.get(k);
      if(!item||item.dest!==key||item.device!==device)continue;
      this.pending.delete(k);
      this.receipts.set(k,{until:now+90});
      if(this.receipts.size>512)this.receipts.delete(this.receipts.keys().next().value);
    }
    const inbox=[];
    for(const p of this.pending.values()){
      if(p.device===device&&p.dest===key)inbox.push({from:p.from,name:p.name,id:p.id,body:p.body,key:p.key});
      if(inbox.length>=12)break;
    }
    return inbox;
  }

  deliver(from,name,key,ids,packets,now){
    this.prune(now);
    const delivered=ids.filter(id=>this.receipts.has(from+":"+id));
    const devices=Array.from(this.devices.entries()).sort((a,b)=>b[1].until-a[1].until);
    for(const packet of packets){
      const {id,dest,body}=packet;
      const k=from+":"+id;
      if(this.receipts.has(k)||this.pending.has(k)||this.pending.size>=96)continue;
      const receiver=devices.find(([,d])=>d.key===dest);
      if(!receiver)continue;
      const device=receiver[0];
      this.pending.set(k,{device,from,name,key,dest,body,id,until:now+18});
    }
    return {key:devices[0]?.[1].key||"",delivered};
  }
}
