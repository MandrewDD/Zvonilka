package org.zvonilka.app;

import android.Manifest;
import android.app.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.graphics.*;
import android.media.AudioManager;
import android.os.*;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.view.*;
import android.widget.*;
import org.json.JSONObject;

public final class MainActivity extends Activity {
    private static final int FG=0xfff2f2f5, DIM=0xffa4a4ab, PANEL=0xff232327, LIGHT=0xff343439;
    private static final String[] MODES={"Автоматически","Без TURN","Только напрямую"};
    private final Handler timer=new Handler(Looper.getMainLooper());
    private SharedPreferences prefs;
    private LinearLayout content;
    private EditText name;
    private TextView title,status,route,peer,microphone,loud,mute,me,modeLabel,modeHint;
    private String pending;
    private boolean room;
    private int dp(int v){return Math.round(v*getResources().getDisplayMetrics().density);}
    private void toast(String message){Toast.makeText(this,message,Toast.LENGTH_SHORT).show();}
    private TextView label(String s,int size,int color,int top){
        TextView t=new TextView(this);
        t.setText(s); t.setTextSize(size); t.setTextColor(color);
        t.setPadding(0,dp(top),0,0);
        content.addView(t,new LinearLayout.LayoutParams(-1,-2));
        return t;
    }
    private TextView action(String s,int color,int top,View.OnClickListener click){
        TextView t=label(s,16,FG,0);
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,dp(52));
        lp.topMargin=dp(top); t.setLayoutParams(lp); t.setBackgroundColor(color);
        t.setGravity(Gravity.CENTER); t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setFocusable(true); t.setOnClickListener(click);
        return t;
    }
    private void space(){content.addView(new View(this),new LinearLayout.LayoutParams(-1,0,1));}
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        prefs=getSharedPreferences("voice",MODE_PRIVATE);
        if(state!=null) pending=state.getString("pending");
        setVolumeControlStream(AudioManager.STREAM_VOICE_CALL);
        ScrollView scroll=new ScrollView(this);
        scroll.setFillViewport(true);
        content=new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        content.setPadding(dp(24),dp(18),dp(24),dp(22));
        scroll.addView(content);
        scroll.setOnApplyWindowInsetsListener((v,insets)->{
            v.setPadding(insets.getSystemWindowInsetLeft(),insets.getSystemWindowInsetTop(),
                insets.getSystemWindowInsetRight(),insets.getSystemWindowInsetBottom());
            return insets;
        });
        setContentView(scroll);
        if(CallService.link!=null) showRoom(); else home();
    }
    @Override protected void onSaveInstanceState(Bundle out){
        super.onSaveInstanceState(out);
        out.putString("pending",pending);
    }
    @Override protected void onResume(){super.onResume();refresh();}
    @Override protected void onPause(){timer.removeCallbacksAndMessages(null);super.onPause();}
    private void header(){
        content.removeAllViews();
        TextView h=label("  Звонилка",19,FG,0);
        h.setTypeface(Typeface.DEFAULT_BOLD);
        h.setCompoundDrawablesWithIntrinsicBounds(R.drawable.voice,0,0,0);
        h.setGravity(Gravity.CENTER_VERTICAL);
    }
    private void home(){
        room=false;
        header();
        space();
        label("Имя пользователя",15,FG,30);
        name=new EditText(this);
        name.setSingleLine(); name.setTextSize(18); name.setTextColor(FG); name.setHintTextColor(DIM);
        name.setHint("Ноу нейм"); name.setBackgroundColor(0xff19191d);
        name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(24)});
        name.setPadding(dp(16),0,dp(16),0);
        name.setText(prefs.getString("name",""));
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,dp(54));lp.topMargin=dp(10);
        content.addView(name,lp);
        action("＋   Создать комнату",LIGHT,24,v->begin(""));
        action("↪   Войти в комнату",PANEL,10,v->join());
        space();
        modeLabel=action("",PANEL,32,v->settings());
        modeLabel.setTextSize(14);
        modeHint=label("",13,DIM,12);
        updateMode();
        label("v0.6.1   ·   Android",13,DIM,20);
        if(CallService.lastMessage!=null){toast(CallService.lastMessage);CallService.lastMessage=null;}
    }
    private void updateMode(){
        int mode=prefs.getInt("mode",0);
        modeLabel.setText("Соединение   ·   "+MODES[mode]+"   ›");
        modeHint.setText(mode==0?"Приоритет у прямой связи":mode==1?"Резервный канал — WebSocket":"Без передачи голоса через серверы");
    }
    private void settings(){
        new AlertDialog.Builder(this).setTitle("Соединение")
            .setSingleChoiceItems(MODES,prefs.getInt("mode",0),(d,i)->{
                prefs.edit().putInt("mode",i).apply();updateMode();d.dismiss();
            }).setNegativeButton("Закрыть",null).show();
    }
    private void copy(String value,String msg){
        ClipboardManager cb=getSystemService(ClipboardManager.class);
        ClipData clip=ClipData.newPlainText("Звонилка",value);
        if(Build.VERSION.SDK_INT>=33){
            PersistableBundle extras=new PersistableBundle();
            extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE,true);
            clip.getDescription().setExtras(extras);
        }
        cb.setPrimaryClip(clip);
        toast(msg);
    }
    private void join(){
        ClipboardManager cb=getSystemService(ClipboardManager.class);
        ClipData c=cb.getPrimaryClip();
        if(c!=null && c.getItemCount()>0 && c.getItemAt(0).getText()!=null){
            String link=c.getItemAt(0).getText().toString().trim();
            if(link.startsWith("zvonilka://join/zv4_")){begin(link);return;}
        }
        EditText field=new EditText(this);field.setHint("zvonilka://join/…");field.setSingleLine();
        field.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        new AlertDialog.Builder(this).setTitle("Ссылка на комнату").setView(field)
            .setPositiveButton("Войти",(d,v)->{
                String s=field.getText().toString().trim();
                if(s.isEmpty()){toast("Вставьте ссылку");return;}
                begin(s);
            }).setNegativeButton("Отмена",null).show();
    }
    private void begin(String link){
        if(!link.isEmpty()&&!link.startsWith("zvonilka://join/zv4_")){toast("Нужна ссылка из версии 0.6");return;}
        prefs.edit().putString("name",name.getText().toString().trim()).apply();
        if(checkSelfPermission(Manifest.permission.RECORD_AUDIO)!=PackageManager.PERMISSION_GRANTED){
            pending=link;
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO},1);
            return;
        }
        if(!CallService.start(this,link,prefs.getString("name",""),prefs.getInt("mode",0))){
            toast("Проверьте ссылку и повторите попытку");return;
        }
        showRoom();
        if(link.isEmpty()) copy(CallService.link,"Ссылка скопирована");
        if(Build.VERSION.SDK_INT>=33 && !prefs.getBoolean("notificationAsked",false)){
            prefs.edit().putBoolean("notificationAsked",true).apply();
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS},2);
        }
    }
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] results){
        super.onRequestPermissionsResult(code,permissions,results);
        if(code!=1)return;
        String invite=pending; pending=null;
        if(results.length>0 && results[0]==PackageManager.PERMISSION_GRANTED && invite!=null)begin(invite);
        else toast("Для звонков нужен доступ к микрофону");
    }
    private void showRoom(){
        room=true;header();
        title=action("Комната",Color.TRANSPARENT,26,v->{
            if(CallService.link!=null)copy(CallService.link,"Ссылка скопирована");
        });
        title.setGravity(Gravity.CENTER_VERTICAL);
        title.setTextSize(21);title.setSingleLine();title.setEllipsize(TextUtils.TruncateAt.END);
        status=label("Подключение…",14,DIM,0);
        me=label("",17,FG,34);peer=label("",17,FG,26);
        route=label("",14,DIM,5);
        SeekBar volume=new SeekBar(this);
        volume.setMax(150);
        volume.setProgress(CallService.active==null?100:CallService.active.volume);
        volume.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener(){
            public void onProgressChanged(SeekBar s,int value,boolean user){
                if(CallService.active!=null)CallService.active.volume=value;
            }
            public void onStartTrackingTouch(SeekBar s){}
            public void onStopTrackingTouch(SeekBar s){toast("Громкость "+s.getProgress()+"%");}
        });
        content.addView(volume,new LinearLayout.LayoutParams(-1,dp(44)));
        space();
        TextView report=action("Копировать отчёт",Color.TRANSPARENT,10,v->{
            try{copy(new JSONObject(Native.state()).getString("report"),"Отчёт скопирован");}
            catch(Exception ignored){toast("Комната закрыта");}
        });
        report.setTextColor(DIM);report.setTextSize(13);
        microphone=action("Микрофон выкл.",LIGHT,0,v->{
            CallService c=CallService.active;if(c!=null)c.setMuted(!c.muted);
        });
        loud=action("Громкая связь",PANEL,8,v->{
            CallService c=CallService.active;if(c!=null)c.speaker(!c.loud);
        });
        mute=action("Звук вкл.",PANEL,8,v->{
            CallService c=CallService.active;if(c!=null)c.listening=!c.listening;
        });
        action("Выйти из комнаты",0xff432226,8,v->stopService(new Intent(this,CallService.class))).setTextColor(0xffff9a9a);
    }
    private void refresh(){
        if(room && CallService.link==null)home();
        CallService c=CallService.active;
        if(room && c!=null)try{
            JSONObject state=new JSONObject(Native.state());
            String other=state.getString("name");
            boolean ready=state.getBoolean("ready");
            String owner=CallService.host?CallService.name:other;
            title.setText((owner.isEmpty()?"…":owner)+" Room     ↗  Ссылка");
            status.setText(ready?"▮▮▮   На связи":state.getString("route"));
            status.setTextColor(ready?0xffbddc85:DIM);
            me.setText(CallService.name+"   ·   вы");
            peer.setText(other.isEmpty()?"":other+(state.getBoolean("muted")?"   ·   микрофон выкл.":""));
            route.setText((ready?state.getString("route")+"   ·   ":"")+state.getString("mode"));
            microphone.setEnabled(ready||!c.muted);
            microphone.setAlpha(microphone.isEnabled()?1f:0.55f);
            microphone.setText(c.muted?"Микрофон выкл.":"Микрофон вкл.");
            loud.setText(c.loud?"Громкая связь вкл.":"Громкая связь выкл.");
            mute.setText(c.listening?"Звук вкл.":"Звук выкл.");
            if(c.error!=null){toast(c.error);c.error=null;}
        }catch(Exception e){if(CallService.link==null)home();}
        timer.postDelayed(this::refresh,200);
    }
}
