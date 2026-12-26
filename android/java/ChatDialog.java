package org.zvonilka.app;

import android.app.Dialog;
import android.graphics.Typeface;
import android.os.Bundle;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.view.*;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import org.json.*;

final class ChatDialog extends Dialog {
    private final MainActivity owner;
    private final Chats store;
    private final String peer,nick;
    private final Runnable invite;
    private LinearLayout history;
    private ScrollView scroll;
    private EditText input;
    private TextView status;
    private JSONArray shown;

    ChatDialog(MainActivity a,Chats chats,String id,String name,Runnable call){
        super(a,android.R.style.Theme_Material_NoActionBar);
        owner=a;store=chats;peer=id;nick=name;invite=call;
    }
    private int dp(int n){return Math.round(n*owner.getResources().getDisplayMetrics().density);}
    private TextView text(String value,int size,int color){
        TextView t=new TextView(getContext());
        t.setText(value);t.setTextColor(color);t.setTextSize(size);return t;
    }
    @Override protected void onCreate(Bundle b){
        super.onCreate(b);
        LinearLayout root=new LinearLayout(getContext());
        root.setOrientation(LinearLayout.VERTICAL);root.setBackgroundColor(0xff0d0d0f);
        root.setPadding(dp(16),dp(12),dp(16),dp(12));
        LinearLayout row=new LinearLayout(getContext());
        row.setGravity(Gravity.CENTER_VERTICAL);
        root.addView(row,new LinearLayout.LayoutParams(-1,dp(54)));
        ImageButton close=new ImageButton(getContext());
        close.setImageResource(R.drawable.ic_close);close.setBackgroundColor(0);
        close.setContentDescription("Закрыть чат");close.setOnClickListener(v->dismiss());
        row.addView(close,new LinearLayout.LayoutParams(dp(42),dp(48)));
        TextView title=text(nick,18,0xffededee);title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setSingleLine();title.setEllipsize(TextUtils.TruncateAt.END);
        row.addView(title,new LinearLayout.LayoutParams(0,-2,1));
        if(invite!=null){
            TextView call=text("Создать комнату",14,0xffededee);
            call.setGravity(Gravity.CENTER);call.setBackgroundColor(0xff26262a);
            call.setPadding(dp(10),0,dp(10),0);
            call.setOnClickListener(v->{dismiss();invite.run();});
            row.addView(call,new LinearLayout.LayoutParams(-2,dp(42)));
        }
        scroll=new ScrollView(getContext());
        history=new LinearLayout(getContext());history.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(history);
        root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        status=text("",13,0xffbbbbc2);root.addView(status);
        LinearLayout bar=new LinearLayout(getContext());
        bar.setBackgroundColor(0xff19191d);
        input=new EditText(getContext());input.setBackgroundColor(0);input.setHint("Сообщение…");
        input.setPadding(dp(12),0,dp(4),0);
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_CAP_SENTENCES|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setSingleLine();input.setTextSize(16);input.setSaveEnabled(false);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(1024)});
        input.setImeOptions(EditorInfo.IME_ACTION_SEND|EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        input.setOnEditorActionListener((v,action,event)->{
            if(action==EditorInfo.IME_ACTION_SEND||event!=null&&event.getKeyCode()==KeyEvent.KEYCODE_ENTER&&event.getAction()==KeyEvent.ACTION_DOWN){
                send();return true;
            }
            return false;
        });
        bar.addView(input,new LinearLayout.LayoutParams(0,-1,1));
        ImageButton send=new ImageButton(getContext());
        send.setImageResource(R.drawable.ic_send);send.setBackgroundColor(0);
        send.setContentDescription("Отправить");send.setOnClickListener(v->send());
        bar.addView(send,new LinearLayout.LayoutParams(dp(52),-1));
        root.addView(bar,new LinearLayout.LayoutParams(-1,dp(52)));
        root.setOnApplyWindowInsetsListener((v,insets)->{
            v.setPadding(dp(16)+insets.getSystemWindowInsetLeft(),dp(12)+insets.getSystemWindowInsetTop(),
                dp(16)+insets.getSystemWindowInsetRight(),dp(12)+insets.getSystemWindowInsetBottom());
            return insets;
        });
        setContentView(root);
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        setOnDismissListener(d->store.focus(""));
        store.focus(peer);
        refresh();
    }
    private void send(){
        if(!input.isEnabled())return;
        String s=input.getText().toString().trim();
        if(s.isEmpty())return;
        try{
            JSONObject cmd=new JSONObject().put("op","send").put("peer",peer).put("name",nick).put("text",s);
            input.setEnabled(false);
            Social.change(owner,cmd,ok->{
                input.setEnabled(true);
                if(ok){input.setText("");refresh();scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));}
                else Toast.makeText(owner,"Сообщение не сохранено. Проверьте длину и место на устройстве",Toast.LENGTH_LONG).show();
            });
        }catch(JSONException ignored){}
    }
    void refresh(){
        if(store!=Social.chats){dismiss();return;}
        status.setText(Social.chatFailure);
        status.setVisibility(Social.chatFailure==null?View.GONE:View.VISIBLE);
        JSONArray lines=store.lines();
        if(shown==lines)return;
        boolean bottom=shown==null||!scroll.canScrollVertically(1);
        shown=lines;history.removeAllViews();
        for(int i=0;i<lines.length();i++){
            JSONObject l=lines.optJSONObject(i);
            if(!peer.equals(l.optString("peer")))continue;
            boolean mine=l.optBoolean("mine"),failed=l.optBoolean("failed");
            String note=failed?" · не доставлено":l.optBoolean("pending")?" · в очереди":mine?" · доставлено":"";
            TextView label=text((mine?"Вы":nick)+note,13,failed?0xffff9292:0xffa4a4ab);
            label.setPadding(0,dp(12),0,dp(2));history.addView(label);
            TextView body=text(l.optString("text"),16,0xffededee);
            body.setTextIsSelectable(true);body.setPadding(0,0,0,dp(5));history.addView(body);
        }
        if(history.getChildCount()==0)history.addView(text("История хранится на этом устройстве",14,0xffa4a4ab));
        if(bottom)scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));
        if(store.unread(peer))try{
            Social.change(owner,new JSONObject().put("op","read").put("peer",peer),ok->{});
        }catch(JSONException ignored){}
    }
}
