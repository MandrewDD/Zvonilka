// Directory only. No voice, private peer keys or host election here.
const prefix="zvonilka://room/";
const valid=x=>typeof x==="string"&&/^[a-f0-9]{32}$/.test(x);
const key=x=>typeof x==="string"&&/^[\w-]{43}$/.test(x);
const nonce=()=>crypto.randomUUID().replaceAll("-","");
const title=x=>typeof x==="string"?Array.from(x.trim().replace(/[\p{Cc}\p{Cf}]/gu,"")).slice(0,32).join(""):"";
const failure=(error,status=409)=>Response.json({error},{status,headers:{"Cache-Control":"no-store"}});
export async function saved(env,me,device,x,now,ctx){
  const q=(sql,...args)=>env.DB.prepare(sql).bind(...args);
  const notify=new Set();
  async function changed(id){
    const members=await q("SELECT account FROM members WHERE room=?",id).all();
    for(const {account} of members.results)notify.add(account);
  }
  let joined=null;
  let id=x.id;
  const action=x.action;
  if(action==="room_create"){
    if(!title(x.title))return failure("room_title",400);
    id=nonce();
    const [result]=await env.DB.batch([
      q("INSERT INTO rooms SELECT ?,?,?,?,? WHERE (SELECT COUNT(*) FROM members WHERE account=?)<40",id,me,title(x.title),nonce(),now,me),
      q("INSERT INTO members(room,account) SELECT id,owner FROM rooms WHERE id=?",id)
    ]);
    if(!result.meta.changes)return failure("room_limit");
    joined=id;
    notify.add(me);
  }else if(action==="room_join"){
    const match=typeof x.link==="string"&&/^zvonilka:\/\/room\/([a-f0-9]{32})\/([a-f0-9]{32})$/.exec(x.link);
    if(!match)return failure("room_link");
    id=match[1];
    const inserted=await q(`INSERT OR IGNORE INTO members(room,account)
      SELECT id,? FROM rooms WHERE id=? AND invite=? AND (SELECT COUNT(*) FROM members WHERE account=?)<40
      AND (SELECT COUNT(*) FROM members WHERE room=?)<32`,me,id,match[2],me,id).run();
    if(!inserted.meta.changes&&!await q("SELECT 1 FROM members m JOIN rooms r ON r.id=m.room WHERE room=? AND account=? AND invite=?",id,me,match[2]).first())return failure("room_link");
    joined=id;
    if(inserted.meta.changes)await changed(id);
  }else if(action?.startsWith("room_")){
    if(!valid(id))return failure("room_link");
    const role=await q("SELECT owner,admin FROM rooms JOIN members ON id=room WHERE id=? AND account=?",id,me).first();
    if(!role)return failure("room_denied",403);
    const own=role.owner===me;
    if(action==="room_enter")joined=id;
    else{
      if(!own&&!role.admin&&action!=="room_forget")return failure("room_denied",403);
      await changed(id);
      if(action==="room_rename"&&title(x.title))await q("UPDATE rooms SET title=? WHERE id=?",title(x.title),id).run();
      else if(action==="room_rotate")await q("UPDATE rooms SET invite=? WHERE id=?",nonce(),id).run();
      else if(action==="room_admin"&&own&&valid(x.target)&&x.target!==me)await q("UPDATE members SET admin=? WHERE room=? AND account=?",x.enabled===true?1:0,id,x.target).run();
      else if(action==="room_delete"&&own)await q("DELETE FROM rooms WHERE id=? AND owner=?",id,me).run();
      else if(action==="room_forget"&&!own)await q("DELETE FROM members WHERE room=? AND account=?",id,me).run();
      else return failure("room_denied",403);
    }
  }
  // One live room per signed-in device. Reserve a place atomically even for concurrent joins.
  let liveError="";
  if(x.live!==undefined){
    const v=x.live;
    if(v!==null&&(!valid(v?.id)||!key(v?.key)))return failure("invalid",400);
    const old=await q("SELECT room,pub,until FROM presence WHERE device=?",device).first();
    if(old&&(!v||old.room!==v.id||old.pub!==v.key)){
      await q("DELETE FROM presence WHERE device=? AND pub=?",device,old.pub).run();
      await changed(old.room);
    }
    if(v){
      if(old?.room===v.id&&old.pub===v.key&&old.until>now){
        if(old.until<now+65)await q("UPDATE presence SET until=? WHERE device=? AND pub=?",now+120,device,v.key).run();
      }else{
        const result=await q(`INSERT OR IGNORE INTO presence(room,account,device,pub,until)
          SELECT room,account,?,?,? FROM members WHERE room=? AND account=?
          AND (SELECT count(*) FROM presence WHERE room=? AND until>?)<10
          ON CONFLICT(device) DO UPDATE SET until=excluded.until WHERE pub=excluded.pub AND room=excluded.room`,device,v.key,now+120,v.id,me,v.id,now).run();
        if(result.meta.changes)await changed(v.id);
        else liveError=v.id;
      }
    }
  }
  for(const user of notify)if(ctx)ctx.waitUntil(env.CHAT.getByName(user).changed(user===me?device:""));
  const [rooms,people]=await env.DB.batch([
    q(`SELECT r.id,r.title,r.owner,r.invite,m.admin FROM members m JOIN rooms r ON r.id=m.room
       WHERE m.account=? ORDER BY r.owner=? DESC,r.created,r.id`,me,me),
    q(`SELECT m.room,m.account AS id,p.name,m.admin,l.pub,l.seq FROM members mine JOIN members m ON m.room=mine.room
       JOIN profiles p ON p.account=m.account LEFT JOIN presence l ON l.room=m.room AND l.account=m.account AND l.until>?
       WHERE mine.account=? ORDER BY l.seq IS NULL,l.seq,p.name`,now,me)
  ]);
  const items=rooms.results.map(({invite,...r})=>{
    const members=people.results.filter(p=>p.room===r.id);
    return {...r,link:prefix+r.id+"/"+invite,count:members.filter(p=>p.pub).length,
      members:r.id===x.live?.id||r.id===joined||r.id===x.inspect?members.map(p=>({id:p.id,name:p.name,admin:p.admin,key:p.pub||""})):[]};
  });
  return {rooms:items,joined:items.find(r=>r.id===joined)?.link||null,liveError};
}
