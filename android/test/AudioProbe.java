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

            byte[] frame=new byte[640];
            for(int i=0;i<730;i++){
                for(int j=0;j<320;j++){
                    short v=(short)(Math.sin(j*(0.085+0.009*(i%13)))*4700);
                    frame[j*2]=(byte)v;frame[j*2+1]=(byte)(v>>8);
                }
                JSONObject now=new JSONObject(Native.state());
                if(now.getBoolean("ready")){
                    if(now.getBoolean("micMuted"))Native.mute(false);
                    Native.capture(frame);
                }
                if(Native.play(frame))for(int j=0;j<640;j+=2){
                    if(Math.abs((frame[j]&255)|(frame[j+1]<<8))>600){heard++;break;}
                }
                if(heard>=130 && now.getLong("sent")>=100)break;
                SystemClock.sleep(20);
            }
            JSONObject state=new JSONObject(Native.state());
            out.putString("report",state.getString("report"));
            out.putInt("audible",heard);
            if(state.getLong("sent")<50)heard=0;
        } catch(Exception e){out.putString("error",e.getClass().getSimpleName());}
        finally{Native.leave();}
        finish(heard>=50?-1:0,out);
    }
}
