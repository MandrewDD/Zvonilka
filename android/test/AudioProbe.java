package org.zvonilka.app;

import android.app.Instrumentation;
import android.os.Bundle;
import android.os.SystemClock;
import org.json.JSONObject;

// Installed only on the test emulator, never packaged with the client.
public final class AudioProbe extends Instrumentation {
    private Bundle args;
    public void onCreate(Bundle args){this.args=args;start();}
    public void onStart(){
        Bundle out=new Bundle();
        if("true".equals(args.getString("account"))){
            try{
                if(!Native.accounts())throw new IllegalStateException("feature disabled");
                android.content.Context ctx=getTargetContext();
                android.content.SharedPreferences prefs=ctx.getSharedPreferences("account",0);
                if(!prefs.getAll().isEmpty())throw new IllegalStateException("use clean emulator");
                android.app.Activity activity=startActivitySync(new android.content.Intent()
                    .setClassName(ctx,"org.zvonilka.app.MainActivity").addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK));
                try{
                    Class<?> type=Class.forName("org.zvonilka.app.Account");
                    java.lang.reflect.Constructor<?> ctor=type.getDeclaredConstructor(android.app.Activity.class);
                    ctor.setAccessible(true);
                    java.lang.reflect.Method save=type.getDeclaredMethod("save",String.class);
                    java.lang.reflect.Method read=type.getDeclaredMethod("read");
                    save.setAccessible(true);read.setAccessible(true);
                    java.util.concurrent.atomic.AtomicReference<Object> holder=new java.util.concurrent.atomic.AtomicReference<>();
                    runOnMainSync(()->{
                        try{holder.set(ctor.newInstance(activity));}catch(Exception ignored){}
                    });
                    String sample=java.util.UUID.randomUUID().toString();
                    save.invoke(holder.get(),sample);
                    if(prefs.getAll().toString().contains(sample)||!sample.equals(read.invoke(holder.get())))throw new IllegalStateException();
                    out.putString("account","Android Keystore OK");
                    prefs.edit().clear().commit();
                    String me=sample.replace("-","");
                    Class<?> chats=Class.forName("org.zvonilka.app.Chats");
                    java.lang.reflect.Constructor<?> open=chats.getDeclaredConstructor(android.content.Context.class,String.class,String.class);
                    java.lang.reflect.Method change=chats.getDeclaredMethod("change",JSONObject.class);
                    java.lang.reflect.Method lines=chats.getDeclaredMethod("lines");
                    java.lang.reflect.Method wire=chats.getDeclaredMethod("outgoing");
                    open.setAccessible(true);change.setAccessible(true);lines.setAccessible(true);wire.setAccessible(true);
                    Object first=open.newInstance(ctx,me,"session");
                    android.graphics.Bitmap image=android.graphics.Bitmap.createBitmap(500,320,android.graphics.Bitmap.Config.ARGB_8888);
                    image.eraseColor(0xffac8490);
                    java.io.ByteArrayOutputStream png=new java.io.ByteArrayOutputStream();
                    image.compress(android.graphics.Bitmap.CompressFormat.PNG,100,png);
                    String handle=Native.packPhoto(png.toByteArray());
                    if(handle==null||!java.util.Arrays.equals(Native.photoBytes(handle),png.toByteArray()))throw new IllegalStateException("photo bytes");
                    Class<?> pictures=Class.forName("org.zvonilka.app.Pictures");
                    java.lang.reflect.Method clip=pictures.getDeclaredMethod("clipboardImage",android.content.ClipData.class);
                    clip.setAccessible(true);
                    android.net.Uri sampleUri=android.net.Uri.parse("content://test.local/sample.png");
                    android.content.ClipData pictureClip=new android.content.ClipData("png",new String[]{"image/png"},new android.content.ClipData.Item(sampleUri));
                    if(!sampleUri.equals(clip.invoke(null,pictureClip))||
                        clip.invoke(null,android.content.ClipData.newPlainText("text","Hello"))!=null||
                        clip.invoke(null,new android.content.ClipData("png",new String[]{"image/png"},new android.content.ClipData.Item(android.net.Uri.parse("https://example.org/1.png"))))!=null)
                        throw new IllegalStateException("clipboard types");
                    java.lang.reflect.Method portrait=pictures.getDeclaredMethod("portrait",android.graphics.Bitmap.class);
                    portrait.setAccessible(true);
                    String encoded=(String)portrait.invoke(null,image);
                    byte[] jpg=android.util.Base64.decode(encoded,android.util.Base64.NO_WRAP);
                    android.graphics.Bitmap small=android.graphics.BitmapFactory.decodeByteArray(jpg,0,jpg.length);
                    if(small.getWidth()!=96||small.getHeight()!=96||jpg.length>6144)throw new IllegalStateException("avatar size");
                    java.lang.reflect.Method avatar=pictures.getDeclaredMethod("avatar",android.widget.TextView.class,JSONObject.class,String.class);
                    avatar.setAccessible(true);
                    JSONObject profile=new JSONObject().put("avatars",new JSONObject().put(me,encoded));
                    java.util.concurrent.atomic.AtomicBoolean rendered=new java.util.concurrent.atomic.AtomicBoolean();
                    runOnMainSync(()->{
                        try{
                            android.widget.TextView view=new android.widget.TextView(activity);
                            avatar.invoke(null,view,profile,me);
                            rendered.set(view.getCompoundDrawables()[0]!=null);
                        }catch(Exception ignored){}
                    });
                    if(!rendered.get())throw new IllegalStateException("avatar render");
                    JSONObject cmd=new JSONObject().put("op","send").put("peer","aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").put("text","Тест истории").put("name","Test");
                    change.invoke(first,cmd.put("photo",handle));
                    android.content.SharedPreferences messages=ctx.getSharedPreferences("messages-"+me,0);
                    if(messages.getAll().toString().contains("Тест истории")||wire.invoke(first).toString().contains("Тест истории"))
                        throw new IllegalStateException("chat privacy");
                    Object reopened=open.newInstance(ctx,me,"new session");
                    if(!lines.invoke(reopened).toString().contains("Тест истории"))throw new IllegalStateException("chat persistence");
                    JSONObject row=((org.json.JSONArray)lines.invoke(reopened)).getJSONObject(0);
                    if(!row.getString("photo").equals(handle)||wire.invoke(reopened).toString().contains(handle))throw new IllegalStateException("photo persistence");
                    JSONObject modify=new JSONObject().put("peer",row.getString("peer")).put("id",row.getString("id")).put("mine",true);
                    change.invoke(reopened,modify.put("op","edit").put("text","Изменено"));
                    if(!lines.invoke(reopened).toString().contains("Изменено"))throw new IllegalStateException("edit failed");
                    change.invoke(reopened,modify.put("op","cancel"));
                    if(Native.photoBytes(handle)!=null)throw new IllegalStateException("photo cancellation");
                    String plain=Native.packPhoto(png.toByteArray());
                    change.invoke(reopened,cmd.put("photo",plain).put("text",""));
                    JSONObject bare=((org.json.JSONArray)lines.invoke(reopened)).getJSONObject(1);
                    if(!bare.getString("text").isEmpty()||!bare.getString("photo").equals(plain))throw new IllegalStateException("unexpected caption");
                    change.invoke(reopened,modify.put("op","cancel").put("id",bare.getString("id")));
                    out.putString("clipboard","image URI, text fallback, no remote fetch, uncaptioned photo OK");
                    out.putString("photos","PNG original, avatar JPEG, render, local reopen and cancel OK");
                    if(lines.invoke(reopened).toString().contains("Изменено"))throw new IllegalStateException("cancel failed");
                    messages.edit().clear().commit();
                    out.putString("chat","Encrypted queue and reopen OK");
                    Class<?> social=Class.forName("org.zvonilka.app.Social");
                    java.lang.reflect.Method notify=social.getDeclaredMethod("notify",android.content.Context.class,org.json.JSONArray.class);
                    notify.setAccessible(true);
                    android.app.NotificationManager nm=ctx.getSystemService(android.app.NotificationManager.class);
                    org.json.JSONArray inbox=new org.json.JSONArray().put(new JSONObject().put("name","Test").put("ttl",20));
                    notify.invoke(null,ctx,inbox);
                    SystemClock.sleep(300);
                    if(nm.getActiveNotifications().length!=1)throw new IllegalStateException("missing invitation");
                    notify.invoke(null,ctx,new org.json.JSONArray());
                    SystemClock.sleep(300);
                    if(nm.getActiveNotifications().length!=0)throw new IllegalStateException("stale invitation");
                    String peer=row.getString("peer");
                    java.lang.reflect.Method alert=social.getDeclaredMethod("messages",android.content.Context.class,chats,org.json.JSONArray.class,org.json.JSONArray.class);
                    java.lang.reflect.Method focus=chats.getDeclaredMethod("focus",String.class);
                    java.lang.reflect.Method quiet=social.getDeclaredMethod("silence",android.content.Context.class,String.class,boolean.class);
                    alert.setAccessible(true);focus.setAccessible(true);quiet.setAccessible(true);
                    org.json.JSONArray empty=new org.json.JSONArray();
                    org.json.JSONArray incoming=new org.json.JSONArray().put(row.put("mine",false).put("unread",true));
                    focus.invoke(reopened,peer);
                    alert.invoke(null,ctx,reopened,empty,incoming);SystemClock.sleep(300);
                    if(nm.getActiveNotifications().length!=0)throw new IllegalStateException("active chat notification");
                    focus.invoke(reopened,"");
                    alert.invoke(null,ctx,reopened,empty,incoming);SystemClock.sleep(300);
                    if(nm.getActiveNotifications().length!=1)throw new IllegalStateException("missing message");
                    if(nm.getNotificationChannel("messages_quiet").getSound()!=null||nm.getNotificationChannel("invitations_quiet").getSound()!=null)
                        throw new IllegalStateException("sound");
                    quiet.invoke(null,ctx,peer,true);
                    alert.invoke(null,ctx,reopened,empty,incoming);
                    notify.invoke(null,ctx,new org.json.JSONArray().put(new JSONObject().put("sender",peer).put("name","test").put("ttl",10)));
                    SystemClock.sleep(300);
                    if(nm.getActiveNotifications().length!=0)throw new IllegalStateException("muted contact");
                    quiet.invoke(null,ctx,peer,false);
                    android.content.SharedPreferences local=ctx.getSharedPreferences("voice",0);
                    local.edit().putBoolean("notifyChat",false).apply();
                    alert.invoke(null,ctx,reopened,empty,incoming);SystemClock.sleep(300);
                    local.edit().remove("notifyChat").apply();
                    if(nm.getActiveNotifications().length!=0)throw new IllegalStateException("muted chat");
                    out.putString("notifications","silent invite + chat, focus, contact and global mute OK");
                    JSONObject request=new JSONObject().put("op","me").put("token",sample.replace("-","")+sample.replace("-",""));
                    JSONObject result=new JSONObject(Native.account(request.toString()));
                    if(!"signed_out".equals(result.optString("kind")))throw new IllegalStateException("account network");
                    out.putString("https","session check OK");
                }finally{
                    prefs.edit().clear().commit();
                    runOnMainSync(activity::finish);
                }
                finish(-1,out);
            }catch(Exception e){out.putString("error",e.toString());finish(0,out);}
            return;
        }
        int heard=0;
        try {
            int count=Integer.parseInt(args.getString("count","2"));
            int mode=Integer.parseInt(args.getString("mode","0"));
            Native.init(getTargetContext().getApplicationContext());
            if(Native.open(args.getString("invite"),"Android",mode)==null)throw new IllegalStateException();

            Native.share(true);
            Native.filters(true,true);
            byte[] frame=new byte[Native.FRAME_BYTES];
            try(java.io.DataInputStream speech=new java.io.DataInputStream(getContext().getAssets().open("test.pcm"))){
                for(int i=0;i<730;i++){
                    JSONObject now=new JSONObject(Native.state());
                    if(now.getBoolean("ready")){
                        if(now.getBoolean("micMuted"))Native.mute(false);
                        speech.readFully(frame);
                        Native.capture(frame);
                    }
                    if(Native.play(frame))for(int j=0;j<frame.length;j+=2){
                        if(Math.abs((frame[j]&255)|(frame[j+1]<<8))>600){heard++;break;}
                    }
                    org.json.JSONArray peers=now.getJSONArray("peers");
                    boolean all=peers.length()==count-1;
                    for(int j=0;j<peers.length();j++)all&=peers.getJSONObject(j).getLong("received")>=90;
                    if(heard>=130 && now.getLong("sent")>=100 && all)break;
                    SystemClock.sleep(20);
                }
            }
            JSONObject state=new JSONObject(Native.state());
            out.putString("report",state.getString("report"));
            org.json.JSONArray peers=state.getJSONArray("peers");
            out.putInt("participants",peers.length()+1);
            if(peers.length()!=count-1)throw new IllegalStateException("missing participants");
            for(int j=0;j<peers.length();j++)if(peers.getJSONObject(j).getLong("received")<50)throw new IllegalStateException("missing audio");
            out.putInt("audible",heard);
            JSONObject log=new JSONObject(Native.journal());
            out.putInt("peerEvents",log.getInt("peer_events"));
            if(log.getInt("peer_events")==0 || log.getInt("local_events")==0)throw new IllegalStateException("missing timeline");
            if(state.getLong("sent")<50)heard=0;
        } catch(Exception e){heard=0;out.putString("error",e.getClass().getSimpleName());}
        finally{Native.leave();}
        finish(heard>=50?-1:0,out);
    }
}
