package org.zvonilka.app;

final class Native {
    static { System.loadLibrary("zvonilka_android"); }
    static final int RATE = 48000, FRAME_BYTES = RATE / 50 * 2;
    static native void filters(boolean noise, boolean gain);
    static native String open(String link, String name, int mode);
    static native String state();
    static native void volume(int id,int percent);
    static native void networkChanged();
    static native void init(android.content.Context application);
    static native void share(boolean enabled);
    static native String journal();
    static native boolean accounts();
    static native int events();
    static native void watch(String token,String key);
    static native String chat(String cache,String command);
    static native void photoDir(String path);
    static native String packPhoto(byte[] bytes);
    static native byte[] photoBytes(String handle);
    static native void forgetPhoto(String handle);
    static native String account(String request);
    static native void mute(boolean muted);
    static native void capture(byte[] pcm);
    static native boolean play(byte[] pcm);
    static native void leave();
}
