package org.roomguard.keypad;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputFilter;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.util.List;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONObject;

public final class MainActivity extends Activity implements LanClient.Listener {
    private static final int WHITE = 0xfff4f5f0, BACK = 0xff202526, GREEN = 0xffa8deb5, AMBER = 0xffffc579;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private SharedPreferences preferences;
    private LocalPanel practice;
    private LanClient lan;
    private PanelAudio audio;
    private FrameLayout root, shade;
    private LinearLayout body, keySlot, drawerRows, keypadHousing;
    private TextView status, readout, indicators, footer;
    private TextView pairingNotice;
    private JSONObject display = new JSONObject();
    private String shownModel = "", zoneSignature = "";
    private long seenChime = -1;
    private boolean resumed, refreshQueued;

    private final Runnable clock = new Runnable() {
        @Override public void run() {
            refreshQueued = false;
            paint();
        }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        preferences = getSharedPreferences("keypad", MODE_PRIVATE);
        practice = new LocalPanel(preferences);
        lan = new LanClient(preferences, ui, this);
        audio = new PanelAudio();
        build();
        immersive();
    }
    @Override public void onStart() {
        super.onStart();
        resumed = true;
        lan.start();
        paint();
    }
    @Override public void onStop() {
        resumed = false;
        ui.removeCallbacks(clock);
        refreshQueued = false;
        lan.stop();
        audio.stop();
        practice.resetInput();
        super.onStop();
    }
    @Override public void onDestroy() {
        lan.dispose();
        audio.close();
        super.onDestroy();
    }
    @Override public void onConfigurationChanged(Configuration config) {
        super.onConfigurationChanged(config);
        build();
        immersive();
        paint();
    }
    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) immersive();
    }
    @Override public void onBackPressed() {
        if (shade != null) closeZones();
        else super.onBackPressed();
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        if (preferences.getBoolean("keepScreen", false)) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    private void build() {
        shade = null;
        shownModel = "";
        zoneSignature = "";
        root = new FrameLayout(this);
        root.setBackgroundColor(BACK);
        body = vertical();
        body.setPadding(dp(12), dp(8), dp(12), dp(9));
        LinearLayout header = row();
        status = text("", 14, GREEN);
        status.setMaxLines(2);
        header.addView(status, new LinearLayout.LayoutParams(0, -2, 1));
        header.addView(action("Zones", this::openZones));
        header.addView(action("Settings", this::settings));
        body.addView(header, new LinearLayout.LayoutParams(-1, -2));
        keySlot = vertical();
        keySlot.setGravity(Gravity.CENTER);
        keySlot.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> fitKeypad());
        body.addView(keySlot, new LinearLayout.LayoutParams(-1, 0, 1));
        footer = text("", 13, 0xffc4ccc7);
        footer.setGravity(Gravity.CENTER);
        footer.setMaxLines(2);
        body.addView(footer, new LinearLayout.LayoutParams(-1, -2));
        root.addView(body, new FrameLayout.LayoutParams(-1, -1));
        setContentView(root);
    }

    private void rebuildKeypad(String model) {
        shownModel = model;
        keySlot.removeAllViews();
        LinearLayout housing = vertical();
        keypadHousing = housing;
        housing.setPadding(dp(12), dp(10), dp(12), dp(12));
        housing.setBackground(surface(0xfffaf9f1, 0xffd4d4c7, 18, 0xffeaffff));
        boolean vista = model.equals("Vista20p");
        boolean classic = model.equals("Pc1550");
        indicators = text("", 11, 0xff3b4a45);
        indicators.setTypeface(Typeface.DEFAULT_BOLD);
        housing.addView(indicators, new LinearLayout.LayoutParams(-1, -2));
        readout = text("", 21, classic ? 0xffeadac5 : 0xff203c04);
        readout.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        readout.setGravity(Gravity.CENTER);
        readout.setMaxLines(3);
        readout.setMinHeight(dp(61));
        readout.setPadding(dp(6), dp(5), dp(6), dp(5));
        readout.setBackground(surface(classic ? 0xff362c23 : 0xff99ca48, classic ? 0xff1e1c16 : 0xffc4e46b, 8, 0xff848b6e));
        LinearLayout.LayoutParams lcdParams = new LinearLayout.LayoutParams(-1, -2);
        lcdParams.setMargins(0, dp(6), 0, dp(8));
        housing.addView(readout, lcdParams);
        String[] vistaLabels = {"1  OFF","2  AWAY","3  STAY","4  MAX","5  TEST","6  BYPASS",
            "7  INSTANT","8  CODE","9  CHIME","✱  READY","0","#"};
        int[] keys = {1,2,3,4,5,6,7,8,9,10,0,11};
        for (int y = 0; y < 4; y++) {
            LinearLayout line = row();
            for (int x = 0; x < 3; x++) {
                int item = y*3+x;
                int key = keys[item];
                String label = vista ? vistaLabels[item] : key == 10 ? "✱" : key == 11 ? "#" : Integer.toString(key);
                line.addView(keyButton(label, key, false), keyParams());
            }
            housing.addView(line, new LinearLayout.LayoutParams(-1, 0, 1));
        }
        LinearLayout emergency = row();
        emergency.addView(keyButton("FIRE", 12, true), keyParams());
        emergency.addView(keyButton("AUX", 13, true), keyParams());
        emergency.addView(keyButton("PANIC", 14, true), keyParams());
        housing.addView(emergency, new LinearLayout.LayoutParams(-1, 0, .78f));

        keySlot.addView(housing, new LinearLayout.LayoutParams(-1, -1));
        fitKeypad();
    }

    private void fitKeypad() {
        if (keypadHousing == null || keypadHousing.getParent() != keySlot || keySlot.getWidth() <= 0 || keySlot.getHeight() <= 0) return;
        int width = Math.min(keySlot.getWidth(), dp(630));
        int height = Math.min(keySlot.getHeight(), dp(640));
        LinearLayout.LayoutParams bounds = (LinearLayout.LayoutParams) keypadHousing.getLayoutParams();
        if (bounds.width != width || bounds.height != height) {
            bounds.width = width;
            bounds.height = height;
            keypadHousing.setLayoutParams(bounds);
        }
    }

    private Button keyButton(String label, int id, boolean hold) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setText(label);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinHeight(0);
        button.setMinimumHeight(0);
        button.setTextSize(label.length() > 4 ? 14 : 21);
        button.setTypeface(Typeface.DEFAULT_BOLD);
        button.setTextColor(hold ? 0xff762b27 : 0xff263c34);
        button.setPadding(dp(3), 0, dp(3), 0);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x30212f29),
            surface(hold ? 0xfff2e8e0 : 0xfffafbf2, hold ? 0xffd9c7bd : 0xffc5d3c5, 8, 0xff9aa49a), null));
        button.setOnClickListener(v -> {
            if (!hold) { pressed(id); return; }
            new AlertDialog.Builder(this).setTitle(label + " key")
                .setMessage(lan.paired() ? "Activate this emergency at the host?" : "Activate this practice emergency?")
                .setNegativeButton("Cancel", null).setPositiveButton("Activate", (dialog, which) -> pressed(id)).show();
        });
        if (hold) {
            button.setContentDescription(label + ", hold and release");
            button.setOnTouchListener((view, event) -> {
                if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                    view.setPressed(false);
                    long threshold = shownModel.equals("Pc1550") ? 1000 : 2000;
                    if (event.getEventTime() - event.getDownTime() >= threshold
                            && event.getX() >= 0 && event.getX() <= view.getWidth()
                            && event.getY() >= 0 && event.getY() <= view.getHeight()) {
                        pressed(id);
                    } else {
                        Toast.makeText(this, "Hold " + label + " and release", Toast.LENGTH_SHORT).show();
                    }
                    return true;
                }
                return false;
            });
        }
        return button;
    }

    private void pressed(int key) {
        if (lan.pairing()) return;
        if (lan.paired()) {
            if (!lan.key(key)) {
                Toast.makeText(this, "The host is offline", Toast.LENGTH_SHORT).show();
                return;
            }
        } else {
            practice.key(key);
        }
        audio.key(shownModel);
        paint();
    }

    private void paint() {
        if (!resumed) return;
        LanClient.State state = lan.state();
        boolean paired = lan.paired(), fresh = paired && state != null && state.fresh();
        boolean practiceMode = !paired && !lan.pairing();
        long deadline = -1;
        if (practiceMode) {
            display = practice.snapshot();
            deadline = practice.deadline();
            set(status, "Standalone keypad · practice");
            set(footer, display.optString("detail").isEmpty()
                ? "Simulated zones and local keypad sounds" : display.optString("detail"));
        } else if (state != null && paired) {
            display = state.panel;
            if (fresh) deadline = state.deadline;
            set(status, fresh ? "Connected to RoomGuard" : "Host disconnected");
            set(footer, fresh ? display.optString("detail") : "Last known state · keypad input unavailable");
        } else {
            display = new JSONObject();
            set(status, lan.pairing() ? "Waiting for host approval" : "Connecting to RoomGuard");
            set(footer, lan.message());
        }
        String model = display.optString("model", practice.model());
        if (!model.equals(shownModel)) rebuildKeypad(model);
        String alarm = display.optString("status", "");
        indicators.setTextColor(alarm.equals("Alarm") ? 0xffa92d2b : 0xff354e43);
        set(indicators, friendly(model) + "     " + (display.optBoolean("armed") ? "ARMED" : alarm.equals("Ready") ? "READY" : ""));
        JSONArray lcd = display.optJSONArray("lcd");
        String first = lcd == null ? "" : lcd.optString(0).trim();
        String second = lcd == null ? "" : lcd.optString(1).trim();
        if (first.isEmpty()) first = display.optString("title", "ROOMGUARD");
        if (deadline >= 0) second = Math.max(0, (deadline - SystemClock.elapsedRealtime() + 999) / 1000) + " s remaining";
        set(readout, second.isEmpty() ? first : first + "\n" + second);
        if (fresh || practiceMode) {
            String bell = preferences.getBoolean("siren", false) ? display.optString("bell", "Off") : "Off";
            Object sounder = model.equals("Pc1832") && display.optInt("buzzer", 12) == 0 ? "Off" : display.opt("sounder");
            audio.update(model, sounder, bell);
            JSONArray cue = display.optJSONArray("cue");
            long sequence = cue == null ? 0 : cue.optLong(0);
            if (seenChime >= 0 && sequence > seenChime) audio.key(model);
            seenChime = sequence;
        } else {
            audio.stop();
            seenChime = -1;
        }
        if (pairingNotice != null) set(pairingNotice, lan.message());
        updateZones();
        if (!refreshQueued) {
            refreshQueued = true;
            ui.postDelayed(clock, deadline >= 0 || paired ? 170 : 500);
        }
    }

    private void openZones() {
        if (shade != null) return;
        shade = new FrameLayout(this);
        shade.setBackgroundColor(0x970b1111);
        shade.setOnClickListener(v -> closeZones());
        LinearLayout drawer = vertical();
        drawer.setBackgroundColor(0xff262f2c);
        drawer.setPadding(dp(18), dp(10), dp(16), dp(12));
        drawer.setClickable(true);
        LinearLayout title = row();
        title.addView(text(lan.paired() ? "Host zones" : "Practice zones", 20, WHITE), new LinearLayout.LayoutParams(0, -2, 1));
        title.addView(action("Close", this::closeZones));
        drawer.addView(title, new LinearLayout.LayoutParams(-1, -2));
        ScrollView scroll = new ScrollView(this);
        drawerRows = vertical();
        scroll.addView(drawerRows);
        drawer.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        int width = Math.min(getResources().getDisplayMetrics().widthPixels - dp(30), dp(360));
        shade.addView(drawer, new FrameLayout.LayoutParams(width, -1, Gravity.RIGHT));
        root.addView(shade, new FrameLayout.LayoutParams(-1, -1));
        body.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        zoneSignature = "";
        updateZones();
    }
    private void closeZones() {
        if (shade != null) root.removeView(shade);
        body.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_AUTO);
        shade = null;
        drawerRows = null;
    }
    private void updateZones() {
        if (drawerRows == null) return;
        JSONArray zones = display.optJSONArray("zones");
        String signature = zones == null ? "[]" : zones.toString();
        if (signature.equals(zoneSignature)) return;
        zoneSignature = signature;
        drawerRows.removeAllViews();
        if (zones == null || zones.length() == 0) {
            drawerRows.addView(text("Waiting for zone status.", 15, AMBER));
            return;
        }
        for (int i = 0; i < zones.length(); i++) {
            JSONObject z = zones.optJSONObject(i);
            if (z == null || "Null".equals(z.optString("kind"))) continue;
            int index = i;
            LinearLayout row = row();
            row.setPadding(0, dp(10), 0, dp(10));
            boolean fault = z.optBoolean("fault") || z.optBoolean("tamper");
            boolean open = z.optBoolean("open");
            String state = z.optBoolean("alarm") ? "Alarm" : fault ? "Trouble" : z.optBoolean("bypassed")
                ? "Bypassed" : open ? "Open" : "Closed";
            String description = String.format(Locale.ROOT, "%02d  %s", z.optInt("num"), z.optString("label"));
            row.addView(text(description, 16, WHITE), new LinearLayout.LayoutParams(0, -2, 1));
            if (lan.paired()) row.addView(text(state, 14, state.equals("Closed") ? GREEN : AMBER));
            else row.addView(action(state, () -> { practice.toggle(index); paint(); }));
            drawerRows.addView(row, new LinearLayout.LayoutParams(-1, -2));
        }
    }

    private void settings() {
        LinearLayout form = form();
        TextView explanation = text(lan.paired() ? "Panel settings and Home Assistant are managed by the host." :
            "Join a host to control a real RoomGuard panel. Standalone mode is for keypad practice.", 15, 0xff39444a);
        form.addView(explanation);
        CheckBox siren = new CheckBox(this);
        siren.setText("Play siren on this device");
        siren.setChecked(preferences.getBoolean("siren", false));
        siren.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("siren", on).apply();
            paint();
        });
        form.addView(siren);
        CheckBox screen = new CheckBox(this);
        screen.setText("Keep the display awake");
        screen.setChecked(preferences.getBoolean("keepScreen", false));
        screen.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("keepScreen", on).apply();
            immersive();
        });
        form.addView(screen);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Keypad settings").setView(scroll(form))
            .setPositiveButton("Done", null).create();
        form.addView(action(lan.paired() ? "Pair with another host" : "Join a RoomGuard host", () -> { dialog.dismiss(); join(); }));
        if (lan.paired()) {
            form.addView(action("Forget host", () -> new AlertDialog.Builder(this).setTitle("Forget this host?")
                .setMessage("You can pair again with a new link code.")
                .setNegativeButton("Cancel", null).setPositiveButton("Forget", (d, w) -> { dialog.dismiss(); lan.forget(); paint(); }).show()));
        } else if (!practice.active()) {
            form.addView(action("Configure standalone keypad", () -> { dialog.dismiss(); configurePractice(); }));
        }
        dialog.show();
    }

    private void join() {
        LinearLayout form = form();
        EditText address = field("Host IPv4 address", "", 15, false);
        EditText name = field("Name for this device", preferences.getString("deviceName", "Android keypad"), 40, false);
        EditText pin = field("RG1 link code", "", 80, true);
        form.addView(action("Discover hosts", () -> lan.discover(hosts -> chooseHost(hosts, address))));
        form.addView(address);
        form.addView(name);
        form.addView(pin);
        pairingNotice = text("Create a link code in the host’s Network settings.", 14, 0xff425c51);
        form.addView(pairingNotice);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Join RoomGuard").setView(scroll(form))
            .setNegativeButton("Close", null).setPositiveButton("Request approval", null).create();
        dialog.setOnDismissListener(d -> {
            pairingNotice = null;
            lan.cancelJoin();
        });
        dialog.show();
        lan.discover(hosts -> {
            if (address.isAttachedToWindow() && address.getText().length() == 0 && hosts.size() == 1) {
                address.setText(hosts.get(0).address);
            }
        });
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            if (lan.pairing()) return;
            preferences.edit().putString("deviceName", name.getText().toString()).apply();
            lan.pair(address.getText().toString(), pin.getText().toString(), name.getText().toString());
            paint();
        });
    }

    private void chooseHost(List<LanClient.Host> hosts, EditText address) {
        if (isFinishing() || !address.isAttachedToWindow()) return;
        if (hosts.isEmpty()) {
            error("No hosts found. Enter the address shown in the host’s Network settings.");
            return;
        }
        String[] choices = new String[hosts.size()];
        for (int i = 0; i < choices.length; i++) choices[i] = hosts.get(i).toString();
        new AlertDialog.Builder(this).setTitle("Hosts on this network").setItems(choices, (d, n) -> address.setText(hosts.get(n).address)).show();
    }

    private void configurePractice() {
        LinearLayout form = form();
        form.addView(action("Panel style: " + friendly(practice.model()), () -> {
            String[] models = {"Pc1550", "Pc1832", "Vista20p"};
            String[] labels = {"Classic LED", "GuardSeries LCD", "Vista voice keypad"};
            new AlertDialog.Builder(this).setTitle("Panel style").setItems(labels, (d, choice) -> {
                preferences.edit().putString("localModel", models[choice]).apply();
                practice.resetInput();
                paint();
            }).show();
        }));
        form.addView(action("Change practice PIN", this::changeCode));
        String[] names = {"Exit seconds", "Entry seconds"};
        EditText[] times = {field(names[0], Integer.toString(preferences.getInt("exitSeconds", 30)), 3, false),
            field(names[1], Integer.toString(preferences.getInt("entrySeconds", 20)), 3, false)};
        for (int i = 0; i < times.length; i++) {
            form.addView(text(names[i], 13, 0xff39444a));
            times[i].setInputType(InputType.TYPE_CLASS_NUMBER);
            form.addView(times[i]);
        }
        EditText[] zone = new EditText[6];
        for (int i = 0; i < zone.length; i++) {
            zone[i] = field("Zone " + (i+1), practice.label(i), 32, false);
            form.addView(zone[i]);
        }
        new AlertDialog.Builder(this).setTitle("Practice panel").setView(scroll(form)).setNegativeButton("Cancel", null)
            .setPositiveButton("Save", (d, which) -> {
                SharedPreferences.Editor save = preferences.edit()
                    .putInt("exitSeconds", seconds(times[0], 30)).putInt("entrySeconds", seconds(times[1], 20));
                for (int i = 0; i < zone.length; i++) {
                    String label = zone[i].getText().toString().trim();
                    if (!label.isEmpty()) save.putString("zone_" + i, label);
                }
                save.apply();
                paint();
            }).show();
    }

    private void changeCode() {
        LinearLayout form = form();
        EditText previous = field("Current PIN", "", 4, true);
        EditText next = field("New PIN", "", 4, true);
        form.addView(previous);
        form.addView(next);
        new AlertDialog.Builder(this).setTitle("Change practice PIN").setView(form).setNegativeButton("Cancel", null)
            .setPositiveButton("Save", (d, w) -> {
                try {
                    practice.changeCode(previous.getText().toString(), next.getText().toString());
                } catch (Exception error) {
                    error(error.getMessage());
                }
            }).show();
    }

    @Override public void changed() { paint(); }
    @Override public void error(String message) {
        if (!isFinishing() && resumed) new AlertDialog.Builder(this).setMessage(message).setPositiveButton("OK", null).show();
    }
    private static int seconds(EditText input, int fallback) {
        try { return Math.max(5, Math.min(120, Integer.parseInt(input.getText().toString()))); }
        catch (NumberFormatException error) { return fallback; }
    }
    private String friendly(String model) {
        if (model.equals("Vista20p")) return "Vista voice keypad";
        return model.equals("Pc1550") ? "Classic LED" : "GuardSeries LCD";
    }
    private LinearLayout vertical() {
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        return layout;
    }
    private LinearLayout row() {
        LinearLayout layout = new LinearLayout(this);
        layout.setGravity(Gravity.CENTER_VERTICAL);
        return layout;
    }
    private LinearLayout form() {
        LinearLayout layout = vertical();
        layout.setPadding(dp(20), dp(5), dp(20), dp(8));
        return layout;
    }
    private ScrollView scroll(View view) {
        ScrollView scroll = new ScrollView(this);
        scroll.addView(view);
        return scroll;
    }
    private EditText field(String hint, String value, int limit, boolean secret) {
        EditText edit = new EditText(this);
        edit.setSingleLine(true);
        edit.setHint(hint);
        edit.setText(value);
        edit.setFilters(new InputFilter[]{new InputFilter.LengthFilter(limit)});
        edit.setInputType(InputType.TYPE_CLASS_TEXT | (secret ? InputType.TYPE_TEXT_VARIATION_PASSWORD
            : InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS));
        return edit;
    }
    private TextView text(String value, int size, int color) {
        TextView text = new TextView(this);
        text.setText(value);
        text.setTextSize(size);
        text.setTextColor(color);
        return text;
    }
    private static void set(TextView text, String value) {
        if (!value.contentEquals(text.getText())) text.setText(value);
    }
    private Button action(String label, Runnable action) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setText(label);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setPadding(dp(8), 0, dp(8), 0);
        button.setOnClickListener(view -> action.run());
        return button;
    }
    private LinearLayout.LayoutParams keyParams() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(0, -1, 1);
        params.setMargins(dp(3), dp(3), dp(3), dp(3));
        return params;
    }
    private GradientDrawable surface(int top, int bottom, int radius, int line) {
        GradientDrawable drawable = new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, new int[]{top, bottom});
        drawable.setCornerRadius(dp(radius));
        drawable.setStroke(dp(1), line);
        return drawable;
    }
    private int dp(float amount) {
        return Math.round(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, amount, getResources().getDisplayMetrics()));
    }
}
