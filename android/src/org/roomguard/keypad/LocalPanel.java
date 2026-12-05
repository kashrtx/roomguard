package org.roomguard.keypad;

import android.content.SharedPreferences;
import android.os.SystemClock;
import android.util.Base64;
import java.security.MessageDigest;
import java.security.SecureRandom;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.PBEKeySpec;
import org.json.JSONArray;
import org.json.JSONObject;

/** Local keypad practice and manually simulated zones, with no sensors. */
final class LocalPanel {
    private final SharedPreferences preferences;
    private final StringBuilder digits = new StringBuilder();
    private final boolean[] open = new boolean[6];
    private long typedAt, deadline;
    private String phase = "Ready";
    private String issue = "";
    private boolean stay;
    private int misses;
    private long lockedUntil;

    LocalPanel(SharedPreferences preferences) { this.preferences = preferences; }
    String model() { return preferences.getString("localModel", "Vista20p"); }
    boolean active() { return phase.equals("Armed") || phase.equals("Entry") || phase.equals("Exit") || phase.equals("Alarm"); }
    String label(int zone) {
        String fallback = new String[]{"Front door", "Room motion", "Window", "Rear door", "Hall motion", "Side door"}[zone];
        return preferences.getString("zone_" + zone, fallback);
    }
    void changeCode(String oldCode, String next) throws Exception {
        if (active()) throw new IllegalStateException("Disarm before changing the practice code.");
        if (!next.matches("[0-9]{4}") || !valid(oldCode))
            throw new IllegalArgumentException("Enter the current code and a new four-digit code.");
        byte[] salt = new byte[16];
        new SecureRandom().nextBytes(salt);
        preferences.edit().putString("practiceSalt", Base64.encodeToString(salt, Base64.NO_WRAP))
            .putString("practiceHash", Base64.encodeToString(hash(next, salt), Base64.NO_WRAP)).apply();
    }
    void resetInput() { digits.setLength(0); }
    void key(int key) {
        long now = SystemClock.elapsedRealtime();
        if (key >= 12 && key <= 14) {
            phase = "Alarm";
            issue = key == 12 ? "Fire practice alarm" : key == 13 ? "Medical practice alarm" : "Panic practice alarm";
            deadline = 0;
            return;
        }
        if (now < lockedUntil) return;
        if (now - typedAt > 5000 || key == 10 || key == 11) digits.setLength(0);
        typedAt = now;
        if (key > 9) return;
        digits.append(key);
        boolean vista = model().equals("Vista20p");
        if (digits.length() < (vista ? 5 : 4)) return;
        String pin = digits.substring(0, 4);
        char command = vista ? digits.charAt(4) : (active() ? '1' : '2');
        digits.setLength(0);
        try {
            if (!valid(pin)) {
                issue = "Incorrect practice code";
                if (++misses >= 5) {
                    lockedUntil = now + 30000;
                    misses = 0;
                }
                return;
            }
        } catch (Exception error) {
            issue = "Could not verify the practice code.";
            return;
        }
        misses = 0;
        if (command == '1') { phase = "Ready"; issue = ""; deadline = 0; }
        else if (!active() && (command == '2' || command == '3' || command == '4' || command == '7')) {
            if (anyOpen()) { issue = "Close the practice zones first."; return; }
            stay = command == '3' || command == '7';
            phase = "Exit"; issue = ""; deadline = now + preferences.getInt("exitSeconds", 30) * 1000L;
        }
    }
    void toggle(int index) {
        if (index < 0 || index >= open.length) return;
        open[index] = !open[index];
        if (phase.equals("Armed") && open[index] && !(stay && (index == 1 || index == 4))) {
            phase = index == 0 || index == 3 ? "Entry" : "Alarm";
            deadline = phase.equals("Entry") ? SystemClock.elapsedRealtime() + preferences.getInt("entrySeconds", 20) * 1000L : 0;
            issue = label(index);
        }
    }
    long deadline() { return deadline > 0 ? deadline : -1; }
    JSONObject snapshot() {
        long now = SystemClock.elapsedRealtime();
        if (deadline > 0 && now >= deadline) {
            if (phase.equals("Exit")) { phase = anyOpen() ? "Alarm" : "Armed"; }
            else if (phase.equals("Entry")) { phase = "Alarm"; }
            deadline = 0;
        }
        boolean vista = model().equals("Vista20p");
        String state = !active() && anyOpen() ? "NotReady" : phase;
        String title = now < lockedUntil ? "Practice keypad locked" : state.equals("NotReady") ? "Secure the practice zones" :
            state.equals("Exit") ? "Exit delay" : state.equals("Entry") ? "Entry delay" : state.equals("Alarm") ? "Practice alarm" :
            state.equals("Armed") ? (stay ? "Armed stay" : "Armed away") : "Ready to arm";
        String tone = (phase.equals("Entry") || phase.equals("Exit") && !stay) ? "Steady" : "Off";
        boolean fire = phase.equals("Alarm") && issue.startsWith("Fire");
        try {
            JSONArray zones = new JSONArray();
            for (int i = 0; i < open.length; i++) {
                zones.put(new JSONObject().put("num", i+1).put("label", label(i)).put("open", open[i])
                    .put("bypassed", active() && stay && (i == 1 || i == 4)));
            }
            return new JSONObject().put("model", model()).put("status", state).put("armed", active())
                .put("title", title).put("detail", issue).put("lcd", new JSONArray().put(title).put(issue)).put("zones", zones)
                .put("sounder", fire ? new JSONObject().put("Beeps", new JSONObject().put("on_ms", 500).put("off_ms", 500).put("count", 3).put("period_ms", 4000)) : tone)
                .put("bell", phase.equals("Alarm") ? (fire ? "Temporal3" : "Steady") : "Off");
        } catch (Exception error) { return new JSONObject(); }
    }
    private boolean anyOpen() { for (boolean value : open) if (value) return true; return false; }
    private boolean valid(String code) throws Exception {
        String salt = preferences.getString("practiceSalt", null);
        String saved = preferences.getString("practiceHash", null);
        if (salt == null || saved == null) return code.equals("1234");
        return MessageDigest.isEqual(Base64.decode(saved, Base64.NO_WRAP), hash(code, Base64.decode(salt, Base64.NO_WRAP)));
    }
    private static byte[] hash(String code, byte[] salt) throws Exception {
        PBEKeySpec key = new PBEKeySpec(code.toCharArray(), salt, 90000, 160);
        try { return SecretKeyFactory.getInstance("PBKDF2WithHmacSHA1").generateSecret(key).getEncoded(); }
        finally { key.clearPassword(); }
    }
}
