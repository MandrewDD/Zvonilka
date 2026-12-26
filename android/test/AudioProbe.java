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
        int heard=0;
        try {
            int mode=Integer.parseInt(args.getString("mode","0"));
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
                    if(heard>=130 && now.getLong("sent")>=100)break;
                    SystemClock.sleep(20);
                }
            }
            JSONObject state=new JSONObject(Native.state());
            out.putString("report",state.getString("report"));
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
