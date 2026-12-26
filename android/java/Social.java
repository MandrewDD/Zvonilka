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
        snapshot=new JSONObject();next=0;chats=null;chatFailure=null;
        ctx.getSystemService(NotificationManager.class).cancel(NOTICE);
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
        if(polling||now<next||!signed(ctx))return;
        polling=true;
        Chats chat=chats;next=now+(chat!=null&&chat.active()?2000:6000);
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
                if(success&&"send".equals(cmd.optString("op")))tick(activity,true);
            });
        });
    }
    static void wake(Context ctx){
        if(!signed(ctx))return;
        try{queue.submit(()->sync(ctx,null,null,true)).get(8,TimeUnit.SECONDS);}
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
                data.put("room",room.optString("room",""));
                data.put("pairs",room.has("pairs")?room.getJSONArray("pairs"):new JSONArray());
                if(!data.has("name"))data.put("name",c.getSharedPreferences("voice",0).getString("name",""));
                if("invite".equals(data.optString("action"))){
                    if(link==null||!CallService.host||!link.equals(data.optString("link")))throw new IllegalStateException();
                }
            }
            Chats current=chats;
            if(!wake&&current!=null&&current.matches(token))data.put("chat",current.outgoing());
            String registration=push;
            if(registration!=null)data.put("push",registration);
            JSONObject request=new JSONObject().put("op","sync").put("token",token).put("data",data);
            JSONObject result=new JSONObject(Native.account(request.toString()));
            if(!token.equals(Account.read(c)))return;
            if("signed_out".equals(result.optString("kind"))){
                c.getSharedPreferences("account",0).edit().clear().apply();
                reset(c);return;
            }
            if(!"synced".equals(result.optString("kind"))){
                if(owner!=null)owner.socialResult(result.optString("message","Повторите позже"),"");
                return;
            }
            if(registration!=null&&registration.equals(push))push=null;
            JSONObject view=result.getJSONObject("data");
            String joined=view.isNull("joined")?"":view.getString("joined");
            view.remove("joined");
            if(!wake)try{
                if(current==null||!current.matches(token)){
                    current=new Chats(c,view.getString("me"),token);
                    if(!token.equals(Account.read(c)))return;
                    chats=current;
                    new Handler(Looper.getMainLooper()).post(()->next=0);
                }
                current.merge(view.optJSONObject("chat"));
                chatFailure=view.isNull("chat")&&data.has("chat")?"Чат временно недоступен":null;
            }catch(Exception unavailable){chatFailure="Не удалось открыть историю чата";}
            view.remove("chat");
            expires=SystemClock.elapsedRealtime()+27000;
            snapshot=view;
            if(owner!=null)owner.socialResult(joined.isEmpty()?"Готово":"",joined);
            notify(c,view.getJSONArray("invites"));
        }catch(Exception e){
            if(owner!=null)owner.socialResult("Не удалось выполнить действие","");
        }
    }
    private static void notify(Context c,JSONArray invites)throws JSONException{
        NotificationManager m=c.getSystemService(NotificationManager.class);
        if(invites.length()==0){m.cancel(NOTICE);return;}
        if(!m.areNotificationsEnabled())return;
        JSONObject first=invites.getJSONObject(0);
        String channel="invitations";
        m.createNotificationChannel(new NotificationChannel(channel,"Приглашения",NotificationManager.IMPORTANCE_HIGH));
        PendingIntent open=PendingIntent.getActivity(c,NOTICE,new Intent(c,MainActivity.class),
            PendingIntent.FLAG_IMMUTABLE|PendingIntent.FLAG_UPDATE_CURRENT);
        m.notify(NOTICE,new Notification.Builder(c,channel).setSmallIcon(R.drawable.icon)
            .setContentTitle("Приглашение в комнату").setContentText(first.getString("name"))
            .setOnlyAlertOnce(true).setCategory(Notification.CATEGORY_CALL)
            .setVisibility(Notification.VISIBILITY_PRIVATE).setContentIntent(open)
            .setTimeoutAfter(1000L*first.getInt("ttl")).setAutoCancel(true).build());
    }
}
