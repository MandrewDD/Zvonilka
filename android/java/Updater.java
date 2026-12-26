package org.zvonilka.app;

import android.app.Activity;
import android.content.*;
import android.content.pm.*;
import android.net.Uri;
import android.provider.Settings;
import java.io.*;
import java.net.*;
import java.security.MessageDigest;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;
import javax.net.ssl.HttpsURLConnection;
import org.json.JSONObject;

final class Updater {
    private static final String BASE="https://github.com/MandrewDD/Zvonilka/releases/";
    private static final AtomicBoolean busy=new AtomicBoolean();
    static final int PERMISSION=706;

    private static void download(String address, OutputStream out,int limit) throws Exception {
        for(int i=0;i<6;i++){
            URL url=new URL(address);
            String host=url.getHost().toLowerCase(Locale.ROOT);
            if(!url.getProtocol().equals("https")||!(host.equals("github.com")||host.endsWith(".githubusercontent.com")))throw new IOException();
            HttpsURLConnection c=(HttpsURLConnection)url.openConnection();
            try {
                c.setInstanceFollowRedirects(false);
                c.setConnectTimeout(10000);c.setReadTimeout(18000);
                c.setUseCaches(false);
                c.setRequestProperty("User-Agent","Zvonilka-Android");
                int code=c.getResponseCode();
                if(code==301||code==302||code==303||code==307||code==308){
                    address=new URL(url,c.getHeaderField("Location")).toString();
                    continue;
                }
                if(code!=200 || c.getContentLengthLong()>limit)throw new IOException();
                byte[] buf=new byte[32768];
                int n;
                try(InputStream in=c.getInputStream()){
                    while((n=in.read(buf))!=-1){
                        if(n>limit)throw new IOException();
                        out.write(buf,0,n);limit-=n;
                    }
                }
                return;
            } finally { c.disconnect(); }
        }
        throw new IOException();
    }

    static void check(MainActivity activity) {
        if(!busy.compareAndSet(false,true))return;
        activity.updateStatus("Проверяем…");
        new Thread(()->{
            File temp=new File(activity.getCacheDir(),"download.part.apk");
            try {
                ByteArrayOutputStream metadata=new ByteArrayOutputStream();
                download(BASE+"latest/download/android.json",metadata,4096);
                JSONObject release=new JSONObject(metadata.toString("UTF-8"));
                int code=release.getInt("code"), size=release.getInt("size");
                String version=release.getString("version");
                if(!version.matches("[0-9]+\\.[0-9]+\\.[0-9]+")||size<1||size>33554432)throw new IOException();
                PackageManager pm=activity.getPackageManager();
                PackageInfo current=pm.getPackageInfo(activity.getPackageName(),PackageManager.GET_SIGNATURES);
                if(code<=current.versionCode){
                    activity.runOnUiThread(()->activity.finishUpdate("Установлена последняя версия",false));
                    return;
                }
                activity.runOnUiThread(()->activity.updateStatus("Загрузка…"));
                MessageDigest sha=MessageDigest.getInstance("SHA-256");
                try(OutputStream out=new java.security.DigestOutputStream(new FileOutputStream(temp),sha)){
                    download(BASE+"download/v"+version+"/Zvonilka.apk",out,size);
                }
                StringBuilder hex=new StringBuilder();
                for(byte b:sha.digest())hex.append(String.format(Locale.ROOT,"%02x",b&255));
                if(temp.length()!=size||!release.getString("sha256").equals(hex.toString()))throw new SecurityException();
                PackageInfo next=pm.getPackageArchiveInfo(temp.getPath(),PackageManager.GET_SIGNATURES);
                if(next==null||!current.packageName.equals(next.packageName)||next.versionCode!=code||
                   !version.equals(next.versionName)||current.signatures==null||current.signatures.length==0||
                   !Arrays.equals(current.signatures,next.signatures))throw new SecurityException();
                if(!temp.renameTo(ApkProvider.file(activity)))throw new IOException();
                activity.runOnUiThread(()->activity.finishUpdate("Готова версия "+version,true));
            } catch(SecurityException e){
                activity.runOnUiThread(()->activity.finishUpdate("Проверка APK не пройдена",false));
            } catch(Exception e){
                activity.runOnUiThread(()->activity.finishUpdate("Не удалось обновиться. Проверьте доступ к GitHub",false));
            } finally {
                temp.delete();
                busy.set(false);
            }
        },"github-update").start();
    }
    static void install(Activity a,boolean request){
        if(!a.getPackageManager().canRequestPackageInstalls()){
            if(request)a.startActivityForResult(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:"+a.getPackageName())),PERMISSION);
            else throw new SecurityException();
            return;
        }
        a.startActivity(new Intent(Intent.ACTION_VIEW).setDataAndType(ApkProvider.URI,ApkProvider.MIME)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION));
    }
}
