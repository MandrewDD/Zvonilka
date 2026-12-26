package org.zvonilka.app;

final class Native {
    static { System.loadLibrary("zvonilka_android"); }
    static native String open(String link, String name, int mode);
    static native String state();
    static native void mute(boolean muted);
    static native void capture(byte[] pcm);
    static native boolean play(byte[] pcm);
    static native void leave();
}
