package org.roomguard.keypad;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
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
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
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
    private MemoCapture memo;
    private long memoPanel;
    private FrameLayout root, shade;
    private LinearLayout body, drawerRows, header;
    private KeypadSurface keypad;
    private TextView status, footer;
    private Button cover;
    private final Button[] selectors = new Button[3];
    private final String[] models = {"Pc1550", "Pc1832", "Vista20p"};
    private Typeface regular, semibold;
    private TextView pairingNotice;
    private JSONObject display = new JSONObject();
    private String shownModel = "", zoneSignature = "";
    private long audioEvent = -1, remoteAudio, downAt, saveAt;
    private int held = -1;
    private String audioStamp = "";
    private boolean practiceMode, resumed, refreshQueued;
    private boolean coverOpen = true, fullCover;

    private final Runnable clock = new Runnable() {
        @Override public void run() {
            refreshQueued = false;
            paint();
        }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (getResources().getConfiguration().smallestScreenWidthDp < 600)
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        preferences = getSharedPreferences("keypad", MODE_PRIVATE);
        regular = Typeface.createFromAsset(getAssets(), "Inter-Regular.otf");
        semibold = Typeface.createFromAsset(getAssets(), "Inter-SemiBold.otf");
        coverOpen = preferences.getBoolean("coverOpen", true);
        fullCover = preferences.getBoolean("fullCover", false);
        practice = new LocalPanel(preferences);
        lan = new LanClient(preferences, ui, this);
        audio = new PanelAudio();
        remoteAudio = PanelCore.create(2, "", "[]");
        memo = new MemoCapture(ui, (samples, rate) -> finishMemo(samples, rate));
        build();
        immersive();
    }
    @Override public void onStart() {
        super.onStart();
        resumed = true;
        if (!practiceMode) lan.start();
        paint();
    }
    @Override public void onStop() {
        resumed = false;
        ui.removeCallbacks(clock);
        refreshQueued = false;
        lan.stop();
        memo.cancel();
        if (memoPanel != 0) finishMemo(null, 0);
        audio.source(0);
        keypad.cancel();
        practice.resetInput();
        practice.save();
        audioStamp = "";
        audioEvent = -1;
        held = -1;
        super.onStop();
    }
    @Override public void onDestroy() {
        lan.dispose();
        audio.close();
        PanelCore.destroy(remoteAudio);
        practice.close();
        super.onDestroy();
    }
    @Override public void onConfigurationChanged(Configuration config) {
        super.onConfigurationChanged(config);
        keypad.cancel();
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
        header = row();
        header.setBackgroundColor(0xff171a1b);
        header.setPadding(dp(10), dp(3), dp(8), dp(3));
        status = text("RoomGuard", 13, GREEN);
        status.setMaxLines(1);
        status.setEllipsize(android.text.TextUtils.TruncateAt.END);
        header.addView(status, new LinearLayout.LayoutParams(0, -2, 1));
        String[] styles = {"LED", "LCD", "Voice"};
        for (int i = 0; i < styles.length; i++) {
            String selected = models[i];
            selectors[i] = action(styles[i], () -> selectModel(selected));
            selectors[i].setContentDescription(friendly(selected));
            header.addView(selectors[i]);
        }
        cover = action("Cover", () -> {
            coverOpen = !coverOpen;
            preferences.edit().putBoolean("coverOpen", coverOpen).apply();
            paint();
        });
        header.addView(cover);
        header.addView(action("Zones", this::openZones));
        header.addView(action("Settings", this::settings));
        body.addView(header, new LinearLayout.LayoutParams(-1, -2));
        keypad = new KeypadSurface(this, this::key);
        body.addView(keypad, new LinearLayout.LayoutParams(-1, 0, 1));
        footer = text("", 12, 0xffdddcd6);
        footer.setGravity(Gravity.CENTER);
        footer.setMaxLines(1);
        footer.setEllipsize(android.text.TextUtils.TruncateAt.END);
        footer.setPadding(dp(6), dp(3), dp(6), dp(3));
        body.addView(footer, new LinearLayout.LayoutParams(-1, -2));
        root.addView(body, new FrameLayout.LayoutParams(-1, -1));
        setContentView(root);
    }

    private boolean usesHost() { return lan.paired() && !practiceMode; }

    private void selectModel(String model) {
        if (usesHost()) {
            if (shownModel.equals(model)) return;
            new AlertDialog.Builder(this).setTitle(friendly(model))
                .setMessage("Use this model in practice mode. The network keypad uses the model selected on the host.")
                .setNegativeButton("Cancel", null).setPositiveButton("Practice", (dialog, which) -> {
                    if (practice.select(model)) {
                        practiceMode = true;
                        lan.stop();
                        paint();
                    } else {
                        error("Disarm the practice panel before switching models.");
                    }
                }).show();
            return;
        }
        if (memoPanel != 0) {
            memo.cancel();
            finishMemo(null, 0);
        }
        if (!practice.select(model)) {
            error("Disarm before switching keypad models.");
            return;
        }
        paint();
    }

    private void key(int value, boolean pressed, boolean canceled) {
        if (!resumed || lan.pairing()) return;
        if (!usesHost()) {
            if (canceled) practice.resetInput();
            else practice.key(value, pressed);
            if (!pressed) saveAt = SystemClock.elapsedRealtime() + 700;
        } else if (pressed) {
            if (held >= 0) return;
            held = value;
            downAt = SystemClock.elapsedRealtime();
            boolean function = value >= 12 && value <= 14 || value >= 17 && value <= 21;
            if (!function && !lan.key(value)) {
                held = -1;
                Toast.makeText(this, "Waiting for the RoomGuard host", Toast.LENGTH_SHORT).show();
                return;
            }
            PanelCore.audioEvent(remoteAudio, JSONObject.quote("Key"));
            audio.wake();
        } else if (held == value) {
            held = -1;
            if (!canceled && (value >= 12 && value <= 14 || value >= 17 && value <= 21)
                    && SystemClock.elapsedRealtime() - downAt >= (shownModel.equals("Pc1550") ? 1000 : 2000)) {
                if (!lan.key(value)) Toast.makeText(this, "Waiting for the RoomGuard host", Toast.LENGTH_SHORT).show();
            }
        }
        paint();
    }

    private void paint() {
        if (!resumed) return;
        LanClient.State state = lan.state();
        boolean paired = usesHost();
        boolean fresh = paired && state != null && state.fresh();
        boolean local = !paired && !lan.pairing();
        long deadline = -1;
        if (local) {
            display = practice.snapshot();
            handleMemo(display.optString("memo_action", ""));
            deadline = practice.deadline(display);
            set(status, "RoomGuard · Practice");
        } else if (state != null && paired) {
            display = state.panel;
            if (fresh) deadline = state.deadline;
            set(status, fresh ? "RoomGuard · Connected" : "Host offline");
        } else {
            display = new JSONObject();
            set(status, lan.pairing() ? "Pairing…" : "Connecting…");
        }
        shownModel = display.optString("model", practice.model());
        keypad.layoutFor(shownModel, coverOpen, fullCover);
        keypad.panel(display);
        cover.setContentDescription(coverOpen ? "Close cover" : "Open cover");
        for (int i = 0; i < selectors.length; i++) {
            boolean selected = models[i].equals(shownModel);
            if (selectors[i].isSelected() != selected) {
                selectors[i].setSelected(selected);
                selectors[i].setBackground(surface(selected ? 0xff315543 : 0xff292e31,
                    selected ? 0xff294638 : 0xff252a2c, 6, selected ? 0xff497a61 : 0xff333a3d));
            }
        }
        String detail = display.optString("title", lan.message());
        if (deadline >= 0 && (display.optString("status").equals("Entry") || display.optString("status").equals("Exit")))
            detail += " · " + Math.max(0, (deadline - SystemClock.elapsedRealtime() + 999) / 1000) + " s";
        if (paired && !fresh && state != null) detail = "Last known status · " + detail;
        set(footer, detail);
        boolean siren = preferences.getBoolean("siren", false);
        if (fresh) {
            audio.source(remoteAudio);
            String stamp = shownModel + "|" + siren + "|" + display.optInt("buzzer") + "|" + display.opt("sounder")
                + "|" + display.optString("bell") + "|" + display.optString("siren") + "|" + display.optInt("voice_level", 3);
            if (!stamp.equals(audioStamp)) {
                audioStamp = stamp;
                PanelCore.audioRemote(remoteAudio, PanelCore.model(shownModel), display.optInt("buzzer", 12), siren, display.toString());
                audio.wake();
            }
            JSONArray events = display.optJSONArray("audio");
            long previousAudio = audioEvent;
            if (events != null) for (int i = 0; i < events.length(); i++) {
                JSONArray event = events.optJSONArray(i);
                if (event == null) continue;
                long sequence = event.optLong(0);
                Object cue = event.opt(1);
                if (cue != null && previousAudio >= 0 && sequence > previousAudio) {
                    PanelCore.audioEvent(remoteAudio, cue.toString());
                    audio.wake();
                }
                audioEvent = Math.max(audioEvent, sequence);
            }
            if (audioEvent < 0) audioEvent = 0;
        } else if (local) {
            long source = practice.handle();
            audio.source(source);
            PanelCore.siren(source, siren);
            audio.wake();
            if (saveAt != 0 && SystemClock.elapsedRealtime() >= saveAt) {
                saveAt = 0;
                practice.save();
            }
        } else {
            audio.source(0);
            audioStamp = "";
            audioEvent = -1;
        }
        if (pairingNotice != null) set(pairingNotice, lan.message());
        updateZones();
        if (!refreshQueued) {
            refreshQueued = true;
            int delay = local ? (held >= 0 || deadline >= 0 ? 45 : 140) : (deadline >= 0 ? 100 : 300);
            ui.postDelayed(clock, delay);
        }
    }

    private void handleMemo(String command) {
        if (command.equals("record") && memoPanel == 0) {
            memoPanel = practice.handle();
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                memo.start();
            } else {
                requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 1);
            }
        } else if (command.equals("stop") && memoPanel != 0) {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) memo.stop();
            else finishMemo(null, 0);
        } else if (command.equals("cancel")) {
            memo.cancel();
            memoPanel = 0;
        }
    }

    private void finishMemo(short[] samples, int rate) {
        long panel = memoPanel;
        memoPanel = 0;
        if (panel != 0) PanelCore.memoResult(panel, samples, rate);
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request != 1 || memoPanel == 0) return;
        if (resumed && results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) memo.start();
        else finishMemo(null, 0);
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
        title.addView(text(usesHost() ? "Host zones" : "Practice zones", 20, WHITE), new LinearLayout.LayoutParams(0, -2, 1));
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
            if (usesHost()) row.addView(text(state, 14, state.equals("Closed") ? GREEN : AMBER));
            else row.addView(action(state, () -> { practice.toggle(index); paint(); }));
            drawerRows.addView(row, new LinearLayout.LayoutParams(-1, -2));
        }
    }

    private void settings() {
        LinearLayout form = form();
        form.addView(text(usesHost() ? "Sensors and programming are managed on your RoomGuard host." :
            "Practice mode uses simulated zones and the desktop panel engine.", 14, 0xff39444a));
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
        CheckBox instructions = new CheckBox(this);
        instructions.setText("Show the complete open cover on phones");
        instructions.setChecked(fullCover);
        instructions.setOnCheckedChangeListener((box, on) -> {
            fullCover = on;
            preferences.edit().putBoolean("fullCover", on).apply();
            paint();
        });
        form.addView(instructions);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Keypad settings").setView(scroll(form))
            .setPositiveButton("Done", null).create();
        form.addView(action(lan.paired() ? "Pair with another host" : "Join a RoomGuard host", () -> { dialog.dismiss(); join(); }));
        if (practiceMode && lan.paired()) {
            form.addView(action("Return to host keypad", () -> {
                practiceMode = false;
                lan.start();
                dialog.dismiss();
                paint();
            }));
        }
        if (lan.paired()) {
            form.addView(action("Forget host", () -> new AlertDialog.Builder(this).setTitle("Forget this host?")
                .setMessage("You can pair again with a new link code.")
                .setNegativeButton("Cancel", null).setPositiveButton("Forget", (d, w) -> { dialog.dismiss(); lan.forget(); paint(); }).show()));
        }
        if (!usesHost() && !practice.active()) {
            form.addView(action("Configure practice zones and master code", () -> { dialog.dismiss(); configurePractice(); }));
        }
        dialog.show();
    }

    private void join() {
        LinearLayout form = form();
        EditText address = field("Host IPv4 address", "", 15, false);
        EditText name = field("Name for this device", preferences.getString("deviceName", "Android keypad"), 40, false);
        EditText pin = field("Six-digit pairing code", "", 6, false);
        pin.setTextSize(24);
        pin.setTypeface(Typeface.MONOSPACE);
        pin.setInputType(InputType.TYPE_CLASS_NUMBER);
        pin.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_ACTION_DONE);
        address.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        form.addView(text("On the PC, open Settings → Network and generate a pairing code.", 14, 0xff39444a));
        form.addView(action("Find hosts", () -> lan.discover(hosts -> chooseHost(hosts, address))));
        form.addView(address);
        form.addView(pin);
        form.addView(name);
        pairingNotice = text("Searching your network…", 14, 0xff425c51);
        form.addView(pairingNotice);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Join RoomGuard").setView(scroll(form))
            .setNegativeButton("Close", null).setPositiveButton("Request approval", null).create();
        dialog.setOnDismissListener(d -> {
            pairingNotice = null;
            lan.cancelJoin();
        });
        dialog.show();
        lan.discover(hosts -> {
            if (!address.isAttachedToWindow() || pairingNotice == null) return;
            if (address.getText().length() == 0 && hosts.size() == 1) {
                address.setText(hosts.get(0).address);
                pairingNotice.setText("Found " + hosts.get(0).name + ". Enter the six digits from that PC.");
                pin.requestFocus();
            } else if (hosts.isEmpty()) {
                pairingNotice.setText("No host found. Enter the IPv4 address shown on the PC.");
            } else {
                pairingNotice.setText("Select your host, then enter its six-digit code.");
            }
        });
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            if (lan.pairing()) return;
            if (address.getText().length() == 0 || pin.getText().length() != 6) {
                if (pairingNotice != null) pairingNotice.setText("Choose a host and enter its six-digit code.");
                return;
            }
            practiceMode = false;
            preferences.edit().putString("deviceName", name.getText().toString()).apply();
            lan.pair(address.getText().toString(), pin.getText().toString(), name.getText().toString());
            paint();
        });
        pin.setOnEditorActionListener((view, actionId, event) -> {
            if (actionId != EditorInfo.IME_ACTION_DONE) return false;
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            return true;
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
        form.addView(action("Change practice master code", this::changeCode));
        form.addView(text("Configure timers and installer settings with the selected keypad.", 14, 0xff39444a));
        EditText[] zone = new EditText[6];
        for (int i = 0; i < zone.length; i++) {
            zone[i] = field("Zone " + (i+1), practice.label(i), 32, false);
            form.addView(zone[i]);
        }
        new AlertDialog.Builder(this).setTitle("Practice panel").setView(scroll(form)).setNegativeButton("Cancel", null)
            .setPositiveButton("Save", (d, which) -> {
                SharedPreferences.Editor save = preferences.edit();
                for (int i = 0; i < zone.length; i++) {
                    String label = zone[i].getText().toString().trim();
                    if (!label.isEmpty()) save.putString("zone_" + i, label);
                }
                save.apply();
                practice.configure();
                paint();
            }).show();
    }

    private void changeCode() {
        LinearLayout form = form();
        EditText previous = field("Current master code", "", 6, true);
        EditText next = field("New master code", "", 6, true);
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
        text.setTypeface(regular);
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
        button.setTextSize(13);
        button.setTypeface(semibold);
        button.setTextColor(WHITE);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinimumHeight(dp(36));
        button.setMinHeight(dp(36));
        button.setPadding(dp(10), 0, dp(10), 0);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x24ffffff),
            surface(0xff303639, 0xff272c2f, 6, 0xff40474a), null));
        LinearLayout.LayoutParams bounds = new LinearLayout.LayoutParams(-2, -2);
        bounds.setMargins(dp(2), dp(2), dp(2), dp(2));
        button.setLayoutParams(bounds);
        button.setOnClickListener(view -> action.run());
        return button;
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
