package org.zvonilka.app;

import android.app.Dialog;
import android.app.AlertDialog;
import android.content.*;
import android.graphics.Typeface;
import android.os.Bundle;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.view.*;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputContentInfo;
import android.net.Uri;
import android.widget.*;
import org.json.*;

final class ChatDialog extends Dialog {
    private final MainActivity owner;
    private final Chats store;
    private final String peer,nick;
    private final Runnable invite;
    private LinearLayout history;
    private ScrollView scroll;
    private EditText input,search;
    private TextView status,context,find;
    private JSONObject editing,reply;
    private String original="";
    private String photo="";
    private LinearLayout attachment;
    private ImageView preview;
    private boolean sending;
    boolean canAttach(){return isShowing()&&store==Social.chats&&!sending&&editing==null;}
    private boolean pasteImage(){
        if(!canAttach())return false;
        ClipboardManager clipboard=owner.getSystemService(ClipboardManager.class);
        try{
            Uri uri=Pictures.clipboardImage(clipboard.getPrimaryClip());
            if(uri==null)return false;
            owner.pictures.paste(this,uri,()->{});
        }catch(SecurityException ex){owner.pictures.note("Нет доступа к буферу обмена");}
        return true;
    }
    private final class Composer extends EditText {
        Composer(Context context){super(context);}
        @Override public boolean onTextContextMenuItem(int id){
            if(id==android.R.id.paste&&pasteImage())return true;
            return super.onTextContextMenuItem(id);
        }
        @Override public InputConnection onCreateInputConnection(EditorInfo info){
            InputConnection base=super.onCreateInputConnection(info);
            if(base==null)return null;
            info.contentMimeTypes=new String[]{"image/png","image/jpeg"};
            return new InputConnectionWrapper(base,false){
                @Override public boolean commitContent(InputContentInfo image,int flags,Bundle options){
                    if(!canAttach()||image==null||!image.getDescription().hasMimeType("image/*")
                        ||!"content".equals(image.getContentUri().getScheme()))return false;
                    boolean grant=(flags&InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION)!=0;
                    try{
                        if(grant)image.requestPermission();
                        owner.pictures.paste(ChatDialog.this,image.getContentUri(),()->{if(grant)image.releasePermission();});
                        return true;
                    }catch(SecurityException ex){return false;}
                }
            };
        }
    }
    void attach(String handle,android.graphics.Bitmap bitmap){
        if(!photo.isEmpty())Native.forgetPhoto(photo);
        photo=handle;
        preview.setImageBitmap(bitmap);
        attachment.setVisibility(handle.isEmpty()?View.GONE:View.VISIBLE);
    }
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
        Pictures.avatar(title,Social.current(),peer);
        title.setSingleLine();title.setEllipsize(TextUtils.TruncateAt.END);
        row.addView(title,new LinearLayout.LayoutParams(0,-2,1));
        search=new EditText(getContext());search.setHint("Поиск по сообщениям…");
        search.setSingleLine();search.setVisibility(View.GONE);search.setSaveEnabled(false);search.setTextSize(15);
        root.addView(search,new LinearLayout.LayoutParams(-1,dp(46)));
        find=text("Поиск",14,0xffbbbbc2);find.setGravity(Gravity.CENTER);
        row.addView(find,new LinearLayout.LayoutParams(dp(60),dp(46)));
        find.setOnClickListener(v->{
            boolean open=search.getVisibility()!=View.VISIBLE;
            search.setVisibility(open?View.VISIBLE:View.GONE);find.setText(open?"Готово":"Поиск");
            if(open)search.requestFocus();else search.setText("");
        });
        search.addTextChangedListener(new android.text.TextWatcher(){
            public void afterTextChanged(android.text.Editable s){shown=null;refresh();}
            public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            public void onTextChanged(CharSequence s,int start,int before,int count){}
        });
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
        context=text("",14,0xffb7c7e4);context.setPadding(0,dp(8),0,dp(8));
        context.setSingleLine(true);context.setEllipsize(TextUtils.TruncateAt.END);
        context.setVisibility(View.GONE);context.setOnClickListener(v->clearContext());root.addView(context);
        status=text("",13,0xffbbbbc2);root.addView(status);
        attachment=new LinearLayout(getContext());attachment.setGravity(Gravity.CENTER_VERTICAL);
        preview=new ImageView(getContext());attachment.addView(preview,new LinearLayout.LayoutParams(dp(78),dp(56)));
        preview.setOnClickListener(v->owner.pictures.open(photo));
        attachment.addView(text("Оригинал",14,0xffededee),new LinearLayout.LayoutParams(0,-2,1));
        TextView remove=text("Убрать",14,0xffcacacc);
        remove.setOnClickListener(v->{if(!sending)attach("",null);});
        remove.setGravity(Gravity.CENTER);attachment.addView(remove,new LinearLayout.LayoutParams(dp(78),dp(48)));
        attachment.setVisibility(View.GONE);root.addView(attachment);
        LinearLayout bar=new LinearLayout(getContext());
        bar.setBackgroundColor(0xff19191d);
        TextView pick=text("+",25,0xffededee);pick.setGravity(Gravity.CENTER);pick.setContentDescription("Прикрепить изображение");
        pick.setOnClickListener(v->{if(!sending&&editing==null)owner.pictures.pick(this);});
        pick.setOnLongClickListener(v->{
            if(!pasteImage())owner.pictures.note("В буфере нет доступной картинки");
            return true;
        });
        bar.addView(pick,new LinearLayout.LayoutParams(dp(42),dp(52)));
        input=new Composer(getContext());input.setBackgroundColor(0);input.setHint("Сообщение…");
        input.setPadding(dp(12),0,dp(4),0);
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_CAP_SENTENCES|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        input.setSingleLine(false);input.setMaxLines(4);input.setTextSize(16);
        input.setText(store.drafts.get(peer));input.setSelection(input.length());input.setSaveEnabled(false);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(1024)});
        input.setImeOptions(EditorInfo.IME_ACTION_SEND|EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        input.setOnEditorActionListener((v,action,event)->{
            if(action==EditorInfo.IME_ACTION_SEND||event!=null&&event.getKeyCode()==KeyEvent.KEYCODE_ENTER&&event.getAction()==KeyEvent.ACTION_DOWN){
                send();return true;
            }
            return false;
        });
        bar.addView(input,new LinearLayout.LayoutParams(0,-2,1));bar.setGravity(Gravity.CENTER_VERTICAL);bar.setMinimumHeight(dp(52));
        ImageButton send=new ImageButton(getContext());
        send.setImageResource(R.drawable.ic_send);send.setBackgroundColor(0);
        send.setContentDescription("Отправить");send.setOnClickListener(v->send());
        bar.addView(send,new LinearLayout.LayoutParams(dp(52),-1));
        root.addView(bar,new LinearLayout.LayoutParams(-1,-2));
        root.setOnApplyWindowInsetsListener((v,insets)->{
            v.setPadding(dp(16)+insets.getSystemWindowInsetLeft(),dp(12)+insets.getSystemWindowInsetTop(),
                dp(16)+insets.getSystemWindowInsetRight(),dp(12)+insets.getSystemWindowInsetBottom());
            return insets;
        });
        setContentView(root);
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        setOnDismissListener(d->{
            if(!sending&&!photo.isEmpty())Native.forgetPhoto(photo);
            store.drafts.put(peer,editing==null?input.getText().toString():original);
            store.focus("");
        });
        store.focus(peer);
        owner.getSystemService(android.app.NotificationManager.class).cancel(peer,869);
        refresh();
    }
    private String ref(JSONObject l){return (l.optBoolean("mine")?"+":"-")+l.optString("id");}
    private String summary(JSONObject l){return l.optString("text").isEmpty()?"Фото":l.optString("text");}
    private void clearContext(){
        if(editing!=null){input.setText(original);input.setSelection(input.length());}
        editing=reply=null;context.setVisibility(View.GONE);
    }
    private void action(JSONObject l,String op){
        try{
            JSONObject cmd=new JSONObject().put("op",op).put("peer",peer).put("mine",l.optBoolean("mine")).put("id",l.optString("id"));
            Social.change(owner,cmd,ok->{
                if(!ok)Toast.makeText(owner,"Не удалось изменить сообщение",Toast.LENGTH_SHORT).show();
                if(editing==l||reply==l)clearContext();
                refresh();
            });
        }catch(JSONException ignored){}
    }
    private void menu(JSONObject l){
        java.util.LinkedHashMap<String,String> items=new java.util.LinkedHashMap<>();
        if(!l.optBoolean("deleted")){
            items.put("reply","Ответить");
            if(!l.optString("text").isEmpty())items.put("copy","Копировать");
            if(l.optBoolean("mine"))items.put("edit","Изменить");
        }
        if(l.optBoolean("failed"))items.put("retry","Повторить");
        if(l.optBoolean("pending"))items.put("cancel","Отменить отправку");
        else{
            items.put("local","Удалить у себя");
            if(l.optBoolean("mine")&&!l.optBoolean("deleted"))items.put("delete","Удалить у обоих");
        }
        new AlertDialog.Builder(getContext()).setItems(items.values().toArray(new String[0]),(d,i)->{
            String op=items.keySet().toArray(new String[0])[i],s=l.optString("text");
            if(op.equals("copy")){
                owner.getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Звонилка",s));return;
            }
            if(op.equals("reply")||op.equals("edit")){
                if(op.equals("edit")&&!photo.isEmpty()){owner.pictures.note("Сначала уберите вложение");return;}
                clearContext();
                if(op.equals("edit")){editing=l;original=input.getText().toString();input.setText(s);input.setSelection(input.length());}
                else reply=l;
                context.setText("×   "+(editing!=null?"Изменение":"Ответ")+" · "+summary(l));
                context.setVisibility(View.VISIBLE);input.requestFocus();
                owner.getSystemService(android.view.inputmethod.InputMethodManager.class).showSoftInput(input,0);return;
            }
            if(op.equals("retry")){action(l,op);return;}
            new AlertDialog.Builder(getContext()).setMessage(items.get(op)+"?").setNegativeButton("Назад",null)
                .setPositiveButton(items.get(op),(dlg,n)->action(l,op)).show();
        }).show();
    }
    private void send(){
        if(!input.isEnabled())return;
        String s=input.getText().toString().trim();
        if(s.isEmpty()&&photo.isEmpty()&&(editing==null||editing.optString("photo").isEmpty()))return;
        try{
            JSONObject cmd=new JSONObject().put("op","send").put("peer",peer).put("name",nick).put("text",s);
            if(!photo.isEmpty())cmd.put("photo",photo);
            if(editing!=null)cmd.put("op","edit").put("id",editing.getString("id")).put("mine",true);
            if(reply!=null)cmd.put("reply",ref(reply));
            input.setEnabled(false);sending=true;
            Social.change(owner,cmd,ok->{
                sending=false;
                if(ok){photo="";attach("",null);}
                else if(!isShowing()&&!photo.isEmpty())Native.forgetPhoto(photo);
                input.setEnabled(true);
                if(ok){find.setText("Поиск");search.setVisibility(View.GONE);search.setText("");input.setText("");clearContext();store.drafts.remove(peer);refresh();scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));}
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
        java.util.HashMap<String,String> quotes=new java.util.HashMap<>();
        for(int i=0;i<lines.length();i++){
            JSONObject l=lines.optJSONObject(i);
            if(peer.equals(l.optString("peer"))&&!l.optBoolean("deleted"))quotes.put(ref(l),summary(l));
        }
        String query=search.getText().toString().trim().toLowerCase(java.util.Locale.ROOT);
        java.text.DateFormat date=new java.text.SimpleDateFormat("dd.MM HH:mm",java.util.Locale.getDefault());
        for(int i=0;i<lines.length();i++){
            JSONObject l=lines.optJSONObject(i);
            if(!peer.equals(l.optString("peer")))continue;
            boolean mine=l.optBoolean("mine"),failed=l.optBoolean("failed");
            if(l.optBoolean("deleted")&&!(mine&&failed))continue;
            if(!query.isEmpty()&&!l.optString("text").toLowerCase(java.util.Locale.ROOT).contains(query))continue;
            LinearLayout tile=new LinearLayout(getContext());tile.setOrientation(LinearLayout.VERTICAL);
            tile.setPadding(dp(10),dp(4),dp(10),dp(4));tile.setBackgroundColor(mine?0xff202125:0xff161618);
            LinearLayout.LayoutParams layout=new LinearLayout.LayoutParams(-1,-2);
            layout.setMargins(mine?dp(22):0,dp(8),mine?0:dp(22),0);history.addView(tile,layout);
            String note=l.optBoolean("deleted")?" · удаление не доставлено":failed?" · не доставлено":l.optBoolean("pending")?" · в очереди":mine?" · доставлено":"";
            String stamp=date.format(new java.util.Date(l.optLong("time")*1000));
            if(l.optInt("revision")>0&&!l.optBoolean("deleted"))stamp+=" · изм.";
            TextView label=text((mine?"Вы":nick)+" · "+stamp+note+"    •••",13,failed?0xffff9292:0xffa4a4ab);
            label.setPadding(0,dp(5),0,dp(6));tile.addView(label);
            label.setOnClickListener(v->menu(l));
            if(!l.optString("reply").isEmpty()){
                TextView quote=text("↳ "+quotes.getOrDefault(l.optString("reply"),"Сообщение удалено"),14,0xffa4a4ab);
                quote.setSingleLine(true);quote.setEllipsize(TextUtils.TruncateAt.END);tile.addView(quote);
            }
            String handle=l.optString("photo");
            if(!handle.isEmpty()){
                ImageView image=owner.pictures.thumbnail(handle);
                image.setOnLongClickListener(v->{menu(l);return true;});
                tile.addView(image,new LinearLayout.LayoutParams(-1,dp(168)));
            }
            if(l.optString("text").isEmpty())continue;
            TextView body=text(l.optString("text"),16,0xffededee);
            body.setOnLongClickListener(v->{menu(l);return true;});
            body.setTextIsSelectable(false);body.setPadding(0,0,0,dp(5));tile.addView(body);
        }
        if(history.getChildCount()==0)history.addView(text(query.isEmpty()?"История хранится на этом устройстве":"Совпадений нет",14,0xffa4a4ab));
        if(bottom)scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));
        if(query.isEmpty()&&store.unread(peer))try{
            Social.change(owner,new JSONObject().put("op","read").put("peer",peer),ok->{});
        }catch(JSONException ignored){}
    }
}
