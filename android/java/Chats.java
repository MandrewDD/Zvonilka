package org.zvonilka.app;

import android.content.Context;
import android.content.SharedPreferences;
import org.json.JSONArray;
import org.json.JSONObject;

// Changes are serialized on Social's executor. Expose only committed lines
// to the UI. Never attach the local cache or the private key to a request.
final class Chats {
    private final String owner,session,alias;
    private final SharedPreferences storage;
    private String cache;
    private JSONObject wire;
    private volatile JSONArray lines=new JSONArray();
    private volatile boolean pending,recent;
    private volatile String focus="";

    Chats(Context ctx,String me,String token)throws Exception{
        if(!me.matches("[0-9a-f]{32}"))throw new IllegalArgumentException();
        owner=me;session=token;
        Native.photoDir(ctx.getFilesDir().getAbsolutePath());
        alias="org.zvonilka.messages."+me;
        storage=ctx.getSharedPreferences("messages-"+me,0);
        cache=Account.decrypt(storage,alias);
        if(cache==null)cache="";
        change(new JSONObject().put("op","open"));
    }
    boolean matches(String token){return session.equals(token);}
    JSONArray lines(){return lines;}
    boolean active(){return recent;}
    boolean pending(){return pending;}
    void focus(String id){focus=id;}
    boolean focused(String id){return Social.visible&&focus.equals(id);}
    final java.util.Map<String,String> drafts=new java.util.HashMap<>();
    JSONObject outgoing(){return wire;}
    void merge(JSONObject incoming)throws Exception{
        if(incoming==null)return;
        if(!pending&&incoming.getJSONArray("inbox").length()==0)return;
        change(new JSONObject().put("op","sync").put("chat",incoming));
    }
    void change(JSONObject cmd)throws Exception{
        String raw=Native.chat(cache,cmd.put("me",owner).toString());
        if(raw==null)throw new IllegalArgumentException();
        JSONObject result=new JSONObject(raw);
        String saved=result.getString("cache");
        if(result.getBoolean("dirty"))Account.encrypt(storage,alias,saved);
        cache=saved;
        wire=result.getJSONObject("wire");
        pending=result.getBoolean("pending");recent=result.getBoolean("recent");
        if(result.has("lines")){
            JSONArray updated=result.getJSONArray("lines");
            java.util.HashSet<String> kept=new java.util.HashSet<>();
            for(int i=0;i<updated.length();i++)kept.add(updated.getJSONObject(i).optString("photo"));
            for(int i=0;i<lines.length();i++){
                String prior=lines.getJSONObject(i).optString("photo");
                if(!prior.isEmpty()&&!kept.contains(prior))Native.forgetPhoto(prior);
            }
            lines=updated;
        }
    }
    boolean unread(String id){
        JSONArray list=lines;
        for(int i=list.length()-1;i>=0;i--){
            JSONObject msg=list.optJSONObject(i);
            if(id.equals(msg.optString("peer"))&&msg.optBoolean("unread"))return true;
        }
        return false;
    }
}
