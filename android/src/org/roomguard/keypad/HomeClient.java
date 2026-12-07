package org.roomguard.keypad;

import android.content.SharedPreferences;

import org.json.JSONArray;
import org.json.JSONObject;

import java.net.URI;

final class HomeClient {
    private static final String KEY = "roomguard.home.credentials";
    private static final String SAVED = "homeCredential";
    private final SharedPreferences preferences;
    private long handle, revision;
    private JSONObject state = new JSONObject();
    private String message = "Add your Home Assistant server to get started.";
    private String alarmPin = "";

    HomeClient(SharedPreferences preferences) { this.preferences = preferences; }

    boolean configured() { return preferences.contains(SAVED); }
    String address() { return preferences.getString("homeUrl", ""); }
    String entity() { return preferences.getString("homePanelEntity", ""); }
    String sensors() { return preferences.getString("homeSensors", ""); }
    boolean controls() { return preferences.getBoolean("homeControls", false); }
    boolean online() { return state.optBoolean("online"); }
    JSONObject alarm() { return state.optJSONObject("panel"); }

    boolean ready() {
        JSONObject alarm = alarm();
        if (!online() || alarm == null) return false;
        String value = alarm.optString("state", "unknown");
        return !value.equals("unknown") && !value.equals("unavailable");
    }

    boolean canSwitch() {
        JSONObject alarm = alarm();
        if (alarm == null) return true;
        String status = alarm.optString("state");
        return status.isEmpty() || status.equals("unknown") || status.equals("unavailable")
            || status.equals("disarmed") || status.equals("ready") || status.equals("not_ready");
    }

    String message() {
        if (!online()) return message;
        if (entity().isEmpty()) return "Choose an alarm panel under Home Assistant.";
        if (!ready()) return "The selected Home Assistant alarm panel is unavailable.";
        return message;
    }

    void configure(String address, String token, String pin) throws Exception {
        URI uri;
        try {
            uri = new URI(address.trim());
        } catch (Exception error) {
            throw new IllegalArgumentException("Enter the Home Assistant address, including http:// or https://.");
        }
        if (!("https".equals(uri.getScheme()) || "http".equals(uri.getScheme())) || uri.getHost() == null
                || uri.getUserInfo() != null || uri.getQuery() != null || uri.getFragment() != null) {
            throw new IllegalArgumentException("Enter the Home Assistant address, including http:// or https://.");
        }
        String normalized = uri.toString().replaceAll("/+$", "");
        boolean same = normalized.equals(address());
        JSONObject credential = same && configured() && token.trim().isEmpty() ? credential() : new JSONObject();
        if (!token.trim().isEmpty()) credential.put("token", token.trim());
        if (credential.optString("token").isEmpty()) throw new IllegalArgumentException("Enter a Home Assistant long-lived access token.");
        credential.put("pin", pin.trim());
        SharedPreferences.Editor edit = preferences.edit().putString("homeUrl", normalized)
            .putString(SAVED, SecretStore.encrypt(KEY, credential.toString()));
        if (!same) edit.remove("homePanelEntity").remove("homeSensors").remove("homeControls");
        if (!edit.commit()) throw new IllegalStateException("Home Assistant settings could not be saved.");
        start();
    }

    private JSONObject credential() throws Exception {
        return new JSONObject(SecretStore.decrypt(KEY, preferences.getString(SAVED, "")));
    }

    void start() {
        stop();
        if (!configured()) return;
        try {
            JSONObject auth = credential();
            alarmPin = auth.optString("pin");
            handle = PanelCore.startHome(address(), auth.getString("token"));
            message = "Connecting to Home Assistant…";
        } catch (Exception error) {
            message = "The saved Home Assistant credentials could not be opened. Re-enter the access token.";
        }
    }

    void stop() {
        if (handle != 0) PanelCore.stopHome(handle);
        handle = 0;
        revision = 0;
        try { state.put("online", false); } catch (Exception ignored) { }
        alarmPin = "";
    }

    void select(String id) {
        preferences.edit().putString("homePanelEntity", id).apply();
        revision = 0;
    }

    void controls(boolean allow) {
        preferences.edit().putBoolean("homeControls", allow).apply();
    }

    void sensors(String ids) {
        preferences.edit().putString("homeSensors", ids).apply();
        revision = 0;
    }

    void forget() {
        stop();
        state = new JSONObject();
        preferences.edit().remove(SAVED).remove("homeUrl").remove("homePanelEntity")
            .remove("homeSensors").remove("homeControls").apply();
    }

    void refresh() {
        if (handle == 0) return;
        String update = PanelCore.homeSnapshot(handle, revision, entity(), sensors(), false);
        if (update.isEmpty()) return;
        try {
            state = new JSONObject(update);
            revision = state.optLong("revision");
            message = state.optString("message", "Connecting to Home Assistant…");
        } catch (Exception ignored) { }
    }

    JSONArray inventory() {
        if (handle == 0 || !online()) return new JSONArray();
        try {
            JSONObject data = new JSONObject(PanelCore.homeSnapshot(handle, 0, entity(), sensors(), true));
            JSONArray result = data.optJSONArray("entities");
            return result == null ? new JSONArray() : result;
        } catch (Exception error) { return new JSONArray(); }
    }

    JSONArray zones() {
        JSONArray result = new JSONArray();
        JSONArray selected = state.optJSONArray("sensors");
        if (selected == null) return result;
        for (int i = 0; i < selected.length(); i++) {
            JSONObject sensor = selected.optJSONObject(i);
            if (sensor == null) continue;
            String value = sensor.optString("state");
            try {
                result.put(new JSONObject().put("num", i + 1).put("label", sensor.optString("label"))
                    .put("fault", !online() || !(value.equals("on") || value.equals("off")))
                    .put("open", value.equals("on"))
                    .put("sensor", true).put("device_class", sensor.optString("class")));
            } catch (Exception ignored) { }
        }
        return result;
    }

    void apply(long panel) {
        JSONObject alarm = alarm();
        boolean rejected = message.startsWith("Home Assistant declined");
        PanelCore.applyHome(panel, ready(), controls(), rejected, alarm == null ? "{}" : alarm.toString());
    }

    boolean command(JSONObject request) {
        if (handle == 0 || !controls() || !ready()) return false;
        if (request.optBoolean("unsupported")) {
            message = "Home Assistant declined the requested no-entry mode.";
            return false;
        }
        String code = alarmPin.isEmpty() ? (request.isNull("code") ? "" : request.optString("code", "")) : alarmPin;
        return PanelCore.homeCommand(handle, entity(), request.optString("service"), code);
    }
}
