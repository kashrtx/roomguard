package org.roomguard.keypad;

import android.content.Context;
import android.content.SharedPreferences;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.SystemClock;

import java.util.Calendar;

/** Local display policy. Network polling and panel audio remain active throughout idle. */
final class WallDisplay implements SensorEventListener {
    private static final long MENU_TIME = 8000;
    private static final long LIGHT_SETTLE = 2500;
    private static final long SHIFT_TIME = 25000;
    private static final int[][] POSITIONS = {{0, 0}, {-1, 0}, {1, 1}, {0, -1}, {-1, 1}, {1, 0}, {-1, -1}, {0, 1}, {1, -1}};

    private final SharedPreferences preferences;
    private final SensorManager sensors;
    private final Sensor light;
    private boolean listening;
    private Boolean darkRoom, lightCandidate;
    private long candidateSince;
    private long lastUse, menuUntil;
    private int position;
    private long nextShift;
    private String previousUrgency = "";

    WallDisplay(Context context, SharedPreferences preferences) {
        this.preferences = preferences;
        sensors = (SensorManager) context.getSystemService(Context.SENSOR_SERVICE);
        light = sensors == null ? null : sensors.getDefaultSensor(Sensor.TYPE_LIGHT);
        interact();
    }

    boolean enabled() { return preferences.getBoolean("wallDisplay", false); }
    String lighting() { return preferences.getString("wallLighting", "auto"); }
    boolean shift() { return preferences.getBoolean("wallShift", true); }
    int blackSeconds() { return preferences.getInt("wallBlackSeconds", 120); }

    void refreshSensor(boolean foreground) {
        boolean wanted = foreground && enabled() && lighting().equals("auto") && light != null;
        if (wanted && !listening) {
            listening = sensors.registerListener(this, light, SensorManager.SENSOR_DELAY_NORMAL);
        } else if (!wanted && listening) {
            sensors.unregisterListener(this);
            listening = false;
            darkRoom = null;
            lightCandidate = null;
        }
    }

    @Override public void onSensorChanged(SensorEvent event) {
        if (!listening || event.values.length == 0) return;
        float lux = event.values[0];
        if (Float.isNaN(lux) || lux < 0) return;
        Boolean candidate = lux <= 15f ? Boolean.TRUE : lux >= 45f ? Boolean.FALSE : darkRoom;
        if (candidate == null ? lightCandidate != null : !candidate.equals(lightCandidate)) {
            lightCandidate = candidate;
            candidateSince = SystemClock.uptimeMillis();
        }
    }
    @Override public void onAccuracyChanged(Sensor sensor, int accuracy) { }

    boolean night(long now) {
        switch (lighting()) {
            case "day": return false;
            case "night": return true;
            default:
                if (lightCandidate != null && now - candidateSince >= LIGHT_SETTLE) darkRoom = lightCandidate;
                if (darkRoom != null) return darkRoom;
                int hour = Calendar.getInstance().get(Calendar.HOUR_OF_DAY);
                return hour < 8 || hour >= 20;
        }
    }

    void interact() {
        lastUse = SystemClock.uptimeMillis();
        if (menuUntil > lastUse) menuUntil = lastUse + MENU_TIME;
    }

    void status(String urgency) {
        if (!urgency.equals(previousUrgency) && (urgency.equals("Entry") || urgency.equals("Alarm"))) {
            interact();
        }
        previousUrgency = urgency;
    }

    void reveal() {
        interact();
        menuUntil = lastUse + MENU_TIME;
    }
    void hideMenu() { menuUntil = 0; }
    boolean menu(long now) { return now < menuUntil; }
    boolean black(long now) { return now - lastUse >= blackSeconds() * 1000L; }
    boolean dim(long now) { return now - lastUse >= Math.min(45000L, blackSeconds() * 500L); }

    int[] offset(long now, boolean held) {
        if (!shift()) return POSITIONS[0];
        if (!held && now - lastUse >= 10000 && now >= nextShift && !menu(now) && !black(now)) {
            position = (position + 1) % POSITIONS.length;
            nextShift = now + SHIFT_TIME;
        }
        return POSITIONS[position];
    }
}
