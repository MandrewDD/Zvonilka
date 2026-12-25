// Private, time-limited pilot. Only a digest of the local test pass is deployed.
const unavailable = status => new Response(null, {status, headers: {"Cache-Control":"no-store"}});
const utf8 = new TextEncoder();
const signData = (room, minute) => utf8.encode("guest/v1/" + room + "/" + minute);

export default {
  async fetch(req, env) {
    if (req.method !== "POST" || new URL(req.url).pathname !== "/v1/ice") return unavailable(404);
    if (!(Number(env.END_MS) > Date.now())) return unavailable(410);
    const auth = req.headers.get("Authorization") || "";
    const room = req.headers.get("X-Turn-Room") || "";
    if (!/^zv1-[A-Za-z0-9_-]{43}$/.test(room)) return unavailable(403);
    const host = /^Bearer [a-f0-9]{64}$/.test(auth);
    if (!host && !/^Bearer [A-Za-z0-9_-]{43}$/.test(auth)) return unavailable(403);
    const mac = await crypto.subtle.importKey("raw", utf8.encode(env.GUEST_SIGNING_KEY),
      {name:"HMAC",hash:"SHA-256"},false,["sign","verify"]);
    const minute = Math.floor(Date.now()/60000);
    if (host) {
      const bytes = await crypto.subtle.digest("SHA-256", utf8.encode(auth.slice(7)));
      const hex = Array.from(new Uint8Array(bytes), n => n.toString(16).padStart(2,"0")).join("");
      if (hex !== env.PASS_HASH) return unavailable(403);
    } else {
      const encoded = auth.slice(7).replace(/-/g, "+").replace(/_/g, "/") + "=";
      const proof = Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
      if (!await crypto.subtle.verify("HMAC",mac,proof,signData(room,minute)) &&
          !await crypto.subtle.verify("HMAC",mac,proof,signData(room,minute-1))) return unavailable(403);
    }
    if (!(await env.ISSUE_LIMIT.limit({key:"pilot"})).success) return unavailable(429);
    const key = JSON.parse(env.TURN_KEY);
    const res = await fetch("https://rtc.live.cloudflare.com/v1/turn/keys/" +
      encodeURIComponent(key.uid) + "/credentials/generate-ice-servers", {
      method:"POST", redirect:"manual", headers:{"Content-Type":"application/json", Authorization:"Bearer " + key.secret},
      body:JSON.stringify({ttl:1800})
    });
    if (!res.ok) return unavailable(502);
    const servers = (await res.json()).iceServers;
    const config = (Array.isArray(servers) ? servers : [servers]).find(s => s?.username && s.credential);
    if (!config) return unavailable(503);
    const ticket = host ? btoa(String.fromCharCode(...new Uint8Array(
      await crypto.subtle.sign("HMAC",mac,signData(room,Math.floor(Date.now()/60000))))))
      .replace(/\+/g,"-").replace(/\//g,"_").replace(/=+$/,"") : undefined;
    return Response.json({username:config.username,credential:config.credential,ticket},
      {headers:{"Cache-Control":"no-store"}});
  }
};
