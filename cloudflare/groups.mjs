import { DurableObject } from "cloudflare:workers";

export default {
  async fetch(req, env) {
    const path = new URL(req.url).pathname;
    if (path === "/health") return new Response("zvonilka-groups-v1");
    const id = req.headers.get("Sec-WebSocket-Protocol") || "";
    if (!["/v1/host", "/v1/guest"].includes(path) ||
        req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        !/^zv1-[a-zA-Z0-9_-]{43}$/.test(id)) return new Response(null, {status:400});
    const key = req.headers.get("CF-Connecting-IP") || "local";
    if (!(await env.CONNECT_LIMIT.limit({key})).success) return new Response(null, {status:429});
    return env.ROOMS.getByName(id).fetch(req);
  }
};

// Each client pairs with its own host socket. Never broadcast DTLS records.
export class Room extends DurableObject {
  fetch(req) {
    const role = new URL(req.url).pathname.endsWith("/host") ? "host" : "guest";
    const other = role === "host" ? "guest" : "host";
    const sockets = this.ctx.getWebSockets(role);
    if (sockets.length >= 12) return new Response(null, {status:429});
    const peer = this.ctx.getWebSockets(other).find(s =>
      s.readyState === 1 && !s.deserializeAttachment().partner);
    const [client, server] = Object.values(new WebSocketPair());
    const id = crypto.randomUUID();
    this.ctx.acceptWebSocket(server,[role,id]);
    const info = peer?.deserializeAttachment();
    server.serializeAttachment({id,partner:info?.id});
    if (peer) {
      peer.serializeAttachment({id:info.id,partner:id});
      peer.send("ready");
      server.send("ready");
    }
    return new Response(null,{status:101,webSocket:client,
      headers:{"Sec-WebSocket-Protocol":req.headers.get("Sec-WebSocket-Protocol")}});
  }
  peer(ws) {
    const id = ws.deserializeAttachment()?.partner;
    if (id) return this.ctx.getWebSockets(id)[0];
  }
  webSocketMessage(ws, data) {
    const now = Date.now();
    this.rates ??= new WeakMap();
    let rate = this.rates.get(ws);
    if (!rate || now - rate.since >= 1000) this.rates.set(ws, rate = {since:now,n:0});
    if (++rate.n > 120) return ws.close(1008, "Rate limit");
    if (data === "ping") {
      if (!ws.deserializeAttachment().partner) ws.send("pong");
      return;
    }
    const peer = this.peer(ws);
    if (!peer || peer.readyState !== 1) return ws.close(1008,"Unpaired");
    if (typeof data === "string") {
      if (data.length > 100 || !/^(?:zvr_[a-zA-Z0-9_-]{51}|relay-[a-zA-Z0-9_-]{43})$/.test(data))
        return ws.close(1008,"Invalid signal");
    } else if (data.byteLength < 13 || data.byteLength > 1472 ||
               new Uint8Array(data)[0] < 20 || new Uint8Array(data)[0] > 25) {
      return ws.close(1008,"Invalid record");
    }
    peer.send(data);
  }
  webSocketClose(ws) {
    const peer = this.peer(ws);
    if (peer?.readyState === 1) peer.close(1000,"Peer left");
    if (ws.readyState === 2) ws.close(1000);
  }
  webSocketError(ws) { this.webSocketClose(ws); }
}
