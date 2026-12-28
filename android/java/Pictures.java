package org.zvonilka.app;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.graphics.drawable.BitmapDrawable;
import android.media.ExifInterface;
import android.net.Uri;
import android.util.Base64;
import android.view.*;
import android.widget.*;
import java.io.*;
import org.json.JSONObject;

final class Pictures {
    static final int CHAT=761, PROFILE=762, EXPORT=763;
    private final MainActivity activity;
    private ChatDialog target;
    private String exporting;
    private String account;
    private final java.util.concurrent.ExecutorService worker=java.util.concurrent.Executors.newSingleThreadExecutor();
    Pictures(MainActivity a){activity=a;}
    void stop(){worker.shutdownNow();}
    static byte[] read(InputStream input,int max)throws IOException{
        if(input==null)throw new IOException();
        try(InputStream in=input;ByteArrayOutputStream out=new ByteArrayOutputStream()){
            byte[] buf=new byte[32768];int n;
            while((n=in.read(buf))!=-1){
                if(out.size()+n>max)throw new IOException();
                out.write(buf,0,n);
            }
            return out.toByteArray();
        }
    }
    static Bitmap decode(byte[] bytes,int edge){
        if(bytes==null)return null;
        BitmapFactory.Options o=new BitmapFactory.Options();
        o.inJustDecodeBounds=true;BitmapFactory.decodeByteArray(bytes,0,bytes.length,o);
        if(!"image/jpeg".equals(o.outMimeType)&&!"image/png".equals(o.outMimeType))return null;
        if(o.outWidth<1||o.outHeight<1||Math.max(o.outWidth,o.outHeight)>8192||
            (long)o.outWidth*o.outHeight>24000000L||edge==96&&Math.max(o.outWidth,o.outHeight)>96)return null;
        o.inJustDecodeBounds=false;o.inSampleSize=1;
        while(Math.max(o.outWidth,o.outHeight)>edge*o.inSampleSize*1.5)o.inSampleSize*=2;
        Bitmap b=BitmapFactory.decodeByteArray(bytes,0,bytes.length,o);
        if(b==null)return null;
        try{
            int rot=new ExifInterface(new ByteArrayInputStream(bytes)).getAttributeInt(ExifInterface.TAG_ORIENTATION,1);
            if(rot>=2&&rot<=8){
                Matrix m=new Matrix();
                m.setRotate(new int[]{0,0,0,180,180,90,90,-90,-90}[rot]);
                if(rot==2||rot==4||rot==5||rot==7)m.postScale(-1,1);
                b=Bitmap.createBitmap(b,0,0,b.getWidth(),b.getHeight(),m,true);
            }
        }catch(IOException ignored){}
        return b;
    }
    static String portrait(Bitmap b)throws IOException{
        int w=b.getWidth(),h=b.getHeight(),sz=Math.min(w,h),edge=Math.min(96,sz);
        Bitmap square=Bitmap.createScaledBitmap(Bitmap.createBitmap(b,(w-sz)/2,(h-sz)/2,sz,sz),edge,edge,true);
        for(int q:new int[]{84,72,56,40}){
            ByteArrayOutputStream out=new ByteArrayOutputStream();
            if(square.compress(Bitmap.CompressFormat.JPEG,q,out)&&out.size()<=6144)
                return Base64.encodeToString(out.toByteArray(),Base64.NO_WRAP);
        }
        throw new IOException();
    }
    static void avatar(TextView view,JSONObject snapshot,String id){
        JSONObject all=snapshot==null?null:snapshot.optJSONObject("avatars");
        String data=all==null?"":all.optString(id);
        if(data.equals(view.getTag(R.drawable.voice)))return;
        view.setTag(R.drawable.voice,data);
        BitmapDrawable d=null;
        if(!data.isEmpty())try{
            Bitmap b=decode(Base64.decode(data,Base64.NO_WRAP),96);
            if(b!=null){
                d=new BitmapDrawable(view.getResources(),b);
                int size=Math.round(view.getResources().getDisplayMetrics().density*26);
                d.setBounds(0,0,size,size);view.setCompoundDrawablePadding(size/3);
            }
        }catch(RuntimeException ignored){}
        view.setCompoundDrawables(d,null,view.getCompoundDrawables()[2],null);
    }
    void pick(ChatDialog chat){
        target=chat;
        JSONObject state=Social.current();
        account=state==null?"":state.optString("me");
        Intent picker=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("image/*").putExtra(Intent.EXTRA_MIME_TYPES,new String[]{"image/jpeg","image/png"});
        try{activity.startActivityForResult(picker,chat==null?PROFILE:CHAT);}
        catch(ActivityNotFoundException e){note("Не удалось открыть выбор файла");}
    }
    void note(String text){activity.runOnUiThread(()->{if(!activity.isDestroyed())Toast.makeText(activity,text,Toast.LENGTH_LONG).show();});}
    static Uri clipboardImage(ClipData clip){
        if(clip==null||!clip.getDescription().hasMimeType("image/*"))return null;
        for(int i=0;i<clip.getItemCount();i++){
            Uri u=clip.getItemAt(i).getUri();
            if(u!=null&&"content".equals(u.getScheme()))return u;
        }
        return null;
    }
    void paste(ChatDialog chat,Uri uri,Runnable release){
        load(CHAT,uri,chat,null,release);
    }
    void result(int code,Uri uri){
        if(code==EXPORT){
            String handle=exporting;exporting=null;
            if(handle!=null)worker.execute(()->{
                try(OutputStream stream=activity.getContentResolver().openOutputStream(uri,"wt")){
                    byte[] blob=Native.photoBytes(handle);
                    if(blob==null||stream==null)throw new IOException();
                    stream.write(blob);
                    note("Оригинал сохранён");
                }catch(Exception e){note("Не удалось сохранить изображение");}
            });
            return;
        }
        if(code!=PROFILE&&code!=CHAT)return;
        ChatDialog chat=target;target=null;
        load(code,uri,chat,account,()->{});
    }
    private void load(int code,Uri uri,ChatDialog chat,String expected,Runnable release){
        worker.execute(()->{
            try{
                byte[] blob=read(activity.getContentResolver().openInputStream(uri),(code==PROFILE?16:4)*1024*1024);
                Bitmap bitmap=decode(blob,512);
                if(bitmap==null)throw new IOException();
                String value=code==PROFILE?portrait(bitmap):Native.packPhoto(blob);
                if(value==null)throw new IOException();
                activity.runOnUiThread(()->{
                    JSONObject view=Social.current();
                    if(activity.isDestroyed()||code==PROFILE&&(view==null||expected==null||expected.isEmpty()||!view.optString("me").equals(expected))){
                        note("Профиль недоступен. Выберите изображение ещё раз");
                        if(code==CHAT)Native.forgetPhoto(value);
                        return;
                    }
                    if(code==PROFILE)activity.avatar(value);
                    else if(chat!=null&&chat.canAttach())chat.attach(value,bitmap);
                    else Native.forgetPhoto(value);
                });
            }catch(Exception e){note("Нужен доступный JPEG или PNG до 24 Мп и "+(code==PROFILE?16:4)+" МБ");}
            finally{release.run();}
        });
    }
    // ScrollView keeps every row attached. Load only rows actually drawn.
    private final android.util.LruCache<String,Bitmap> thumbs=new android.util.LruCache<>(16);
    private final java.util.HashSet<String> loading=new java.util.HashSet<>();
    ImageView thumbnail(String handle){
        ImageView view=new ImageView(activity){
            private boolean failed;
            @Override protected void onDraw(Canvas canvas){
                Bitmap b=thumbs.get(handle);
                if(b!=null){
                    float scale=Math.min((float)getWidth()/b.getWidth(),(float)getHeight()/b.getHeight());
                    float x=(getWidth()-b.getWidth()*scale)/2,y=(getHeight()-b.getHeight()*scale)/2;
                    canvas.drawBitmap(b,null,new RectF(x,y,getWidth()-x,getHeight()-y),new Paint(Paint.FILTER_BITMAP_FLAG));
                }else if(!failed&&!worker.isShutdown()&&loading.add(handle)){
                    worker.execute(()->{
                        Bitmap decoded=decode(Native.photoBytes(handle),384);
                        activity.runOnUiThread(()->{
                            loading.remove(handle);
                            if(decoded!=null)thumbs.put(handle,decoded);
                            else failed=true;
                            if(isAttachedToWindow())invalidate();
                        });
                    });
                }else if(!failed)postInvalidateDelayed(160);
            }
        };
        view.setContentDescription("Открыть изображение");
        view.setOnClickListener(v->open(handle));
        return view;
    }
    void open(String handle){
        worker.execute(()->{
            byte[] bytes=Native.photoBytes(handle);
            Bitmap b=decode(bytes,1600);
            if(b==null){note("Изображение недоступно");return;}
            boolean png=bytes[0]==(byte)137;
            activity.runOnUiThread(()->{
                if(activity.isDestroyed())return;
                ImageView view=new ImageView(activity);
                view.setImageBitmap(b);view.setAdjustViewBounds(true);
                new AlertDialog.Builder(activity).setView(view).setNegativeButton("Закрыть",null)
                    .setPositiveButton("Сохранить оригинал",(d,i)->{
                        exporting=handle;
                        try{activity.startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                            .addCategory(Intent.CATEGORY_OPENABLE).setType(png?"image/png":"image/jpeg")
                            .putExtra(Intent.EXTRA_TITLE,png?"Zvonilka.png":"Zvonilka.jpg"),EXPORT);}
                        catch(ActivityNotFoundException e){note("Не удалось выбрать папку");}
                    }).show();
            });
        });
    }
}
