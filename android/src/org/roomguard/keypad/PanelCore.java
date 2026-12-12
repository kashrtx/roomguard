package org.roomguard.keypad;

/** JNI entry points shared by standalone practice and the LAN keypad sounder. */
final class PanelCore {
    static { System.loadLibrary("roomguard_android"); }
    private PanelCore() {}
    static int model(String model) {
        return model.equals("Pc1550") ? 0 : model.equals("Pc1832") ? 1 : 2;
    }
    static native long create(int model, String saved, String labels);
    static native void destroy(long panel);
    static native boolean active(long panel);
    static native String snapshot(long panel);
    static native String save(long panel);
    static native void key(long panel, int key, boolean pressed);
    static native void releaseKey(long panel);
    static native void toggleZone(long panel, int zone);
    static native void configure(long panel, String labels);
    static native boolean changeCode(long panel, String oldCode, String newCode);
    static native void audioRemote(long panel, int model, int level, boolean siren, String audio);
    static native void audioEvent(long panel, String event);
    static native boolean siren(long panel, boolean enabled);
    static native void memoResult(long panel, short[] samples, int rate);
    static native int render(long panel, short[] buffer);
    static native long startHome(String url, String token);
    static native void stopHome(long connection);
    static native String homeSnapshot(long connection, long revision, String panel, String sensors, boolean inventory);
    static native boolean homeCommand(long connection, String entity, String service, String code);
    static native void applyHome(long panel, boolean online, boolean controls, boolean declined, String update);
}
