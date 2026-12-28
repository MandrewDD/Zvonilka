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
import org.json.JSONArray;

public final class MainActivity extends Activity {
    final Pictures pictures=new Pictures(this);
    private static final int FG=0xfff2f2f5, DIM=0xffa4a4ab, PANEL=0xff232327, LIGHT=0xff343439;
    private static final String[] MODES={"Автоматически","Без TURN","Только напрямую"};
    private final Handler timer=new Handler(Looper.getMainLooper());
    private SharedPreferences prefs;
    private LinearLayout content;
    private EditText name;
    private TextView title,status,microphone,loud,mute,me,modeLabel,modeHint,updateButton;
    private String pending;
    private static final int SAVE_LOG=707;
    private TextView logStatus;
    private boolean room,visible;
    private String updateResult;
    private boolean readyToInstall;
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
    private void actionIcon(TextView v,int icon){
        CharSequence title=v.getText();
        android.text.SpannableString label=new android.text.SpannableString("   "+title);
        label.setSpan(new android.text.style.ImageSpan(this,icon,android.text.style.DynamicDrawableSpan.ALIGN_CENTER),
            0,1,android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        v.setText(label);
        v.setContentDescription(title);
    }
    private void leading(TextView v,int icon){
        v.setCompoundDrawablesWithIntrinsicBounds(icon,0,0,0);
        v.setCompoundDrawablePadding(dp(7));
    }
    private void trailing(TextView v,int icon){
        v.setCompoundDrawablesWithIntrinsicBounds(0,0,icon,0);
        v.setCompoundDrawablePadding(dp(7));
    }
    private void iconButton(LinearLayout row,int icon,String hint,View.OnClickListener click){
        ImageButton b=new ImageButton(this);
        b.setImageResource(icon);b.setBackgroundColor(Color.TRANSPARENT);b.setContentDescription(hint);
        b.setOnClickListener(click);row.addView(b,new LinearLayout.LayoutParams(dp(48),dp(48)));
    }
    private static final class Level extends android.graphics.drawable.Drawable {
        final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
        Level(int w,int h){setBounds(0,0,w,h);}
        @Override protected boolean onLevelChange(int value){invalidateSelf();return true;}
        @Override public void draw(Canvas c){
            Rect r=getBounds();float step=r.width()/8f;
            for(int i=0;i<8;i++){
                paint.setColor(getLevel()<=i*1250?0xff303035:getLevel()>9700?0xffff9292:FG);
                c.drawRect(r.left+i*step,r.bottom-r.height()*(i+3)/10f,r.left+i*step+step*0.62f,r.bottom,paint);
            }
        }
        public void setAlpha(int a){paint.setAlpha(a);}
        public void setColorFilter(ColorFilter f){paint.setColorFilter(f);}
        public int getOpacity(){return PixelFormat.TRANSLUCENT;}
    }
    private void space(){content.addView(new View(this),new LinearLayout.LayoutParams(-1,0,1));}
    private String openPeer;
    private void notificationIntent(Intent intent){
        String a=intent.getAction();
        openPeer=a!=null&&a.matches("chat[.][a-f0-9]{32}")?a.substring(5):null;
        if(openPeer!=null||"invites".equals(a)){
            if(dialog!=null&&dialog.isShowing())dialog.dismiss();
            intent.setAction(null);
        }
    }
    @Override protected void onNewIntent(Intent intent){
        super.onNewIntent(intent);setIntent(intent);notificationIntent(intent);
    }
    @Override public void onCreate(Bundle state){
        super.onCreate(state);
        prefs=getSharedPreferences("voice",MODE_PRIVATE);
        notificationIntent(getIntent());
        if(state!=null){pending=state.getString("pending");inviteTarget=state.getString("target");}
        Social.subscribe(this);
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
        out.putString("pending",pending);out.putString("target",inviteTarget);
    }
    @Override protected void onResume(){super.onResume();visible=true;Social.visibility(true);Social.tick(this,true);refresh();showUpdateResult();}
    @Override protected void onPause(){visible=false;Social.visibility(false);timer.removeCallbacksAndMessages(null);super.onPause();}
    private void header(){
        content.removeAllViews();
        TextView h=label("  Звонилка",19,FG,0);
        h.setTypeface(Typeface.DEFAULT_BOLD);
        h.setCompoundDrawablesWithIntrinsicBounds(R.drawable.voice,0,0,0);
        h.setGravity(Gravity.CENTER_VERTICAL);
        content.removeView(h);
        LinearLayout row=new LinearLayout(this);
        content.addView(row,new LinearLayout.LayoutParams(-1,dp(48)));
        row.addView(h,new LinearLayout.LayoutParams(0,-1,1f));
        TextView gear=new TextView(this);
        gear.setText("Настройки");leading(gear,R.drawable.ic_settings);
        gear.setTextColor(FG);gear.setTextSize(15);gear.setGravity(Gravity.CENTER);
        gear.setPadding(dp(10),0,dp(4),0);
        gear.setOnClickListener(v->settings());
        row.addView(gear,new LinearLayout.LayoutParams(-2,-1));
    }
    private void home(){
        room=false;
        header();
        space();
        signed=Social.signed(this);
        TextView login=label(Native.accounts()?"Временный ник     или     Войти в аккаунт":"Имя пользователя",15,FG,30);
        if(Native.accounts()){
            android.text.SpannableString loginText=new android.text.SpannableString(login.getText());
            int or=loginText.toString().indexOf("или");
            loginText.setSpan(new android.text.style.ForegroundColorSpan(DIM),or,or+3,android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            login.setText(loginText);
        }
        if(signed)login.setVisibility(View.GONE);
        if(Native.accounts())login.setOnClickListener(v->{
            prefs.edit().putString("name",name.getText().toString().trim()).apply();
            new Account(this).show();
        });
        name=new EditText(this);
        name.setSingleLine(); name.setTextSize(18); name.setTextColor(FG); name.setHintTextColor(DIM);
        name.setHint("Ноу нейм"); name.setBackgroundColor(0xff19191d);
        name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(24)});
        name.setPadding(dp(16),0,dp(16),0);
        name.setText(prefs.getString("name",""));
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,dp(54));lp.topMargin=dp(10);
        content.addView(name,lp);
        if(signed)name.setVisibility(View.GONE);
        socialSection();
        actionIcon(action("Создать комнату",LIGHT,24,v->begin("")),R.drawable.ic_plus);
        actionIcon(action("Войти в комнату",PANEL,10,v->join()),R.drawable.ic_enter);

        space();
        modeLabel=label("",14,FG,24);
        modeLabel.setGravity(Gravity.CENTER_VERTICAL);
        modeLabel.setOnClickListener(v->settings());
        modeHint=label("",13,DIM,12);
        updateMode();
        LinearLayout footer=new LinearLayout(this);
        LinearLayout.LayoutParams params=new LinearLayout.LayoutParams(-1,dp(48));
        params.topMargin=dp(20);
        content.addView(footer,params);
        TextView version=new TextView(this);
        String number="";
        try{number=getPackageManager().getPackageInfo(getPackageName(),0).versionName;}
        catch(PackageManager.NameNotFoundException ignored){}
        version.setText("v"+number+"   ·   Android");
        version.setTextSize(13);version.setTextColor(DIM);version.setGravity(Gravity.CENTER_VERTICAL);
        footer.addView(version,new LinearLayout.LayoutParams(0,-1,1));
        updateButton=new TextView(this);
        updateButton.setTextSize(16);updateButton.setGravity(Gravity.CENTER);updateButton.setTextColor(FG);
        updateButton.setPadding(dp(12),0,dp(4),0);
        footer.addView(updateButton,new LinearLayout.LayoutParams(-2,-1));
        updateButton.setOnClickListener(v->Updater.check(this));
        updateStatus(null);
        showUpdateResult();
        if(CallService.lastMessage!=null){toast(CallService.lastMessage);CallService.lastMessage=null;}
    }
    private void updateMode(){
        int mode=prefs.getInt("mode",0);
        modeLabel.setText("Соединение   ·   "+MODES[mode]);
        trailing(modeLabel,R.drawable.ic_next);
        modeHint.setText(mode==0?"Приоритет у прямой связи":mode==1?"Резервный канал — WebSocket":"Без передачи голоса через серверы");
    }
    private CheckBox filter(String key,String label){
        CheckBox box=new CheckBox(this);
        box.setText(label);
        box.setChecked(prefs.getBoolean(key,true));
        box.setOnCheckedChangeListener((button,on)->{
            prefs.edit().putBoolean(key,on).apply();
            if(room) CallService.applyFilters(prefs);
        });
        return box;
    }
    private void settings(){
        LinearLayout body=new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(dp(24),dp(12),dp(24),dp(6));
        TextView subtitle=new TextView(this);
        subtitle.setText(room?"Соединение · смена после выхода":"Соединение");
        subtitle.setTextSize(16);subtitle.setTextColor(FG);body.addView(subtitle);
        RadioGroup group=new RadioGroup(this);
        int mode=prefs.getInt("mode",0);
        if(room)try{
            int effective=java.util.Arrays.asList(MODES).indexOf(new JSONObject(Native.state()).getString("mode"));
            if(effective>=0)mode=effective;
        }catch(Exception ignored){}
        String[] hints={"Сначала прямой канал, затем резерв","Резервный канал — WebSocket","Без передачи голоса через серверы"};
        for(int i=0;i<MODES.length;i++){
            RadioButton choice=new RadioButton(this);
            choice.setText(MODES[i]);choice.setId(i+1);choice.setEnabled(!room);
            group.addView(choice,new RadioGroup.LayoutParams(-1,dp(46)));
        }
        group.check(mode+1);body.addView(group);
        TextView hint=new TextView(this);
        hint.setText(hints[mode]);hint.setTextColor(DIM);body.addView(hint);
        group.setOnCheckedChangeListener((g,id)->{
            if(room||id<1)return;
            prefs.edit().putInt("mode",id-1).apply();
            hint.setText(hints[id-1]);updateMode();
        });
        TextView sound=new TextView(this);sound.setText("Звук");sound.setTextColor(FG);
        sound.setTextSize(16);sound.setPadding(0,dp(22),0,dp(4));body.addView(sound);
        body.addView(filter("noise","Шумоподавление RNNoise"));
        body.addView(filter("gain","Усиление микрофона"));
        CheckBox speaker=new CheckBox(this);
        speaker.setText("Громкая связь при входе");
        speaker.setChecked(prefs.getBoolean("loud",false));
        speaker.setOnCheckedChangeListener((button,on)->prefs.edit().putBoolean("loud",on).apply());
        body.addView(speaker);
        CheckBox listen=new CheckBox(this);
        listen.setText("Слышать участников при входе");
        listen.setChecked(prefs.getBoolean("listen",true));
        listen.setOnCheckedChangeListener((button,on)->prefs.edit().putBoolean("listen",on).apply());
        body.addView(listen);
        TextView alerts=new TextView(this);alerts.setText("Уведомления");alerts.setTextColor(FG);
        alerts.setTextSize(16);alerts.setPadding(0,dp(20),0,dp(4));body.addView(alerts);
        for(String key:new String[]{"notifyChat","notifyInvites"}){
            boolean chat=key.equals("notifyChat");
            CheckBox box=new CheckBox(this);box.setText(chat?"Сообщения":"Приглашения");
            box.setChecked(prefs.getBoolean(key,true));body.addView(box);
            box.setOnCheckedChangeListener((b,on)->{
                prefs.edit().putBoolean(key,on).apply();
                if(!on)Social.clearAlerts(this,chat,!chat);
            });
        }
        if(!getSystemService(NotificationManager.class).areNotificationsEnabled()){
            Button permission=new Button(this);permission.setText("Разрешить в настройках Android");
            permission.setOnClickListener(v->startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName())));
            body.addView(permission);
        }
        TextView diagnostics=new TextView(this);
        diagnostics.setText("Диагностика связи");diagnostics.setTextColor(FG);
        diagnostics.setTextSize(16);diagnostics.setPadding(0,dp(22),0,dp(4));body.addView(diagnostics);
        CheckBox sharing=new CheckBox(this);
        sharing.setText("Делиться данными аналитики");
        sharing.setChecked(prefs.getBoolean("analytics",false));
        sharing.setOnCheckedChangeListener((button,on)->{
            prefs.edit().putBoolean("analytics",on).apply();
            if(room)Native.share(on);
        });
        body.addView(sharing);
        TextView note=new TextView(this);
        note.setText("С участниками в этом и будущих звонках. Без голоса, имён, IP-адресов и ссылок.");
        note.setTextColor(DIM);body.addView(note);
        if(room){
            logStatus=new TextView(this);
            logStatus.setTextColor(DIM);logStatus.setPadding(0,dp(8),0,dp(8));body.addView(logStatus);
            Button save=new Button(this);
            save.setText("Сохранить журнал");save.setAllCaps(false);
            save.setOnClickListener(v->{
                Intent file=new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .setType("application/json").putExtra(Intent.EXTRA_TITLE,"Zvonilka-"+System.currentTimeMillis()+".json");
                try{startActivityForResult(file,SAVE_LOG);}
                catch(ActivityNotFoundException e){toast("Нет приложения для сохранения файла");}
            });
            body.addView(save);
        }
        ScrollView scroll=new ScrollView(this);scroll.addView(body);
        new AlertDialog.Builder(this).setTitle("Настройки").setView(scroll).setPositiveButton("Готово",null).setOnDismissListener(d->logStatus=null).show();
    }
    void updateStatus(String text){
        if(updateButton==null)return;
        updateButton.setText(text==null?"Обновить":text);leading(updateButton,text==null?R.drawable.ic_update:0);
        updateButton.setEnabled(text==null);
    }
    void finishUpdate(String message,boolean ready){
        updateStatus(null);
        updateResult=message;readyToInstall=ready;
        showUpdateResult();
    }
    private void showUpdateResult(){
        if(room||!visible||isFinishing()||isDestroyed()||updateResult==null)return;
        String message=updateResult;updateResult=null;
        if(!readyToInstall){toast(message);return;}
        new AlertDialog.Builder(this).setTitle(message)
            .setMessage("Android попросит подтвердить установку обновления.")
            .setNegativeButton("Позже",null).setPositiveButton("Установить",(d,i)->install(true)).show();
    }
    private void install(boolean request){
        if(room)return;
        try{Updater.install(this,request);}
        catch(RuntimeException e){toast("Установка не разрешена или отменена");}
    }
    @Override protected void onActivityResult(int code,int result,Intent data){
        super.onActivityResult(code,result,data);
        if(result==RESULT_OK&&data!=null&&data.getData()!=null)pictures.result(code,data.getData());
        if(code==Updater.PERMISSION)install(false);
        if(code==SAVE_LOG && result==RESULT_OK && data!=null && data.getData()!=null){
            android.net.Uri uri=data.getData();
            new Thread(()->{
                try{
                    String log=Native.journal();
                    if(log==null)throw new java.io.IOException();
                    try(java.io.OutputStream out=getContentResolver().openOutputStream(uri,"w")){
                        if(out==null)throw new java.io.IOException();
                        out.write(log.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                    }
                    runOnUiThread(()->toast("Журнал сохранён"));
                }catch(Exception e){runOnUiThread(()->toast("Не удалось сохранить журнал"));}
            },"save-log").start();
        }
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
            if(link.startsWith("zvonilka://room/")){loadRoom(link);return;}
            if(link.startsWith("zvonilka://join/zv5_")){begin(link);return;}
        }
        EditText field=new EditText(this);field.setHint("zvonilka://join/…");field.setSingleLine();
        field.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        new AlertDialog.Builder(this).setTitle("Ссылка на комнату").setView(field)
            .setPositiveButton("Войти",(d,v)->{
                String s=field.getText().toString().trim();
                if(s.isEmpty()){toast("Вставьте ссылку");return;}
                if(s.startsWith("zvonilka://room/"))loadRoom(s);else begin(s);
            }).setNegativeButton("Отмена",null).show();
    }
    private void begin(String link){
        if(!link.isEmpty()&&!link.startsWith("zvonilka://join/zv5_")&&!(signed&&link.startsWith("zvonilka://room/"))){toast("Нужна ссылка из Звонилки");return;}
        if(!room&&name!=null)prefs.edit().putString("name",name.getText().toString().trim()).apply();
        if(checkSelfPermission(Manifest.permission.RECORD_AUDIO)!=PackageManager.PERMISSION_GRANTED){
            pending=link;
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO},1);
            return;
        }
        String target=inviteTarget;inviteTarget=null;
        if(!CallService.start(this,link,prefs.getString("name",""),prefs.getInt("mode",0))){
            toast("Проверьте ссылку и повторите попытку");return;
        }
        showRoom();
        if(link.isEmpty()&&target!=null)command("invite",target,0);
        else if(link.isEmpty())copy(CallService.link,"Ссылка скопирована");
        Social.tick(this,true);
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
        else{inviteTarget=null;toast("Для звонков нужен доступ к микрофону");}
    }
    private LinearLayout people;
    private void participants(org.json.JSONArray list)throws org.json.JSONException{
        for(int i=0;i<list.length();i++){
            JSONObject p=list.getJSONObject(i);
            final int id=p.getInt("id");
            LinearLayout row=(LinearLayout)people.getChildAt(i);
            if(row==null||!Integer.valueOf(id).equals(row.getTag())){
                if(row!=null)people.removeViewAt(i);
                row=new LinearLayout(this);row.setTag(id);row.setOrientation(LinearLayout.VERTICAL);
                TextView name=new TextView(this);name.setSingleLine();name.setTextSize(17);name.setTextColor(FG);
                name.setPadding(0,dp(14),0,0);row.addView(name);
                TextView route=new TextView(this);route.setTextSize(13);route.setTextColor(DIM);row.addView(route);
                SeekBar volume=new SeekBar(this);
                volume.setMax(150);
                volume.setProgress(p.getInt("volume"));
                volume.setContentDescription("Громкость · "+p.getString("name"));
                volume.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener(){
                    public void onProgressChanged(SeekBar s,int value,boolean user){if(user)Native.volume(id,value);}
                    public void onStartTrackingTouch(SeekBar s){}
                    public void onStopTrackingTouch(SeekBar s){toast("Громкость "+s.getProgress()+"%");}
                });
                row.addView(volume,new LinearLayout.LayoutParams(-1,dp(40)));
                people.addView(row,i);
            }
            TextView name=(TextView)row.getChildAt(0);
            if(signed)name.setOnClickListener(v->participant(id));
            double level=p.getDouble("level");
            boolean muted=p.getBoolean("muted");
            name.setText(p.getString("name")+(p.optBoolean("leader")?"   ·   Хост комнаты":"")+(muted?"   ·   микрофон выкл.":""));
            Level bars=(Level)name.getTag();
            if(bars==null){bars=new Level(dp(34),dp(18));name.setTag(bars);name.setCompoundDrawables(null,null,bars,null);}
            String uid="";
            JSONArray online=lastView==null?null:lastView.optJSONArray("people");
            if(online!=null)for(int j=0;j<online.length();j++){
                JSONObject person=online.optJSONObject(j);
                if(person.optInt("slot")==id){uid=person.optString("id");break;}
            }
            Pictures.avatar(name,lastView,uid);
            bars.setLevel(muted?0:(int)(10000*level));
            ((TextView)row.getChildAt(1)).setText(p.getString("route")+"   ·   "+p.getInt("volume")+"%");
        }
        while(people.getChildCount()>list.length())people.removeViewAt(list.length());
    }
    private void showRoom(){
        room=true;signed=Social.signed(this);header();
        title=action("Комната",Color.TRANSPARENT,26,v->{
            if(CallService.link!=null)copy(CallService.link,"Ссылка скопирована");
        });
        title.setGravity(Gravity.CENTER_VERTICAL);trailing(title,R.drawable.ic_link);
        title.setTextSize(21);title.setSingleLine();title.setEllipsize(TextUtils.TruncateAt.END);
        status=label("Подключение…",14,DIM,0);
        me=label("",17,FG,18);
        people=new LinearLayout(this);
        people.setOrientation(LinearLayout.VERTICAL);
        content.addView(people,new LinearLayout.LayoutParams(-1,-2));
        socialSection();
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
        if(signed!=Social.signed(this))accountChanged();
        if(signed){
            Social.tick(this,false);
            Chats store=Social.chats;
            if(lastView!=Social.current()||store!=null&&renderedLines!=store.lines())renderSocial();
            if(openPeer!=null&&store!=null&&lastView!=null){
                String id=openPeer;openPeer=null;
                JSONArray list=store.lines();
                for(int j=list.length()-1;j>=0;j--){
                    JSONObject l=list.optJSONObject(j);
                    if(!id.equals(l.optString("peer"))||l.optBoolean("deleted"))continue;
                    boolean contact=false,blocked=false;
                    JSONArray contacts=lastView.optJSONArray("contacts");
                    for(int i=0;contacts!=null&&i<contacts.length();i++){
                        JSONObject p=contacts.optJSONObject(i);
                        if(id.equals(p.optString("id"))){contact=p.optInt("contact")==1;blocked=p.optInt("blocked")==1;break;}
                    }
                    if(!blocked)chat(id,l.optString("name"),contact);break;
                }
            }
            if(dialog!=null&&dialog.isShowing())dialog.refresh();
        }
        CallService c=CallService.active;
        if(room && c!=null)try{
            JSONObject state=new JSONObject(Native.state());
            if(logStatus!=null){
                int events=state.optInt("peerEvents");
                logStatus.setText(events==0?"Пока доступны только ваши данные":"Событий от участников · "+events);
            }
            String other=state.getString("owner");
            boolean ready=state.getBoolean("ready");
            String owner=CallService.host?CallService.name:other;
            JSONObject saved=Social.room();
            title.setText((saved==null?(owner.isEmpty()?"…":owner)+" Room":saved.optString("title"))+"     Ссылка");
            status.setText(ready?"На связи":state.getString("route"));
            if(!Boolean.valueOf(ready).equals(status.getTag())){leading(status,ready?R.drawable.ic_signal:0);status.setTag(ready);}
            me.setText(CallService.name+"   ·   вы"+(saved!=null&&state.optBoolean("leader")?"   ·   Хост комнаты":""));
            if(lastView!=null)Pictures.avatar(me,lastView,lastView.optString("me"));
            participants(state.getJSONArray("peers"));
            microphone.setEnabled(ready||!c.muted);
            microphone.setAlpha(microphone.isEnabled()?1f:0.55f);
            microphone.setText(c.muted?"Микрофон выкл.":"Микрофон вкл.");
            loud.setText(c.loud?"Громкая связь вкл.":"Громкая связь выкл.");
            mute.setText(c.listening?"Звук вкл.":"Звук выкл.");
            if(c.error!=null){toast(c.error);c.error=null;}
        }catch(Exception e){if(CallService.link==null)home();}
        timer.postDelayed(this::refresh,200);
    }

    private LinearLayout social;
    private JSONObject lastView;
    private boolean signed,expanded=true;
    private ChatDialog dialog;
    private org.json.JSONArray renderedLines;
    private void chat(String id,String label,boolean contact){
        Chats store=Social.chats;
        if(store==null){toast("История пока недоступна");return;}
        dialog=new ChatDialog(this,store,id,label,contact&&!room?()->invite(id):null);
        dialog.show();
    }
    @Override protected void onDestroy(){
        pictures.stop();
        if(dialog!=null)dialog.dismiss();
        super.onDestroy();
    }
    private String inviteTarget;
    void accountChanged(){
        if(dialog!=null)dialog.dismiss();
        Social.reset(this);
        Social.subscribe(this);
        Social.tick(this,true);
        if(room)showRoom();else home();
        if(signed&&Build.VERSION.SDK_INT>=33&&!prefs.getBoolean("notificationAsked",false)){
            prefs.edit().putBoolean("notificationAsked",true).apply();
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS},2);
        }
    }
    void socialResult(String message,String link){
        runOnUiThread(()->{
            if(isDestroyed()||isFinishing())return;
            if(!message.isEmpty())toast(message);
            if(!link.isEmpty()&&(!room||link.startsWith("zvonilka://room/")))begin(link);
        });
    }
    private void socialSection(){
        if(!signed)return;
        social=new LinearLayout(this);
        social.setOrientation(LinearLayout.VERTICAL);
        content.addView(social,new LinearLayout.LayoutParams(-1,-2));
        renderSocial();
    }
    private TextView item(LinearLayout parent,String text,int weight,View.OnClickListener click){
        TextView t=new TextView(this);
        t.setText(text);t.setTextColor(FG);t.setSingleLine();t.setEllipsize(TextUtils.TruncateAt.END);
        t.setTextSize(16);t.setGravity(weight==0?Gravity.CENTER:Gravity.CENTER_VERTICAL);
        t.setOnClickListener(click);
        parent.addView(t,new LinearLayout.LayoutParams(weight==0?dp(48):0,dp(46),weight));
        return t;
    }
    private LinearLayout line(){
        LinearLayout row=new LinearLayout(this);social.addView(row,new LinearLayout.LayoutParams(-1,-2));
        return row;
    }
    private void renderSocial(){
        lastView=Social.current();
        social.removeAllViews();
        String nick=lastView==null?"":lastView.optString("name","");
        if(!nick.isEmpty()&&!room){
            name.setText(nick);
            prefs.edit().putString("name",nick).apply();
        }
        if(!room){
            TextView profile=item(line(),nick.isEmpty()?"Аккаунт":nick,1,v->profile());
            trailing(profile,R.drawable.ic_down);
            if(lastView!=null)Pictures.avatar(profile,lastView,lastView.optString("me"));
        }
        Chats store=Social.chats;
        renderedLines=store==null?null:store.lines();
        if(lastView==null)item(line(),"Нет связи с контактами",1,v->Social.tick(this,true));
        org.json.JSONArray inbox=lastView==null?null:lastView.optJSONArray("invites");
        if(inbox!=null&&inbox.length()>0)item(line(),"Приглашения",1,null).setTextColor(DIM);
        if(inbox!=null)for(int i=0;i<inbox.length();i++){
            JSONObject inv=inbox.optJSONObject(i);
            LinearLayout row=line();
            row.setBackground(new android.graphics.drawable.GradientDrawable(android.graphics.drawable.GradientDrawable.Orientation.LEFT_RIGHT,new int[]{0xff29683b,0xff193320}));
            item(row,"  "+inv.optString("name"),1,v->menu(inv.optString("sender"),inv.optString("name"),0));
            iconButton(row,R.drawable.ic_close,"Отклонить",v->command("decline",inv.optString("id"),0));
            iconButton(row,R.drawable.ic_enter,"Войти",v->{
                if(room)toast("Сначала выйдите из текущей комнаты");
                else command("accept",inv.optString("id"),0);
            });
        }
        if(lastView!=null)renderRooms();
        org.json.JSONArray book=lastView==null?null:lastView.optJSONArray("contacts");
        if(book==null)book=new org.json.JSONArray();
        TextView heading=item(line(),"Контакты",1,v->{expanded=!expanded;renderSocial();});
        heading.setTextColor(DIM);trailing(heading,expanded?R.drawable.ic_up:R.drawable.ic_down);
        if(!expanded)return;
        java.util.HashSet<String> seen=new java.util.HashSet<>();
        for(int i=0;i<book.length();i++){
            JSONObject p=book.optJSONObject(i);
            String id=p.optString("id"),label=p.optString("name");
            seen.add(id);
            LinearLayout row=line();
            TextView contact=item(row,label+(p.optInt("blocked")==1?"   ·   блок":store!=null&&store.unread(id)?"   ·   новое":""),1,v->{
                if(p.optInt("blocked")==1)menu(id,label,0);else chat(id,label,true);
            });
            Pictures.avatar(contact,lastView,id);
            iconButton(row,R.drawable.ic_more,"Меню контакта",v->menu(id,label,0));
        }
        if(book.length()==0&&lastView!=null)item(line(),"Добавление доступно в звонке",1,null).setTextColor(DIM);
        boolean others=false;
        if(renderedLines!=null)for(int i=renderedLines.length()-1;i>=0;i--){
            JSONObject msg=renderedLines.optJSONObject(i);
            String id=msg.optString("peer"),label=msg.optString("name");
            if(msg.optBoolean("mine")||msg.optBoolean("deleted")||!seen.add(id))continue;
            if(!others){item(line(),"Сообщения",1,null).setTextColor(DIM);others=true;}
            LinearLayout row=line();
            item(row,label+(store.unread(id)?"   ·   новое":""),1,v->chat(id,label,false));
            iconButton(row,R.drawable.ic_more,"Меню",v->menu(id,label,0));
        }
    }
    private void loadRoom(String link){
        if(!signed){toast("Для постоянной комнаты войдите в аккаунт");return;}
        try{Social.submit(this,new JSONObject().put("action","room_join").put("link",link),this);}
        catch(Exception e){toast("Проверьте ссылку");}
    }
    private void savedCommand(String action,String id,String title){
        try{
            JSONObject op=new JSONObject().put("action",action).put("id",id);
            if(title!=null)op.put("title",title);
            Social.submit(this,op,this);
        }catch(Exception e){toast("Повторите позже");}
    }
    private void roomName(JSONObject r){
        EditText text=new EditText(this);
        text.setSingleLine();text.setHint("Название комнаты");
        text.setFilters(new InputFilter[]{new InputFilter.LengthFilter(32)});
        if(r!=null)text.setText(r.optString("title"));
        new AlertDialog.Builder(this).setTitle(r==null?"Постоянная комната":"Переименовать комнату").setView(text)
            .setPositiveButton(r==null?"Создать комнату":"Сохранить",(d,k)->{
                String s=text.getText().toString().trim();
                if(!s.isEmpty())savedCommand(r==null?"room_create":"room_rename",r==null?"":r.optString("id"),s);
                else toast("Введите название комнаты");
            }).setNegativeButton("Отмена",null).show();
    }
    private void roomMenu(JSONObject r,boolean own){
        String id=r.optString("id");
        java.util.ArrayList<String> items=new java.util.ArrayList<>();
        items.add("Скопировать ссылку");
        if(own||r.optInt("admin")==1){items.add("Переименовать");items.add("Заменить ссылку");}
        if(own&&r.optJSONArray("members")!=null&&r.optJSONArray("members").length()>1)items.add("Администраторы");
        items.add(own?"Удалить комнату для всех":"Покинуть комнату навсегда");
        new AlertDialog.Builder(this).setTitle(r.optString("title")).setItems(items.toArray(new String[0]),(d,i)->{
            switch(items.get(i)){
                case "Скопировать ссылку":copy(r.optString("link"),"Ссылка скопирована");break;
                case "Переименовать":roomName(r);break;
                case "Администраторы":{
                    JSONArray members=r.optJSONArray("members");
                    java.util.LinkedHashMap<String,JSONObject> users=new java.util.LinkedHashMap<>();
                    for(int n=0;n<members.length();n++){
                        JSONObject p=members.optJSONObject(n);
                        if(!r.optString("owner").equals(p.optString("id")))users.put(p.optString("id"),p);
                    }
                    JSONObject[] rows=users.values().toArray(new JSONObject[0]);
                    String[] labels=new String[rows.length];
                    for(int n=0;n<rows.length;n++)labels[n]=rows[n].optString("name")+(rows[n].optInt("admin")==1?" · Снять права":" · Назначить");
                    new AlertDialog.Builder(this).setItems(labels,(dlg,n)->{
                        try{Social.submit(this,new JSONObject().put("action","room_admin").put("id",id)
                            .put("target",rows[n].optString("id")).put("enabled",rows[n].optInt("admin")==0),this);}
                        catch(Exception e){toast("Повторите позже");}
                    }).show();
                    break;
                }
                default:
                    String op=items.get(i).equals("Заменить ссылку")?"room_rotate":own?"room_delete":"room_forget";
                    new AlertDialog.Builder(this).setMessage(items.get(i)+"?").setNegativeButton("Отмена",null)
                        .setPositiveButton("Подтвердить",(dlg,k)->savedCommand(op,id,null)).show();
            }
        }).show();
    }
    private void renderRooms(){
        JSONArray rooms=lastView.optJSONArray("rooms");
        JSONObject active=Social.room();
        if(active!=null){
            JSONArray members=active.optJSONArray("members");
            boolean first=true;
            if(members!=null)for(int j=0;j<members.length();j++){
                JSONObject p=members.optJSONObject(j);
                if(!p.optString("key").isEmpty()||lastView.optString("me").equals(p.optString("id")))continue;
                if(first){item(line(),"Вне звонка",1,null).setTextColor(DIM);first=false;}
                item(line(),p.optString("name")+(active.optString("owner").equals(p.optString("id"))?" · Владелец":""),1,null).setTextColor(DIM);
            }
        }
        LinearLayout row=line();
        item(row,"Комнаты",1,null).setTextColor(DIM);
        iconButton(row,R.drawable.ic_plus,"Создать комнату",v->{
            String[] options=room?new String[]{"Создать постоянную комнату","Войти по ссылке"}:
                new String[]{"Создать постоянную комнату","Войти по ссылке","Создать временную комнату"};
            new AlertDialog.Builder(this).setItems(options,(d,k)->{if(k==0)roomName(null);else if(k==1)join();else begin("");}).show();
        });
        if(rooms==null)return;
        for(boolean own:new boolean[]{true,false}){
            boolean first=true;
            for(int j=0;j<rooms.length();j++){
                JSONObject r=rooms.optJSONObject(j);
                if(own!=lastView.optString("me").equals(r.optString("owner")))continue;
                if(first){item(line(),own?"Мои":"Другие",1,null).setTextColor(DIM);first=false;}
                LinearLayout entry=line();
                boolean here=active!=null&&r.optString("id").equals(active.optString("id"));
                if(here)entry.setBackgroundColor(PANEL);
                item(entry,r.optString("title")+"    "+r.optInt("count"),1,v->{if(!here)savedCommand("room_enter",r.optString("id"),null);});
                iconButton(entry,R.drawable.ic_more,"Управление комнатой",v->roomMenu(r,own));
            }
        }
    }
    void avatar(String value){
        try{Social.submit(this,new JSONObject().put("action","avatar").put("avatar",value),this);}
        catch(Exception e){toast("Не удалось обновить аватарку");}
    }
    private void profile(){
        JSONObject avatars=lastView==null?null:lastView.optJSONObject("avatars");
        boolean has=avatars!=null&&avatars.has(lastView.optString("me"));
        String[] actions=has?new String[]{"Изменить ник","Аккаунт","Изменить аватарку","Удалить аватарку"}:new String[]{"Изменить ник","Аккаунт","Выбрать аватарку"};
        new AlertDialog.Builder(this).setItems(actions,(d,i)->{
            if(i==2){pictures.pick(null);return;}
            if(i==3){avatar("");return;}
            if(i==1){new Account(this).show();return;}
            EditText field=new EditText(this);
            field.setSingleLine();field.setFilters(new InputFilter[]{new InputFilter.LengthFilter(24)});
            field.setText(name.getText());
            new AlertDialog.Builder(this).setTitle("Ник").setView(field)
                .setPositiveButton("Сохранить",(dialog,k)->command("rename",field.getText().toString().trim(),0))
                .setNegativeButton("Отмена",null).show();
        }).show();
    }
    private void participant(int slot){
        org.json.JSONArray people=lastView==null?null:lastView.optJSONArray("people");
        if(people!=null)for(int j=0;j<people.length();j++){
            JSONObject p=people.optJSONObject(j);
            if(p.optInt("slot")==slot){menu(p.optString("id"),p.optString("name"),slot);return;}
        }
        toast("Аккаунт пока не подтверждён в комнате");
    }
    private void invite(String id){
        if(!room){inviteTarget=id;begin("");}
        else if(CallService.host||Social.room()!=null)command("invite",id,0);
        else toast("Приглашать может создатель комнаты");
    }
    private void menu(String id,String label,int slot){
        org.json.JSONArray list=lastView==null?null:lastView.optJSONArray("contacts");
        boolean added=false,blocked=false;
        if(list!=null)for(int i=0;i<list.length();i++){
            JSONObject p=list.optJSONObject(i);
            if(id.equals(p.optString("id"))){added=p.optInt("contact")==1;blocked=p.optInt("blocked")==1;}
        }
        java.util.ArrayList<String> choices=new java.util.ArrayList<>();
        if(added){
            if(!room||CallService.host||Social.room()!=null)choices.add(room?"Пригласить в комнату":"Создать комнату");
            choices.add("Удалить контакт");
        }else if(slot>0)choices.add("Добавить контакт");
        choices.add(Social.quiet(this,id)?"Включить уведомления":"Отключить уведомления");
        choices.add(blocked?"Разблокировать":"Заблокировать контакт");
        new AlertDialog.Builder(this).setTitle(label).setItems(choices.toArray(new String[0]),(d,i)->{
            switch(choices.get(i)){
                case "Включить уведомления":Social.silence(this,id,false);break;
                case "Отключить уведомления":Social.silence(this,id,true);break;
                case "Добавить контакт":command("add",id,slot);break;
                case "Удалить контакт":
                    new AlertDialog.Builder(this).setMessage("Удалить «"+label+"» из контактов?")
                        .setNegativeButton("Отмена",null).setPositiveButton("Удалить",(dialog,k)->command("remove",id,0)).show();break;
                case "Разблокировать":command("unblock",id,0);break;
                case "Заблокировать контакт":command("block",id,0);break;
                default:invite(id);
            }
        }).show();
    }
    private void command(String action,String value,int slot){
        try{
            JSONObject op=new JSONObject().put("action",action);
            if(action.equals("rename"))op.put("name",value);
            else if(action.equals("accept")||action.equals("decline"))op.put("id",value);
            else op.put("target",value).put("slot",slot);
            if(action.equals("invite"))op.put("link",CallService.link);
            Social.submit(this,op,this);
        }catch(Exception e){toast("Повторите позже");}
    }
}
