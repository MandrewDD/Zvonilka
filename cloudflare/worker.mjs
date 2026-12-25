import { DurableObject } from "cloudflare:workers";

export default {
  async fetch(req, env) {
    const path = new URL(req.url).pathname;
    if (path === "/health") return new Response("zvonilka-v1");
    const id = req.headers.get("Sec-WebSocket-Protocol") || "";
    if (!["/v1/host", "/v1/guest"].includes(path) ||
        req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        !/^zv1-[a-zA-Z0-9_-]{43}$/.test(id)) return new Response(null, { status: 400 });
    const key = req.headers.get("CF-Connecting-IP") || "local";
    if (!(await env.CONNECT_LIMIT.limit({key})).success) return new Response(null, { status: 429 });
    return env.ROOMS.getByName(id).fetch(req);
  }
};

// Only two sockets. The room ID is a keyed hash. No invitation, key or audio is written to storage.
export class Room extends DurableObject {
  fetch(req) {
    const role = new URL(req.url).pathname.split("/").pop();
    const [host] = this.ctx.getWebSockets("host");
    if (role === "host" ? this.ctx.getWebSockets().length !== 0 :
        !host || host.readyState !== 1 || host.deserializeAttachment().paired ||
        Date.now() - host.deserializeAttachment().since > 600000)
      return new Response(null, { status: 409 });

    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server, [role]);
    if (host) host.serializeAttachment({ paired: true });
    server.serializeAttachment({ paired: !!host, since: Date.now() });
    return new Response(null, { status: 101, webSocket: client,
      headers: { "Sec-WebSocket-Protocol": req.headers.get("Sec-WebSocket-Protocol") } });
  }

  webSocketMessage(ws, message) {
    const [peer] = this.ctx.getWebSockets().filter(s => s !== ws);
    if (!peer || peer.readyState !== 1) return ws.close(1008, "No peer");
    if (typeof message === "string") {
      if (message.length > 100 || !/^(?:zvr_[a-zA-Z0-9_-]{51}|relay-[a-zA-Z0-9_-]{43})$/.test(message))
        return ws.close(1008, "Invalid signal");
    } else if (message.byteLength < 13 || message.byteLength > 1472 ||
               new Uint8Array(message)[0] < 20 || new Uint8Array(message)[0] > 25) {
      return ws.close(1008, "Invalid datagram");
    }
    const now = Date.now();
    this.rates ??= new WeakMap();
    let rate = this.rates.get(ws);
    if (!rate || now - rate.since >= 1000) this.rates.set(ws, rate = { since: now, count: 0 });
    if (++rate.count > 120) return ws.close(1008, "Rate limit");
    peer.send(message);
  }

  webSocketClose(ws) {
    for (const peer of this.ctx.getWebSockets()) {
      if (peer !== ws && peer.readyState === 1) peer.close(1000, "Peer left");
    }
    if (ws.readyState === 2) ws.close(1000);
  }
  webSocketError(ws) { this.webSocketClose(ws); }
}
