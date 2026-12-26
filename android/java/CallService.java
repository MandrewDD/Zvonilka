package org.zvonilka.app;

import android.app.*;
import android.content.*;
import android.media.*;
import android.os.*;
import android.os.Process;
import org.json.JSONObject;

public final class CallService extends Service {
    static volatile CallService active;
    static volatile String link;
    static String name, lastMessage;
    static volatile boolean host;
    volatile boolean muted = true, loud, listening = true, running;
    private final android.net.ConnectivityManager.NetworkCallback networks = new android.net.ConnectivityManager.NetworkCallback(){
        private android.net.Network current;
        public void onAvailable(android.net.Network n){
            if(current!=null && !current.equals(n))Native.networkChanged();
            current=n;
        }
        public void onLost(android.net.Network n){ if(n.equals(current))Native.networkChanged(); }
    };
    volatile String error;
    private AudioManager audio;
    private Thread recorder, player;
    private final Handler main = new Handler(Looper.getMainLooper());

    static boolean start(Context context, String invite, String user, int mode) {
        if(active!=null&&active.running&&link!=null&&invite.startsWith("zvonilka://room/")){
            if(invite.equals(link))return true;
            active.setMuted(true);
            Native.leave();
            link=Native.open(invite,user,mode);
            if(link==null){active.stopSelf();return false;}
            Native.share(context.getSharedPreferences("voice",MODE_PRIVATE).getBoolean("analytics",false));
            host=false;
            return true;
        }
        if (active != null || link != null) return false;
        Native.init(context.getApplicationContext());
        link = Native.open(invite, user, mode);
        if (link == null) return false;
        Native.share(context.getSharedPreferences("voice",MODE_PRIVATE).getBoolean("analytics",false));
        host = invite.isEmpty();
        name = user.isEmpty() ? "Ноу нейм" : user;
        try {
            context.startForegroundService(new Intent(context, CallService.class));
            return true;
        } catch (RuntimeException e) {
            Native.leave();
            link = null;
            return false;
        }
    }

    @Override public IBinder onBind(Intent i) { return null; }

    @Override public int onStartCommand(Intent i, int flags, int id) {
        if (link == null || "leave".equals(i.getAction())) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (running) return START_NOT_STICKY;
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel("voice", "Звонки", NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent end = PendingIntent.getService(this, 1, new Intent(this, CallService.class).setAction("leave"), PendingIntent.FLAG_IMMUTABLE);
        startForeground(1, new Notification.Builder(this, "voice")
            .setContentTitle("Звонилка").setContentText("Открыта голосовая комната")
            .setSmallIcon(R.drawable.voice).setOngoing(true).setContentIntent(open)
            .addAction(new Notification.Action.Builder(null, "Выйти", end).build()).build());
        audio = getSystemService(AudioManager.class);
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        SharedPreferences prefs=getSharedPreferences("voice",MODE_PRIVATE);
        listening=prefs.getBoolean("listen",true);
        if(prefs.getBoolean("loud",false))speaker(true);
        active = this;
        running = true;
        try{getSystemService(android.net.ConnectivityManager.class).registerDefaultNetworkCallback(networks);}catch(RuntimeException ignored){}
        player = new Thread(this::play, "voice-out");
        player.start();
        main.post(this::watch);
        return START_NOT_STICKY;
    }

    private void watch() {
        if (!running) return;
        try {
            JSONObject state = new JSONObject(Native.state());
            if (state.getBoolean("ended")) {
                lastMessage = state.getString("route");
                stopSelf();
                return;
            }
            if (!muted && (state.getString("name").isEmpty() || state.getBoolean("micMuted"))) {
                setMuted(true);
                error="Связь прерывалась. Микрофон выключен";
            }
        } catch (Exception e) {
            lastMessage = "Соединение завершено";
            stopSelf();
            return;
        }
        Social.tick(this,false);
        main.postDelayed(this::watch, 250);
    }

    void speaker(boolean enabled) {
        if (Build.VERSION.SDK_INT >= 31) {
            if (!enabled) audio.clearCommunicationDevice();
            else {
                boolean ok = false;
                for (AudioDeviceInfo d : audio.getAvailableCommunicationDevices()) {
                    if (d.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER) {
                        ok = audio.setCommunicationDevice(d);
                        break;
                    }
                }
                if (!ok) { error = "Динамик недоступен"; return; }
            }
        } else audio.setSpeakerphoneOn(enabled);
        loud = enabled;
    }

    static void applyFilters(SharedPreferences prefs) {
        Native.filters(prefs.getBoolean("noise",true),prefs.getBoolean("gain",true));
    }

    void setMuted(boolean value) {
        if (value == muted) return;
        muted = value;
        if (!value) applyFilters(getSharedPreferences("voice",MODE_PRIVATE));
        Native.mute(value);
        if (!value && (recorder == null || !recorder.isAlive())) {
            recorder = new Thread(this::capture, "voice-in");
            recorder.start();
        }
    }

    private void capture() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO);
        AudioRecord mic = null;
        try {
            int min = AudioRecord.getMinBufferSize(Native.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
            mic = new AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, Native.RATE,
                AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, Math.max(Native.FRAME_BYTES * 4, min));
            mic.startRecording();
            byte[] frame = new byte[Native.FRAME_BYTES];
            int pos = 0;
            while (running && !muted) {
                int n = mic.read(frame, pos, frame.length - pos, AudioRecord.READ_BLOCKING);
                if (n <= 0) throw new IllegalStateException();
                pos += n;
                if (pos == frame.length) {
                    if (running && !muted) Native.capture(frame);
                    pos = 0;
                }
            }
        } catch (RuntimeException e) {
            if (running) { setMuted(true); error = "Микрофон недоступен"; }
        } finally {
            if (mic != null) mic.release();
            Thread ended=Thread.currentThread();
            main.post(() -> {
                if (running && !muted && recorder == ended) {
                    recorder = new Thread(this::capture, "voice-in");
                    recorder.start();
                }
            });
        }
    }

    private void play() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO);
        AudioTrack sink = null;
        try {
            int min = AudioTrack.getMinBufferSize(Native.RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
            sink = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(new AudioFormat.Builder().setSampleRate(Native.RATE).setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
                .setBufferSizeInBytes(Math.max(Native.FRAME_BYTES * 4, min)).build();
            byte[] frame = new byte[Native.FRAME_BYTES];
            sink.play();
            while (running) {
                if (!Native.play(frame)) { SystemClock.sleep(5); continue; }
                if (!listening) continue;
                int pos=0;
                while (running && pos<frame.length) {
                    int n=sink.write(frame,pos,frame.length-pos,AudioTrack.WRITE_BLOCKING);
                    if (n<=0) throw new IllegalStateException();
                    pos+=n;
                }
            }
        } catch (RuntimeException e) {
            if (running) error="Выход звука недоступен";
        } finally {
            if (sink != null) sink.release();
        }
    }

    @Override public void onDestroy() {
        running = false;
        try{getSystemService(android.net.ConnectivityManager.class).unregisterNetworkCallback(networks);}catch(RuntimeException ignored){}
        main.removeCallbacksAndMessages(null);
        Native.mute(true);
        Native.leave();
        if (audio != null) {
            if (loud) speaker(false);
            audio.setMode(AudioManager.MODE_NORMAL);
        }
        active = null;
        link = null;
        Social.visibility(Social.visible);
        Social.tick(this,true);
        super.onDestroy();
    }
}
