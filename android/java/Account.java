package org.zvonilka.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.text.InputFilter;
import android.text.InputType;
import android.util.Base64;
import android.view.View;
import android.widget.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONObject;

// Account sessions never enter the room service or its diagnostics.
final class Account {
    private static final String ALIAS="org.zvonilka.session.v1";
    private final Activity activity;
    private final SharedPreferences storage;
    private final EditText field;
    private final TextView note;
    private final Button submit, reset;
    private AlertDialog dialog;
    private String challenge, token;

    Account(Activity a){
        activity=a;
        storage=a.getSharedPreferences("account",Context.MODE_PRIVATE);
        field=new EditText(a);
        note=new TextView(a);
        submit=new Button(a);
        reset=new Button(a);
    }
    void show(){
        LinearLayout body=new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        int p=(int)(20*activity.getResources().getDisplayMetrics().density);
        body.setPadding(p,p,p,0);
        field.setSingleLine();
        field.setSaveEnabled(false);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        body.addView(field);
        note.setPadding(0,p/2,0,p/2);
        body.addView(note);
        submit.setAllCaps(false);
        submit.setOnClickListener(v->run(token!=null?"logout":challenge==null?"code":"verify"));
        body.addView(submit);
        reset.setText("Изменить почту или запросить код ещё раз");
        reset.setAllCaps(false);
        reset.setOnClickListener(v->{challenge=null;render("");});
        body.addView(reset);
        ScrollView scroll=new ScrollView(activity);scroll.addView(body);
        dialog=new AlertDialog.Builder(activity).setTitle("Аккаунт").setView(scroll).setNegativeButton("Назад",null).show();
        run("open");
    }
    private void render(String message){
        boolean code=challenge!=null;
        note.setText(message);
        field.setText("");
        field.setEnabled(true);
        submit.setEnabled(true);
        reset.setEnabled(true);
        field.setVisibility(token==null?View.VISIBLE:View.GONE);
        field.setHint(code?"Код из письма":"Почта для входа или регистрации");
        field.setInputType(code?InputType.TYPE_CLASS_NUMBER:
            InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        field.setFilters(new InputFilter[]{new InputFilter.LengthFilter(code?6:254)});
        reset.setVisibility(code?View.VISIBLE:View.GONE);
        submit.setText(token!=null?"Выйти на этом устройстве":code?"Войти":"Получить код");
    }
    private void run(String op){
        String input=field.getText().toString().trim();
        field.setEnabled(false);submit.setEnabled(false);reset.setEnabled(false);
        note.setText("Подождите…");
        new Thread(()->{
            String message;
            try{message=execute(op,input);}
            catch(Exception e){message="Не удалось выполнить вход или сохранить сеанс";}
            final String result=message;
            activity.runOnUiThread(()->{
                if(activity.isDestroyed())return;
                if((op.equals("verify")&&token!=null)||op.equals("logout")&&token==null){
                    dialog.dismiss();
                    ((MainActivity)activity).accountChanged();
                }else if(dialog.isShowing())render(result);
            });
        },"zv-account").start();
    }
    private String execute(String op,String input)throws Exception{
        if(op.equals("open")){
            try{token=read();}catch(Exception e){return "Не удалось восстановить сеанс. Войдите заново";}
            if(token==null)return "";
            op="me";
        }
        JSONObject request=new JSONObject().put("op",op);
        if(op.equals("code"))request.put("email",input);
        else if(op.equals("verify"))request.put("challenge",challenge).put("code",input);
        else request.put("token",token);
        JSONObject reply=new JSONObject(Native.account(request.toString()));
        switch(reply.getString("kind")){
            case "sent":
                challenge=reply.getString("challenge");
                return "Код отправлен. Он действует 5 минут";
            case "signed_in":
                challenge=null;
                token=reply.getString("token");
                save(token);
                return "Вы вошли в аккаунт";
            case "active":return "Вы вошли в аккаунт";
            case "signed_out":
                token=null;
                if(!storage.edit().clear().commit())return "Не удалось удалить локальные данные";
                return "Вы вышли из аккаунта";
            default:return reply.getString("message");
        }
    }
    private static SecretKey key(String alias)throws Exception{
        KeyStore keys=KeyStore.getInstance("AndroidKeyStore");
        keys.load(null);
        if(keys.containsAlias(alias))return (SecretKey)keys.getKey(alias,null);
        KeyGenerator g=KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore");
        g.init(new KeyGenParameterSpec.Builder(alias,KeyProperties.PURPOSE_ENCRYPT|KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
        return g.generateKey();
    }
    private void save(String value)throws Exception{
        encrypt(storage,ALIAS,value);
    }
    static void encrypt(SharedPreferences storage,String alias,String value)throws Exception{
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE,key(alias));
        byte[] ciphertext=cipher.doFinal(value.getBytes(StandardCharsets.UTF_8));
        if(!storage.edit().putString("iv",Base64.encodeToString(cipher.getIV(),Base64.NO_WRAP))
            .putString("data",Base64.encodeToString(ciphertext,Base64.NO_WRAP)).commit()) throw new java.io.IOException();
    }
    private String read()throws Exception{
        return read(activity);
    }
    static String read(Context c)throws Exception{
        SharedPreferences storage=c.getSharedPreferences("account",Context.MODE_PRIVATE);
        return decrypt(storage,ALIAS);
    }
    static String decrypt(SharedPreferences storage,String alias)throws Exception{
        String encoded=storage.getString("data",null);
        if(encoded==null)return null;
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");
        byte[] iv=Base64.decode(storage.getString("iv",""),Base64.NO_WRAP);
        cipher.init(Cipher.DECRYPT_MODE,key(alias),new GCMParameterSpec(128,iv));
        return new String(cipher.doFinal(Base64.decode(encoded,Base64.NO_WRAP)),StandardCharsets.UTF_8);
    }
}
