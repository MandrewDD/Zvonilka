package org.zvonilka.app;

import android.app.*;
import android.content.*;
import android.os.*;
import com.google.firebase.messaging.FirebaseMessaging;
import java.util.concurrent.*;
import org.json.*;

// One queue for both the call service and UI. Never wait for the account service on an audio thread.
final class Social {
    private static final ExecutorService queue=Executors.newSingleThreadExecutor();
    private static final int NOTICE=868;
    private static long next;
    static volatile boolean visible;
    static volatile long renew;
    private static volatile boolean busy;
    private static volatile boolean savedCall;
    private static volatile String lastLink;
    static JSONObject room(){
        String link=CallService.link;
        if(link==null||!link.startsWith("zvonilka://room/"))return null;
        JSONArray list=snapshot.optJSONArray("rooms");
        if(list!=null)for(int i=0;i<list.length();i++){
            JSONObject row=list.optJSONObject(i);
            if(link.startsWith("zvonilka://room/"+row.optString("id")+"/"))return row;
        }
        return null;
    }
    static void visibility(boolean value){
        visible=value;
        if(!visible && CallService.link==null)Native.watch("","");
    }
    private static boolean polling;
    static volatile Chats chats;
    static volatile String chatFailure;
    private static volatile String push;
    private static volatile long expires;
    private static volatile JSONObject snapshot=new JSONObject();

    static boolean signed(Context ctx){
        return Native.accounts()&&ctx.getSharedPreferences("account",0).contains("data");
    }
    static JSONObject current(){
        if(SystemClock.elapsedRealtime()>expires)return null;
        return snapshot;
    }
    static void reset(Context ctx){
        Native.watch("","");
        if(savedCall&&!signed(ctx))ctx.stopService(new Intent(ctx,CallService.class));
        snapshot=new JSONObject();next=0;chats=null;chatFailure=null;
        clearAlerts(ctx,true,true);
    }
    static void subscribe(Context ctx){
        if(!signed(ctx))return;
        Context c=ctx.getApplicationContext();
        FirebaseMessaging.getInstance().getToken().addOnSuccessListener(t->register(c,t));
    }
    static void register(Context ctx,String value){
        push=value;
        if(signed(ctx))new Handler(Looper.getMainLooper()).post(()->tick(ctx,true));
    }
    static void tick(Context ctx,boolean force){
        if(force)next=0;
        long now=SystemClock.elapsedRealtime();
        if(polling||!signed(ctx))return;
        int flags=Native.events();
        if(now<next&&(flags&2)==0&&java.util.Objects.equals(lastLink,CallService.link))return;
        polling=true;
        Chats chat=chats;
        next=now+(chat!=null&&chat.active()?2000:busy||now<renew?10000:(flags&1)!=0?(savedCall?45000:900000):12000);
        submit(ctx,null,null);
    }
    static void change(MainActivity activity,JSONObject cmd,java.util.function.Consumer<Boolean> done){
        Chats expected=chats;
        queue.execute(()->{
            boolean ok=false;
            try{
                if(expected!=null&&expected==chats&&expected.matches(Account.read(activity))){
                    expected.change(cmd);ok=true;
                }
            }catch(Exception ignored){}
            final boolean success=ok;
            activity.runOnUiThread(()->{
                if(!activity.isDestroyed())done.accept(success);
                if(success&&!"read".equals(cmd.optString("op")))tick(activity,true);
            });
        });
    }
    static void wake(Context ctx,boolean chat){
        if(!signed(ctx))return;
        try{queue.submit(()->{
            sync(ctx,null,null,true);
            // A cold process first learns which account owns the encrypted
            // cache. Register its key, then acknowledge only committed data.
            if(chat&&chats!=null){
                sync(ctx,null,null,true);
                if(chats!=null&&chats.outgoing().optJSONArray("acks").length()>0)sync(ctx,null,null,true);
            }
        }).get(9,TimeUnit.SECONDS);}
        catch(Exception ignored){}
    }
    static void submit(Context ctx,JSONObject action,MainActivity owner){
        Context c=ctx.getApplicationContext();
        queue.execute(()->{
            sync(c,action,owner,false);
            if(action==null)new Handler(Looper.getMainLooper()).post(()->polling=false);
        });
    }
    private static void sync(Context c,JSONObject action,MainActivity owner,boolean wake){
        try{
            String token=Account.read(c);
            if(token==null)return;
            JSONObject data=action==null?new JSONObject():action;
            if(!wake){
                String link=CallService.link;
                String state=Native.state();
                JSONObject room=state==null?new JSONObject():new JSONObject(state);
                lastLink=link;
                savedCall=room.optJSONObject("live")!=null;
                data.put("directory",true).put("live",room.opt("live")==null?JSONObject.NULL:room.opt("live"));
                data.put("room",room.optString("room",""));
                data.put("pairs",room.has("pairs")?room.getJSONArray("pairs"):new JSONArray());
                if(!data.has("name"))data.put("name",c.getSharedPreferences("voice",0).getString("name",""));
                if("invite".equals(data.optString("action"))){
                    renew=SystemClock.elapsedRealtime()+120000;
                    if(link==null||(!CallService.host&&!savedCall)||!link.equals(data.optString("link")))throw new IllegalStateException();
                }
            }
            Chats current=chats;
            if(current!=null&&current.matches(token))data.put("chat",current.outgoing());
            String registration=push;
            if(registration!=null)data.put("push",registration);
            JSONObject request=new JSONObject().put("op","sync").put("token",token).put("data",data);
            JSONObject result=new JSONObject(Native.account(request.toString()));
            if(!token.equals(Account.read(c)))return;
            if("signed_out".equals(result.optString("kind"))){
                Native.watch("","");
                if(savedCall)c.stopService(new Intent(c,CallService.class));
                c.getSharedPreferences("account",0).edit().clear().apply();
                reset(c);return;
            }
            if(!"synced".equals(result.optString("kind"))){
                new Handler(Looper.getMainLooper()).post(()->next=Math.min(next,SystemClock.elapsedRealtime()+12000));
                if(owner!=null)owner.socialResult(result.optString("message","Повторите позже"),"");
                return;
            }
            if(registration!=null&&registration.equals(push))push=null;
            JSONObject view=result.getJSONObject("data");
            if(view.optBoolean("more_avatars"))new Handler(Looper.getMainLooper()).post(()->next=0);
            String failed=view.optString("liveError","");
            if(!failed.isEmpty()&&CallService.link!=null&&CallService.link.startsWith("zvonilka://room/"+failed+"/")){
                CallService.lastMessage="Комната заполнена или доступ закрыт";
                c.stopService(new Intent(c,CallService.class));
            }
            String joined=view.isNull("joined")?"":view.getString("joined");
            view.remove("joined");
            try{
                if(current==null||!current.matches(token)){
                    current=new Chats(c,view.getString("me"),token);
                    if(!token.equals(Account.read(c)))return;
                    chats=current;
                    new Handler(Looper.getMainLooper()).post(()->next=0);
                }
                if(visible||CallService.link!=null)Native.watch(token,current.outgoing().optString("key"));
                JSONArray before=current.lines();
                current.merge(view.optJSONObject("chat"));
                if(before!=current.lines()&&token.equals(Account.read(c)))messages(c,current,before,current.lines());
                if(!wake){
                busy=view.getJSONArray("invites").length()>0||data.optJSONArray("pairs").length()>0;
                long delay=current.active()?2000:busy||SystemClock.elapsedRealtime()<renew?10000:savedCall||current.pending()?45000:0;
                if(delay>0)new Handler(Looper.getMainLooper()).post(()->next=Math.min(next,SystemClock.elapsedRealtime()+delay));
                }
                chatFailure=view.isNull("chat")&&data.has("chat")?"Чат временно недоступен":null;
            }catch(Exception unavailable){chatFailure="Не удалось открыть историю чата";}
            view.remove("chat");
            if(!wake)expires=SystemClock.elapsedRealtime()+(busy?27000:990000);
            if(!wake){
                snapshot=view;
                JSONObject active=room();
                if(active!=null)CallService.link=active.optString("link",CallService.link);
            }
            if(owner!=null)owner.socialResult(joined.isEmpty()?"Готово":"",joined);
            notify(c,view.getJSONArray("invites"));
        }catch(Exception e){
            if(owner!=null)owner.socialResult("Не удалось выполнить действие","");
        }
    }
    static boolean quiet(Context c,String id){return c.getSharedPreferences("voice",0).getBoolean("quiet."+id,false);}
    static boolean enabled(Context c,String key,String id){
        return c.getSharedPreferences("voice",0).getBoolean(key,true)&&!quiet(c,id);
    }
    static void clearAlerts(Context c,boolean messages,boolean invites){
        NotificationManager m=c.getSystemService(NotificationManager.class);
        if(invites)m.cancel(NOTICE);
        if(messages)for(android.service.notification.StatusBarNotification n:m.getActiveNotifications())
            if(n.getId()==869)m.cancel(n.getTag(),869);
    }
    static void silence(Context c,String id,boolean quiet){
        c.getSharedPreferences("voice",0).edit().putBoolean("quiet."+id,quiet).apply();
        if(quiet){
            c.getSystemService(NotificationManager.class).cancel(id,869);
            try{JSONArray inv=snapshot.optJSONArray("invites");notify(c,inv==null?new JSONArray():inv);}catch(Exception ignored){}
        }
    }
    private static Notification.Builder alert(Context c,boolean chat,String peer,String name){
        String channel=chat?"messages_quiet":"invitations_quiet";
        NotificationChannel ch=new NotificationChannel(channel,chat?"Сообщения":"Приглашения",NotificationManager.IMPORTANCE_HIGH);
        ch.setSound(null,null);ch.enableVibration(false);
        c.getSystemService(NotificationManager.class).createNotificationChannel(ch);
        Intent intent=new Intent(c,MainActivity.class).setAction(chat?"chat."+peer:"invites");
        PendingIntent open=PendingIntent.getActivity(c,chat?869:NOTICE,intent,PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Builder(c,channel).setSmallIcon(R.drawable.icon)
            .setContentTitle(chat?"Новое сообщение":"Приглашение в комнату").setContentText(name)
            .setOnlyAlertOnce(!chat).setCategory(chat?Notification.CATEGORY_MESSAGE:Notification.CATEGORY_CALL)
            .setVisibility(Notification.VISIBILITY_PRIVATE).setContentIntent(open).setAutoCancel(true);
    }
    static void messages(Context c,Chats store,JSONArray before,JSONArray after){
        NotificationManager m=c.getSystemService(NotificationManager.class);
        if(!m.areNotificationsEnabled())return;
        java.util.Set<String> seen=new java.util.HashSet<>(),unread=new java.util.HashSet<>(),old=new java.util.HashSet<>();
        for(int i=0;i<before.length();i++){
            JSONObject l=before.optJSONObject(i);
            if(!l.optBoolean("mine"))seen.add(l.optString("peer")+l.optString("id"));
            if(l.optBoolean("unread"))old.add(l.optString("peer"));
        }
        java.util.Map<String,String> alerts=new java.util.HashMap<>();
        for(int i=0;i<after.length();i++){
            JSONObject l=after.optJSONObject(i);
            String peer=l.optString("peer");
            if(!l.optBoolean("unread")||l.optBoolean("deleted"))continue;
            unread.add(peer);
            if(!seen.contains(peer+l.optString("id"))&&!store.focused(peer)&&enabled(c,"notifyChat",peer))
                alerts.put(peer,l.optString("name"));
        }
        for(String peer:old)if(!unread.contains(peer))m.cancel(peer,869);
        for(String peer:alerts.keySet())m.notify(peer,869,alert(c,true,peer,alerts.get(peer)).build());
    }
    private static void notify(Context c,JSONArray invites)throws JSONException{
        NotificationManager m=c.getSystemService(NotificationManager.class);
        for(int i=0;i<invites.length();i++){
            JSONObject v=invites.getJSONObject(i);
            if(!enabled(c,"notifyInvites",v.optString("sender"))||!m.areNotificationsEnabled())continue;
            m.notify(NOTICE,alert(c,false,"",v.getString("name")).setTimeoutAfter(1000L*v.getInt("ttl")).build());
            return;
        }
        m.cancel(NOTICE);
    }
}
