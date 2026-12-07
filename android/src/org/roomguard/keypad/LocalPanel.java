package org.roomguard.keypad;

import android.content.SharedPreferences;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** A simulated installation backed by the desktop panel engine. */
final class LocalPanel {
    private final SharedPreferences preferences;
    private final long[] handles = new long[3];
    private static final String[] MODEL = {"Pc1550", "Pc1832", "Vista20p"};
    private String model;

    LocalPanel(SharedPreferences preferences) {
        this.preferences = preferences;
        model = preferences.getString("localModel", "Vista20p");
    }
    String model() { return model; }
    boolean active() { return snapshot().optBoolean("protection_active"); }
    long handle() {
        int index = PanelCore.model(model);
        if (handles[index] == 0)
            handles[index] = PanelCore.create(index, preferences.getString("panel." + model, ""), labels());
        return handles[index];
    }
    String label(int zone) {
        String[] labels = {"Room Door", "Room Motion", "Window", "Front Door", "Hall Motion", "Smoke Detector", "Garage Door", "Basement"};
        return preferences.getString("zone_" + zone, zone < labels.length ? labels[zone] : "Zone " + (zone + 1));
    }
    private String labels() {
        JSONArray result = new JSONArray();
        int count = model.equals("Pc1550") ? 6 : model.equals("Pc1832") ? 32 : 48;
        for (int index = 0; index < count; index++) result.put(label(index));
        return result.toString();
    }
    boolean select(String next) {
        if (model.equals(next)) return true;
        if (active()) return false;
        save();
        resetInput();
        model = next;
        preferences.edit().putString("localModel", next).apply();
        return true;
    }
    void changeCode(String oldCode, String next) {
        if (!PanelCore.changeCode(handle(), oldCode, next))
            throw new IllegalArgumentException("Enter the current master code and a valid new code while disarmed.");
        save();
    }
    void resetInput() { PanelCore.releaseKey(handle()); }
    void key(int key, boolean pressed) { PanelCore.key(handle(), key, pressed); }
    void toggle(int index) { PanelCore.toggleZone(handle(), index); }
    void configure() { PanelCore.configure(handle(), labels()); }
    JSONObject snapshot() {
        try { return new JSONObject(PanelCore.snapshot(handle())); }
        catch (JSONException error) { throw new IllegalStateException("Invalid panel state", error); }
    }
    long deadline(JSONObject snapshot) {
        long left = snapshot.optLong("remaining_ms", -1);
        return left < 0 ? -1 : SystemClock.elapsedRealtime() + left;
    }
    void save() { preferences.edit().putString("panel." + model, PanelCore.save(handle())).apply(); }
    void close() {
        for (int i = 0; i < handles.length; i++) {
            if (handles[i] != 0) {
                preferences.edit().putString("panel." + MODEL[i], PanelCore.save(handles[i])).apply();
                PanelCore.destroy(handles[i]);
                handles[i] = 0;
            }
        }
    }
}
