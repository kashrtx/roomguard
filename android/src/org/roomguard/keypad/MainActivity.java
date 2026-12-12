package org.roomguard.keypad;

import android.Manifest;
import android.app.Activity;
import android.app.ActivityManager;
import android.app.AlertDialog;
import android.app.admin.DevicePolicyManager;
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
import android.util.Log;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.animation.DecelerateInterpolator;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.PopupMenu;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONObject;

public final class MainActivity extends Activity implements LanClient.Listener {
    private static final int BACK = 0xff171919, SURFACE = 0xff1e2120, CARD = 0xff272b29;
    private static final int LINE = 0xff3b4440, SELECTED = 0xff36493e;
    private static final int WHITE = 0xfff3f0e8, MUTED = 0xffb9c0ba;
    private static final int GREEN = 0xffa6d6b2, AMBER = 0xfff0c176, RED = 0xfff59185;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private SharedPreferences preferences;
    private LocalPanel practice, homePanel;
    private HomeClient home;
    private boolean homeMode;
    private LanClient lan;
    private AppUpdater updater;
    private Button updatesEntry, checkUpdates, installUpdate;
    private TextView updateStatus;
    private PanelAudio audio;
    private MemoCapture memo;
    private long memoPanel;
    private FrameLayout root, shade;
    private LinearLayout body, drawerRows, header;
    private KeypadSurface keypad;
    private WallDisplay wall;
    private View blackout;
    private boolean wallDark, black, consumeWakeGesture, consumeWakeBack;
    private float appliedBrightness = -1f;
    private final ArrayList<AlertDialog> dialogs = new ArrayList<>();
    private TextView status, footer;
    private Button cover, modelPicker;
    private PopupMenu modelMenu;
    private final Button[] selectors = new Button[3];
    private final String[] models = {"Pc1550", "Pc1832", "Vista20p"};
    private final String[] shortModelNames = {"LED", "LCD", "Voice"};
    private Typeface regular, semibold;
    private TextView pairingNotice, homeNotice;
    private Runnable joinScan;
    private String lastPairingMessage;
    private JSONObject display = new JSONObject();
    private String shownModel = "", zoneSignature = "";
    private long audioEvent = -1, remoteAudio, downAt, saveAt;
    private int held = -1;
    private String audioStamp = "";
    private JSONObject lastAudioPanel;
    private boolean lastSiren;
    private boolean practiceMode, resumed, refreshQueued;
    private boolean coverOpen = true, fullCover;
    private boolean exitLocked, startedLockTask;

    private final Runnable clock = new Runnable() {
        @Override public void run() {
            refreshQueued = false;
            paint();
        }
    };
    private final Runnable updateClock = new Runnable() {
        @Override public void run() {
            updater.autoCheck();
            ui.postDelayed(this, AppUpdater.AUTO_CHECK_TICK);
        }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        startedLockTask = state != null && state.getBoolean("startedLockTask");
        if (getResources().getConfiguration().smallestScreenWidthDp < 600)
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        preferences = getSharedPreferences("keypad", MODE_PRIVATE);
        regular = Typeface.createFromAsset(getAssets(), "Inter-Regular.otf");
        semibold = Typeface.createFromAsset(getAssets(), "Inter-SemiBold.otf");
        wall = new WallDisplay(this, preferences);
        coverOpen = preferences.getBoolean("coverOpen", true);
        fullCover = preferences.getBoolean("fullCover", false);
        practice = new LocalPanel(preferences);
        homePanel = new LocalPanel(getSharedPreferences("home-keypad", MODE_PRIVATE));
        home = new HomeClient(preferences);
        homeMode = preferences.getBoolean("homeMode", false) && home.configured();
        lan = new LanClient(preferences, ui, this);
        updater = new AppUpdater(this, preferences, this::refreshUpdates);
        audio = new PanelAudio();
        remoteAudio = PanelCore.create(2, "", "[]");
        memo = new MemoCapture(ui, (samples, rate) -> finishMemo(samples, rate));
        build();
        immersive();
    }
    @Override public void onStart() {
        super.onStart();
        resumed = true;
        wall.interact();
        wall.refreshSensor(true);
        immersive();
        if (homeMode) home.start();
        else if (!practiceMode) lan.start();
        if (joinScan != null) ui.post(joinScan);
        paint();
        ui.post(updateClock);
    }
    @Override public void onResume() {
        super.onResume();
        refreshUpdates();
    }
    @Override public void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putBoolean("startedLockTask", startedLockTask);
    }
    @Override public void onStop() {
        resumed = false;
        wall.refreshSensor(false);
        consumeWakeGesture = false;
        consumeWakeBack = false;
        if (joinScan != null) ui.removeCallbacks(joinScan);
        ui.removeCallbacks(clock);
        ui.removeCallbacks(updateClock);
        refreshQueued = false;
        lan.stop();
        home.stop();
        memo.cancel();
        if (memoPanel != 0) finishMemo(null, 0);
        audio.source(0);
        keypad.cancel();
        practice.resetInput();
        practice.save();
        homePanel.resetInput();
        homePanel.save();
        resetHostAudio();
        held = -1;
        super.onStop();
    }
    @Override public void onDestroy() {
        dismissDialogs();
        updater.close();
        lan.dispose();
        audio.close();
        PanelCore.destroy(remoteAudio);
        practice.close();
        homePanel.close();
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
        if (focused) {
            immersive();
            syncLockTask();
        }
    }
    @Override public void onBackPressed() {
        if (shade != null) closeZones();
        else if (wall.enabled()) {
            if (black) wakeWall();
            else if (wall.menu(SystemClock.uptimeMillis())) {
                wall.hideMenu();
                paint();
            } else revealControls();
        } else if (canChangeKeypad()) super.onBackPressed();
    }

    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (wall != null && wall.enabled() && action == MotionEvent.ACTION_DOWN) {
            consumeWakeGesture = black;
            if (black) wakeWall();
        }
        if (consumeWakeGesture) {
            if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) consumeWakeGesture = false;
            return true;
        }
        return super.dispatchTouchEvent(event);
    }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            if (black && event.getAction() == KeyEvent.ACTION_DOWN) {
                consumeWakeBack = true;
                wakeWall();
            }
            if (consumeWakeBack) {
                if (event.getAction() == KeyEvent.ACTION_UP) consumeWakeBack = false;
                return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    @Override public void onUserInteraction() {
        super.onUserInteraction();
        if (wall != null) wall.interact();
    }

    private void wakeWall() {
        wall.interact();
        wall.hideMenu();
        paint();
    }

    private void revealControls() {
        if (!wall.enabled()) return;
        wall.reveal();
        paint();
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        if (wall.enabled() || preferences.getBoolean("keepScreen", false)) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
    }

    private void build() {
        shade = null;
        drawerRows = null;
        shownModel = "";
        zoneSignature = "";
        root = new FrameLayout(this);
        root.setBackgroundColor(BACK);
        body = vertical();
        Configuration configuration = getResources().getConfiguration();
        boolean stacked = configuration.screenWidthDp < 620 || configuration.fontScale > 1.2f;
        header = vertical();
        header.setBackgroundColor(BACK);
        header.setPadding(dp(12), dp(3), dp(12), dp(3));
        LinearLayout bar = row();
        header.addView(bar, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout state = vertical();
        state.setGravity(Gravity.CENTER_VERTICAL);
        state.setPadding(0, dp(2), dp(10), dp(2));
        status = text("RoomGuard", 12, MUTED);
        status.setMaxLines(1);
        status.setEllipsize(android.text.TextUtils.TruncateAt.END);
        footer = text("", 15, WHITE);
        footer.setTypeface(semibold);
        footer.setMaxLines(2);
        footer.setEllipsize(android.text.TextUtils.TruncateAt.END);
        state.addView(status);
        state.addView(footer);
        if (stacked) header.addView(state, 0, new LinearLayout.LayoutParams(-1, -2));
        else bar.addView(state, new LinearLayout.LayoutParams(0, -2, 1));

        modelPicker = null;
        if (stacked) {
            for (int i = 0; i < selectors.length; i++) selectors[i] = null;
            modelPicker = toolbarAction("Keypad", this::chooseModel);
            bar.addView(modelPicker, new LinearLayout.LayoutParams(0, -2, 1));
        } else {
            LinearLayout choices = row();
            choices.setBackground(surface(SURFACE, 12, LINE));
            choices.setPadding(dp(2), 0, dp(2), 0);
            for (int i = 0; i < shortModelNames.length; i++) {
                String selected = models[i];
                selectors[i] = toolbarAction(shortModelNames[i], () -> selectModel(selected));
                selectors[i].setContentDescription(friendly(selected));
                choices.addView(selectors[i]);
            }
            bar.addView(choices);
        }
        cover = toolbarAction("Cover", () -> {
            wall.hideMenu();
            coverOpen = !coverOpen;
            preferences.edit().putBoolean("coverOpen", coverOpen).apply();
            paint();
        });
        bar.addView(cover);
        bar.addView(toolbarAction("Zones", this::openZones));
        bar.addView(toolbarAction("Settings", this::settings));
        keypad = new KeypadSurface(this, this::key, this::revealControls, this::showDialog);
        body.addView(keypad, new LinearLayout.LayoutParams(-1, 0, 1));
        root.addView(body, new FrameLayout.LayoutParams(-1, -1));
        blackout = new View(this);
        blackout.setBackgroundColor(0xff000000);
        blackout.setContentDescription("Wake keypad");
        blackout.setFocusable(true);
        blackout.setOnClickListener(view -> wakeWall());
        blackout.setVisibility(View.GONE);
        configureWallLayout();
        setContentView(root);
    }

    private void chooseModel() {
        if (!canChangeKeypad()) return;
        PopupMenu menu = new PopupMenu(this, modelPicker);
        modelMenu = menu;
        menu.setOnDismissListener(dismissed -> {
            if (modelMenu == dismissed) modelMenu = null;
        });
        for (int i = 0; i < models.length; i++)
            menu.getMenu().add(0, i, i, friendly(models[i]));
        menu.setOnMenuItemClickListener(item -> {
            selectModel(models[item.getItemId()]);
            return true;
        });
        menu.show();
    }

    private void configureWallLayout() {
        if (header.getParent() != null) ((ViewGroup) header.getParent()).removeView(header);
        root.removeView(blackout);
        header.animate().cancel();
        header.setAlpha(1f);
        body.addView(header, 0, new LinearLayout.LayoutParams(-1, -2));
        if (wall.enabled()) root.addView(blackout, new FrameLayout.LayoutParams(-1, -1));
        header.setVisibility(wall.enabled() ? View.GONE : View.VISIBLE);
        root.setBackgroundColor(wall.enabled() ? 0xff000000 : BACK);
    }

    private void paintWall(boolean hasLivePanel) {
        if (hasLivePanel) wall.status(display.optString("status"));
        long now = SystemClock.uptimeMillis();
        boolean enabled = wall.enabled();
        pruneDialogs();
        boolean keyHeld = keypad.isHeld();
        // Waiting for host approval is part of an active setup session.
        boolean busy = keyHeld || lan.pairing();
        boolean sleep = enabled && wall.black(now) && !busy;
        if (sleep && !black) {
            wall.hideMenu();
            closeZones();
            dismissDialogs();
        }
        black = sleep;
        boolean showMenu = !enabled || (!black && wall.menu(now));
        if (showMenu && header.getVisibility() != View.VISIBLE) {
            header.setAlpha(0f);
            header.setVisibility(View.VISIBLE);
            header.animate().alpha(1f).setDuration(150).start();
        } else if (!showMenu && header.getVisibility() == View.VISIBLE) {
            header.animate().cancel();
            header.setVisibility(View.GONE);
        }
        keypad.setVisibility(black ? View.INVISIBLE : View.VISIBLE);
        blackout.setVisibility(black ? View.VISIBLE : View.GONE);
        if (!keyHeld) wallDark = enabled && wall.night(now);
        float brightness = !enabled ? -1f : black ? .01f : wall.dim(now) && !busy ? .09f : wallDark ? .24f : -1f;
        if (appliedBrightness != brightness) {
            WindowManager.LayoutParams attrs = getWindow().getAttributes();
            attrs.screenBrightness = brightness;
            getWindow().setAttributes(attrs);
            appliedBrightness = brightness;
        }
        int[] offset = wall.offset(now, busy || !enabled || shade != null || !dialogs.isEmpty());
        keypad.setTranslationX(enabled ? offset[0] * dp(5) : 0);
        keypad.setTranslationY(enabled ? offset[1] * dp(5) : 0);
    }

    private void pruneDialogs() {
        for (int i = dialogs.size() - 1; i >= 0; i--) {
            if (!dialogs.get(i).isShowing()) dialogs.remove(i);
        }
    }

    private void dismissDialogs() {
        if (modelMenu != null) modelMenu.dismiss();
        for (AlertDialog dialog : new ArrayList<>(dialogs)) dialog.dismiss();
        dialogs.clear();
    }

    private void showDialog(AlertDialog dialog) {
        wall.interact();
        wall.hideMenu();
        pruneDialogs();
        dialogs.add(dialog);
        if (dialog.getWindow() != null)
            dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN
                | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        dialog.show();
        for (int which : new int[]{AlertDialog.BUTTON_POSITIVE, AlertDialog.BUTTON_NEGATIVE, AlertDialog.BUTTON_NEUTRAL}) {
            Button button = dialog.getButton(which);
            if (button != null) {
                button.setTypeface(semibold);
                button.setAllCaps(false);
                button.setMinHeight(dp(48));
            }
        }
        paint();
    }

    private boolean usesHost() { return !homeMode && lan.paired() && !practiceMode; }
    private LocalPanel localPanel() { return homeMode ? homePanel : practice; }

    private boolean canChangeKeypad() {
        if (!exitLocked) return true;
        Toast.makeText(this, "Disarm or clear the active alarm first.", Toast.LENGTH_SHORT).show();
        return false;
    }

    private void updateExitLock(boolean paired, boolean fresh) {
        String phase = display.optString("status");
        boolean active = display.optBoolean("protection_active") || display.optBoolean("armed")
            || phase.equals("Exit") || phase.equals("Armed") || phase.equals("Entry") || phase.equals("Alarm");
        if (paired || homeMode) {
            String key = paired ? "lastHostProtectionActive" : "lastHomeProtectionActive";
            boolean lastActive = preferences.getBoolean(key, false);
            boolean confirmed = paired ? fresh && display.has("armed") : home.ready() && home.canSwitch();
            // A stale or unavailable panel can't confirm that the alarm was disarmed.
            if (!confirmed) active |= lastActive;
            if (lastActive != active) preferences.edit().putBoolean(key, active).apply();
        }
        if (exitLocked == active) return;
        exitLocked = active;
        if (active) dismissDialogs();
        syncLockTask();
    }

    private void syncLockTask() {
        if (!resumed || !hasWindowFocus() || exitLocked == startedLockTask) return;
        ActivityManager tasks = getSystemService(ActivityManager.class);
        int mode = tasks.getLockTaskModeState();
        try {
            if (exitLocked) {
                DevicePolicyManager policy = getSystemService(DevicePolicyManager.class);
                // Unmanaged devices can use Android's manual app pinning.
                if (mode == ActivityManager.LOCK_TASK_MODE_NONE && policy.isLockTaskPermitted(getPackageName())) {
                    startLockTask();
                    startedLockTask = true;
                }
            } else {
                // Leave system pinning and any administrator-started kiosk alone.
                if (mode != ActivityManager.LOCK_TASK_MODE_PINNED) stopLockTask();
                startedLockTask = false;
            }
        } catch (IllegalStateException | SecurityException failure) {
            Log.w("RoomGuard", "Android could not change keypad lock task mode", failure);
        }
    }

    private void activateHome() {
        lan.stop();
        homeMode = true;
        preferences.edit().putBoolean("homeMode", true).apply();
        paint();
    }

    private void leaveHome() {
        home.stop();
        homeMode = false;
        preferences.edit().putBoolean("homeMode", false).apply();
    }

    private void selectModel(String model) {
        if (!canChangeKeypad()) return;
        wall.hideMenu();
        if (usesHost()) {
            if (shownModel.equals(model)) {
                paint();
                return;
            }
            showDialog(new AlertDialog.Builder(this).setTitle(friendly(model))
                .setMessage("Use this model in practice mode. The network keypad uses the model selected on the host.")
                .setNegativeButton("Cancel", null).setPositiveButton("Practice", (dialog, which) -> {
                    if (practice.select(model)) {
                        practiceMode = true;
                        lan.stop();
                        paint();
                    } else {
                        error("Disarm the practice panel before switching models.");
                    }
                }).create());
            return;
        }
        if (memoPanel != 0) {
            memo.cancel();
            finishMemo(null, 0);
        }
        if (!localPanel().select(model)) {
            error("Disarm before switching keypad models.");
            return;
        }
        paint();
    }

    private void key(int value, boolean pressed, boolean canceled) {
        if (!resumed || lan.pairing()) return;
        wall.interact();
        if (!usesHost()) {
            if (homeMode && (!home.ready() || !home.controls() || value >= 12 && value <= 14)) {
                if (pressed) Toast.makeText(this, home.ready() ? "Use Home Assistant for this action" : home.message(), Toast.LENGTH_SHORT).show();
                return;
            }
            if (canceled) localPanel().resetInput();
            else localPanel().key(value, pressed);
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

    private void resetHostAudio() {
        lastAudioPanel = null;
        audioStamp = "";
        audioEvent = -1;
    }

    private void updateHostAudio(boolean siren) {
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
    }

    private void paint() {
        if (!resumed) return;
        LanClient.State state = lan.state();
        boolean paired = usesHost();
        boolean fresh = paired && state != null && state.fresh();
        boolean local = !paired && !lan.pairing();
        long deadline = -1;
        if (local) {
            if (homeMode) {
                home.refresh();
                home.apply(homePanel.handle());
            }
            display = localPanel().snapshot();
            handleMemo(display.optString("memo_action", ""));
            deadline = localPanel().deadline(display);
            if (homeMode) {
                JSONArray requests = display.optJSONArray("home_commands");
                if (requests != null) for (int i = 0; i < requests.length(); i++) {
                    JSONObject request = requests.optJSONObject(i);
                    if (request != null && !home.command(request)) {
                        Toast.makeText(this, "Home Assistant did not accept the command", Toast.LENGTH_SHORT).show();
                    }
                }
                try { display.put("zones", home.zones()); } catch (Exception ignored) { }
                set(status, home.ready() ? "RoomGuard · Home Assistant" : home.online() ? "Home Assistant · Choose panel" : "Home Assistant · Offline");
                if (homeNotice != null) set(homeNotice, home.message());
            } else {
                set(status, "RoomGuard · Practice");
            }
        } else if (state != null && paired) {
            display = state.panel;
            if (fresh) deadline = state.deadline;
            set(status, fresh ? "RoomGuard · Connected" : "Host offline");
        } else {
            display = new JSONObject();
            set(status, lan.pairing() ? "Pairing…" : "Connecting…");
        }
        updateExitLock(paired, fresh);
        shownModel = display.optString("model", localPanel().model());
        paintWall(local || fresh);
        if (!black) {
            keypad.layoutFor(shownModel, coverOpen, fullCover, wall.enabled(), wallDark, wall.shift());
            keypad.panel(display);
        }
        cover.setContentDescription(coverOpen ? "Close cover" : "Open cover");
        for (int i = 0; i < selectors.length; i++) {
            Button selector = selectors[i];
            boolean selected = models[i].equals(shownModel);
            if (selector != null && selector.isSelected() != selected) {
                selector.setSelected(selected);
                selector.setBackground(buttonBackground(selected ? SELECTED : SURFACE, selected ? LINE : 0));
                selector.setTextColor(selected ? GREEN : MUTED);
            }
            if (selected && modelPicker != null) {
                set(modelPicker, shortModelNames[i] + " keypad");
                modelPicker.setContentDescription("Choose keypad · " + friendly(shownModel));
            }
        }
        String detail = display.optString("title", lan.message());
        if (detail.equals("Disarmed · Alarm memory")) {
            String prompt = display.optString("detail");
            if (!prompt.isEmpty()) detail += " · " + prompt;
        }
        String phase = display.optString("status");
        if (deadline >= 0 && (phase.equals("Entry") || phase.equals("Exit"))) {
            long remaining = deadline - SystemClock.elapsedRealtime();
            if (remaining > 0) {
                detail += " · " + (remaining + 999) / 1000 + " s";
            } else if (phase.equals("Exit")) {
                String hostDetail = display.optString("detail");
                detail = hostDetail.startsWith("Waiting for Home Assistant")
                    ? hostDetail : "Finishing arming…";
            } else if (paired) {
                detail = "Entry delay · Waiting for host…";
            }
        }
        if (paired && !fresh && state != null) detail = "Host offline · Last known status · " + detail;
        if (homeMode && (!home.ready() || !home.message().equals("Home Assistant connected."))) detail = home.message();
        set(footer, detail);
        int statusColor = !local && !fresh || homeMode && !home.ready() ? AMBER : panelColor(display.optString("status"));
        if (footer.getCurrentTextColor() != statusColor) footer.setTextColor(statusColor);
        boolean siren = preferences.getBoolean("siren", false);
        if (fresh) {
            audio.source(remoteAudio);
            // Heartbeats reuse the panel JSON. Only new snapshots carry audio events.
            if (display != lastAudioPanel || siren != lastSiren) {
                lastAudioPanel = display;
                lastSiren = siren;
                updateHostAudio(siren);
            }
        } else if (local) {
            resetHostAudio();
            long source = localPanel().handle();
            audio.source(source);
            if (PanelCore.siren(source, siren)) audio.wake();
            if (saveAt != 0 && SystemClock.elapsedRealtime() >= saveAt) {
                saveAt = 0;
                localPanel().save();
            }
        } else {
            audio.source(0);
            resetHostAudio();
        }
        if (pairingNotice != null && !lan.message().equals(lastPairingMessage)) {
            lastPairingMessage = lan.message();
            set(pairingNotice, lastPairingMessage);
        }
        updateZones();
        if (!refreshQueued) {
            refreshQueued = true;
            int delay = local ? (held >= 0 || deadline >= 0 ? 45 : 140) : (deadline >= 0 ? 100 : 300);
            ui.postDelayed(clock, black && deadline < 0 ? 450 : delay);
        }
    }

    private void handleMemo(String command) {
        if (command.equals("record") && memoPanel == 0) {
            memoPanel = localPanel().handle();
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

    private static int panelColor(String state) {
        switch (state) {
            case "Alarm":
            case "Lockout": return RED;
            case "Entry":
            case "Exit":
            case "NotReady": return AMBER;
            case "Ready": return GREEN;
            default: return WHITE;
        }
    }

    private void openZones() {
        if (shade != null) return;
        shade = new FrameLayout(this);
        shade.setBackgroundColor(0xa8171919);
        shade.setOnClickListener(v -> closeZones());
        LinearLayout drawer = vertical();
        drawer.setBackground(surface(SURFACE, 14, LINE));
        drawer.setPadding(dp(16), dp(10), dp(14), dp(12));
        drawer.setClickable(true);
        LinearLayout title = row();
        TextView heading = text(homeMode ? "Home Assistant sensors" : usesHost() ? "Host zones" : "Practice zones", 19, WHITE);
        heading.setTypeface(semibold);
        title.addView(heading, new LinearLayout.LayoutParams(0, -2, 1));
        title.addView(toolbarAction("Close", this::closeZones));
        drawer.addView(title, new LinearLayout.LayoutParams(-1, -2));
        if (!usesHost() && !homeMode) drawer.addView(hint("Tap a zone’s state to simulate opening or closing it."));
        drawerRows = vertical();
        ScrollView scroll = scroll(drawerRows);
        drawer.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        int width = Math.min(root.getWidth() - dp(26), dp(370));
        FrameLayout.LayoutParams drawerBounds = new FrameLayout.LayoutParams(width, -1, Gravity.END);
        drawerBounds.setMargins(dp(5), dp(6), dp(6), dp(6));
        shade.addView(drawer, drawerBounds);
        root.addView(shade, new FrameLayout.LayoutParams(-1, -1));
        drawer.setTranslationX(dp(24));
        drawer.setAlpha(0f);
        drawer.animate().translationX(0f).alpha(1f).setInterpolator(new DecelerateInterpolator()).setDuration(180).start();
        wall.interact();
        wall.hideMenu();
        paint();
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
        int displayed = 0;
        if (zones != null) for (int i = 0; i < zones.length(); i++) {
            JSONObject z = zones.optJSONObject(i);
            if (z == null || "Null".equals(z.optString("kind"))) continue;
            int index = i;
            if (displayed++ > 0) {
                View separator = new View(this);
                separator.setBackgroundColor(LINE);
                drawerRows.addView(separator, new LinearLayout.LayoutParams(-1, dp(1)));
            }
            LinearLayout row = row();
            row.setPadding(0, dp(5), 0, dp(5));
            row.setMinimumHeight(dp(52));
            boolean alarm = z.optBoolean("alarm");
            boolean fault = z.optBoolean("fault") || z.optBoolean("tamper");
            boolean open = z.optBoolean("open");
            boolean bypassed = z.optBoolean("bypassed");
            String state = alarm ? "Alarm" : fault ? "Trouble" : bypassed ? "Bypassed" : open ? "Open" : "Closed";
            if (z.optBoolean("sensor") && !fault && !alarm && !bypassed) {
                String kind = z.optString("device_class");
                if (!(kind.equals("door") || kind.equals("window") || kind.equals("opening") || kind.equals("garage_door")))
                    state = open ? "Active" : "Clear";
            }
            if (!homeMode) {
                TextView number = text(String.format(Locale.ROOT, "%02d", z.optInt("num")), 12, MUTED);
                number.setPadding(0, 0, dp(12), 0);
                row.addView(number);
            }
            TextView name = text(z.optString("label"), 15, WHITE);
            name.setPadding(0, 0, dp(8), 0);
            row.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
            int color = alarm ? RED : fault || bypassed || open ? AMBER : GREEN;
            if (usesHost() || homeMode) {
                TextView badge = text(state, 13, color);
                badge.setTypeface(semibold);
                badge.setBackground(surface(CARD, 10, LINE));
                badge.setPadding(dp(9), dp(5), dp(9), dp(5));
                row.addView(badge);
            } else {
                Button toggle = toolbarAction(state, () -> { practice.toggle(index); paint(); });
                toggle.setTextColor(color);
                row.addView(toggle);
            }
            drawerRows.addView(row, new LinearLayout.LayoutParams(-1, -2));
        }
        if (displayed == 0) {
            drawerRows.addView(hint(homeMode ? "Select sensors in Home Assistant settings."
                : usesHost() ? "No zones reported by the host yet." : "There are no active practice zones."));
        }
    }

    private void settings() {
        if (!canChangeKeypad()) return;
        LinearLayout form = form();
        form.addView(hint(homeMode ? "Home Assistant supplies the alarm and sensor status." : usesHost()
            ? "Your RoomGuard host manages sensors and panel programming."
            : "Practice mode uses simulated zones."));
        section(form, "Connections");
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Keypad settings").setView(scroll(form))
            .setPositiveButton("Done", null).create();
        form.addView(action("Home Assistant", () -> { dialog.dismiss(); homeSettings(); }));
        form.addView(action(lan.paired() ? "Pair with another host" : "Join a RoomGuard host", () -> { dialog.dismiss(); join(); }));
        if ((practiceMode || homeMode) && lan.paired()) {
            form.addView(action("Return to host keypad", () -> {
                if (!canLeavePractice()) return;
                leaveHome();
                practiceMode = false;
                lan.start();
                dialog.dismiss();
                paint();
            }));
        }
        if (lan.paired()) {
            form.addView(action("Forget host", () -> showDialog(new AlertDialog.Builder(this).setTitle("Forget this host?")
                .setMessage("You can pair again with a new link code.")
                .setNegativeButton("Cancel", null).setPositiveButton("Forget", (d, w) -> { dialog.dismiss(); lan.forget(); paint(); }).create())));
        }
        section(form, "Sound and display");
        CheckBox siren = checkbox();
        siren.setText("Play siren on this device");
        siren.setChecked(preferences.getBoolean("siren", false));
        siren.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("siren", on).apply();
            paint();
        });
        form.addView(siren);
        CheckBox screen = checkbox();
        screen.setText("Keep the display awake");
        screen.setChecked(preferences.getBoolean("keepScreen", false));
        screen.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("keepScreen", on).apply();
            immersive();
        });
        form.addView(screen);
        wallSettings(form);
        CheckBox instructions = checkbox();
        instructions.setText("Show the complete open cover on phones");
        instructions.setChecked(fullCover);
        instructions.setOnCheckedChangeListener((box, on) -> {
            fullCover = on;
            preferences.edit().putBoolean("fullCover", on).apply();
            paint();
        });
        form.addView(instructions);
        if (!homeMode && !usesHost() && !practice.active()) {
            section(form, "Practice");
            form.addView(action("Configure practice zones and master code", () -> { dialog.dismiss(); configurePractice(); }));
        }
        section(form, "App");
        Button entry = action(updater.entryLabel(), () -> { dialog.dismiss(); updates(); });
        updatesEntry = entry;
        form.addView(entry);
        dialog.setOnDismissListener(ignored -> { if (updatesEntry == entry) updatesEntry = null; });
        showDialog(dialog);
    }

    private void updates() {
        LinearLayout form = form();
        form.addView(hint(updater.versionLabel()));
        CheckBox automatic = checkbox();
        automatic.setText("Check for updates automatically");
        automatic.setChecked(updater.automatic());
        automatic.setOnCheckedChangeListener((view, on) -> updater.automatic(on));
        form.addView(automatic);
        TextView notice = hint("");
        form.addView(notice);
        Button check = action("Check now", updater::check);
        form.addView(check);
        Button install = action("Download update", () -> {
            if (!updater.ready()) {
                updater.download();
            } else if (!homeMode && !usesHost() && practice.active()) {
                notice.setText("Disarm or clear the active practice alarm before installing.");
            } else {
                updater.install();
            }
        });
        form.addView(install);
        checkUpdates = check;
        installUpdate = install;
        updateStatus = notice;
        refreshUpdates();
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Updates").setView(scroll(form))
            .setPositiveButton("Done", null).create();
        dialog.setOnDismissListener(ignored -> {
            if (updateStatus != notice) return;
            updateStatus = null;
            checkUpdates = null;
            installUpdate = null;
        });
        showDialog(dialog);
    }

    private void refreshUpdates() {
        if (updatesEntry != null) updatesEntry.setText(updater.entryLabel());
        if (updateStatus == null) return;
        updateStatus.setText(updater.status());
        checkUpdates.setEnabled(!updater.busy());
        installUpdate.setVisibility(updater.available() ? View.VISIBLE : View.GONE);
        installUpdate.setEnabled(!updater.busy());
        installUpdate.setText(!updater.ready() ? "Download update" :
            updater.needsPermission() ? "Allow installs" : "Install update");
    }

    private void homeSettings() {
        home.refresh();
        LinearLayout form = form();
        TextView notice = hint(home.message());
        homeNotice = notice;
        form.addView(notice);
        if (home.configured() && !homeMode) {
            form.addView(action("Use Home Assistant keypad", () -> {
                if (!canLeavePractice()) return;
                dismissTopDialog();
                home.start();
                activateHome();
                homeSettings();
            }));
        }
        form.addView(action(home.configured() ? "Edit server and credentials" : "Connect Home Assistant", () -> {
            if (!canLeavePractice()) return;
            dismissTopDialog();
            homeConnectionForm();
        }));
        if (homeMode) {
            section(form, "Alarm and sensors");
            form.addView(action("Choose alarm panel", () -> pickHomeEntities(true)));
            form.addView(action("Choose sensors to display", () -> pickHomeEntities(false)));
            CheckBox controls = checkbox();
            controls.setText("Allow arm and disarm from this keypad");
            controls.setChecked(home.controls());
            controls.setEnabled(home.ready());
            controls.setOnCheckedChangeListener((view, enabled) -> {
                home.controls(enabled);
                paint();
            });
            form.addView(controls);
            form.addView(action("Change keypad access code", () -> {
                if (homePanel.active()) {
                    error("Disarm the alarm panel before changing its keypad code.");
                    return;
                }
                EditText oldCode = field("Current RoomGuard code", "", 6, true);
                EditText newCode = field("New RoomGuard code", "", 6, true);
                LinearLayout fields = form();
                fields.addView(oldCode);
                fields.addView(newCode);
                showDialog(new AlertDialog.Builder(this).setTitle("Keypad access code").setView(fields)
                    .setNegativeButton("Cancel", null).setPositiveButton("Save", (d, w) -> {
                        try { homePanel.changeCode(oldCode.getText().toString(), newCode.getText().toString()); }
                        catch (Exception failure) { error(failure.getMessage()); }
                    }).create());
            }));
            form.addView(text("RoomGuard checks the keypad code first. Use the alarm PIN field if Home Assistant requires a different code.", 14, MUTED));
            form.addView(action("Use practice keypad", () -> {
                if (!canLeavePractice()) return;
                dismissTopDialog();
                leaveHome();
                practiceMode = true;
                paint();
            }));
        }
        if (home.configured()) form.addView(action("Forget Home Assistant", () -> {
            if (!canLeavePractice()) return;
            showDialog(new AlertDialog.Builder(this).setTitle("Forget Home Assistant?")
                .setNegativeButton("Cancel", null).setPositiveButton("Forget", (d, w) -> {
                    if (!canLeavePractice()) return;
                    dismissTopDialog();
                    leaveHome();
                    home.forget();
                    practiceMode = true;
                    paint();
                }).create());
        }));
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Home Assistant").setView(scroll(form)).setPositiveButton("Done", null).create();
        dialog.setOnDismissListener(v -> { if (homeNotice == notice) homeNotice = null; });
        showDialog(dialog);
    }

    private void dismissTopDialog() {
        pruneDialogs();
        if (!dialogs.isEmpty()) dialogs.get(dialogs.size() - 1).dismiss();
    }

    private void homeConnectionForm() {
        LinearLayout form = form();
        EditText address = field("Home Assistant URL", home.address(), 240, false);
        EditText token = field(home.configured() ? "Access token (blank keeps saved token)" : "Long-lived access token", "", 4096, true);
        EditText pin = field("Home Assistant alarm PIN (optional)", "", 64, true);
        address.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        token.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        token.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        form.addView(hint("Create a long-lived access token in your Home Assistant profile. Use HTTPS when connecting over the internet."));
        section(form, "Server details");
        form.addView(address);
        form.addView(token);
        form.addView(pin);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Connect Home Assistant").setView(scroll(form))
            .setNegativeButton("Cancel", null).setPositiveButton("Connect", null).create();
        showDialog(dialog);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            try {
                home.configure(address.getText().toString(), token.getText().toString(), pin.getText().toString());
            } catch (Exception failure) {
                android.util.Log.w("RoomGuardHome", "Could not save the connection: " + failure.getClass().getName()
                    + (failure.getStackTrace().length == 0 ? "" : " at " + failure.getStackTrace()[0]));
                error(failure instanceof IllegalArgumentException ? failure.getMessage() : "Could not save the Home Assistant connection.");
                return;
            }
            dialog.dismiss();
            activateHome();
            homeSettings();
        });
    }

    private void pickHomeEntities(boolean alarm) {
        home.refresh();
        JSONArray entities = home.inventory();
        List<String> labels = new ArrayList<>();
        List<String> ids = new ArrayList<>();
        String domain = alarm ? "alarm_control_panel." : "binary_sensor.";
        for (int i = 0; i < entities.length(); i++) {
            JSONObject item = entities.optJSONObject(i);
            if (item == null || !item.optString("id").startsWith(domain)) continue;
            ids.add(item.optString("id"));
            labels.add(item.optString("label") + "\n" + item.optString("id"));
        }
        if (ids.isEmpty()) {
            error(home.online() ? (alarm ? "No alarm control panels were found on this server." : "No binary sensors were found on this server.") : home.message());
            return;
        }
        AlertDialog.Builder dialog = new AlertDialog.Builder(this).setTitle(alarm ? "Alarm panel" : "Sensors to display");
        if (alarm) {
            dialog.setSingleChoiceItems(labels.toArray(new String[0]), ids.indexOf(home.entity()), (d, index) -> {
                if (!ids.get(index).equals(home.entity()) && !canLeavePractice()) return;
                home.select(ids.get(index));
                paint();
                d.dismiss();
                dismissTopDialog();
                homeSettings();
            }).setNegativeButton("Cancel", null);
        } else {
            List<String> current = java.util.Arrays.asList(home.sensors().split(","));
            boolean[] selected = new boolean[ids.size()];
            for (int i = 0; i < ids.size(); i++) selected[i] = current.contains(ids.get(i));
            dialog.setMultiChoiceItems(labels.toArray(new String[0]), selected, (d, index, checked) -> selected[index] = checked)
                .setNegativeButton("Cancel", null).setPositiveButton("Save", (d, w) -> {
                    List<String> choices = new ArrayList<>();
                    for (int i = 0; i < ids.size(); i++) if (selected[i]) choices.add(ids.get(i));
                    if (choices.size() > 48) { error("Choose up to 48 sensors."); return; }
                    home.sensors(android.text.TextUtils.join(",", choices));
                    paint();
                });
        }
        showDialog(dialog.create());
    }

    private void wallSettings(LinearLayout form) {
        section(form, "Wall mount");
        CheckBox mode = checkbox();
        mode.setText("Wall Keypad mode");
        mode.setChecked(wall.enabled());
        form.addView(mode);
        LinearLayout options = vertical();
        options.setVisibility(wall.enabled() ? View.VISIBLE : View.GONE);
        form.addView(options);
        mode.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("wallDisplay", on).apply();
            wall.interact();
            wall.hideMenu();
            wall.refreshSensor(resumed);
            options.setVisibility(on ? View.VISIBLE : View.GONE);
            configureWallLayout();
            immersive();
            paint();
            if (on && !preferences.getBoolean("wallHintSeen", false)) {
                preferences.edit().putBoolean("wallHintSeen", true).apply();
                showDialog(new AlertDialog.Builder(this).setTitle("Wall Keypad controls")
                    .setMessage("Press and hold the keypad display or indicator lights, or press Android Back, to show the controls. Tap a black screen once to wake the keypad.")
                    .setPositiveButton("Got it", null).create());
            }
        });
        options.addView(text("Hold the display or indicator lights for controls. A tap wakes the black screen.",
            14, MUTED));
        CheckBox shift = checkbox();
        shift.setText("Shift keypad slightly while idle");
        shift.setChecked(wall.shift());
        shift.setOnCheckedChangeListener((box, on) -> {
            preferences.edit().putBoolean("wallShift", on).apply();
            wall.interact();
            paint();
        });
        options.addView(shift);
        Button lighting = action("Lighting · " + lightingLabel(), () -> {
            String[] values = {"auto", "day", "night"};
            String[] labels = {"Auto", "Day", "Night"};
            int current = java.util.Arrays.asList(values).indexOf(wall.lighting());
            showDialog(new AlertDialog.Builder(this).setTitle("Keypad lighting").setSingleChoiceItems(labels, current, (d, which) -> {
                preferences.edit().putString("wallLighting", values[which]).apply();
                wall.refreshSensor(resumed);
                ((Button) options.findViewWithTag("lighting")).setText("Lighting · " + labels[which]);
                wall.interact();
                d.dismiss();
                paint();
            }).create());
        });
        lighting.setTag("lighting");
        options.addView(lighting);
        options.addView(text("Auto uses room light, with night lighting from 8 PM to 8 AM when light readings are unavailable.",
            13, MUTED));
        Button timeout = action("Black screen · " + timeoutLabel(), () -> {
            int[] values = {15, 120, 300};
            String[] labels = {"15 seconds", "2 minutes", "5 minutes"};
            int current = wall.blackSeconds() == 15 ? 0 : wall.blackSeconds() == 300 ? 2 : 1;
            showDialog(new AlertDialog.Builder(this).setTitle("Black screen after").setSingleChoiceItems(labels, current, (d, which) -> {
                preferences.edit().putInt("wallBlackSeconds", values[which]).apply();
                ((Button) options.findViewWithTag("timeout")).setText("Black screen · " + labels[which]);
                wall.interact();
                d.dismiss();
                paint();
            }).create());
        });
        timeout.setTag("timeout");
        options.addView(timeout);
    }

    private String lightingLabel() {
        return wall.lighting().equals("day") ? "Day" : wall.lighting().equals("night") ? "Night" : "Auto";
    }

    private String timeoutLabel() {
        return wall.blackSeconds() == 15 ? "15 seconds" : wall.blackSeconds() == 300 ? "5 minutes" : "2 minutes";
    }

    private boolean canLeavePractice() {
        if (!canChangeKeypad()) return false;
        if (homeMode && home.canSwitch() && !homePanel.active()) return true;
        if (!homeMode && (usesHost() || !practice.active())) return true;
        error("Disarm or clear the active alarm before switching connections.");
        return false;
    }

    private void join() {
        if (!canLeavePractice()) return;
        LinearLayout form = form();
        EditText address = field("Host IPv4 address", "", 15, false);
        EditText name = field("Name for this device", preferences.getString("deviceName", "Android keypad"), 40, false);
        EditText pin = field("Six-digit pairing code", "", 6, false);
        pin.setTextSize(21);
        pin.setTypeface(Typeface.MONOSPACE);
        pin.setInputType(InputType.TYPE_CLASS_NUMBER);
        pin.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_ACTION_DONE);
        address.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        pairingNotice = hint("Generate a pairing code in Settings → Network on your RoomGuard host.");
        form.addView(pairingNotice);
        form.addView(action("Find hosts", () -> {
            if (!lan.pairing()) lan.discover(name.getText().toString(), hosts -> chooseHost(hosts, address));
        }));
        form.addView(address);
        form.addView(pin);
        form.addView(name);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Join RoomGuard").setView(scroll(form))
            .setNegativeButton("Close", null).setPositiveButton("Request approval", null).create();
        lastPairingMessage = lan.message();
        final boolean[] submitted = {false};
        Runnable scan = new Runnable() {
            @Override public void run() {
                if (!dialog.isShowing() || !resumed) return;
                if (!lan.pairing()) lan.discover(name.getText().toString(), hosts -> {
                    if (!dialog.isShowing() || !resumed || lan.pairing() || pairingNotice == null) return;
                    if (!address.hasFocus() && address.getText().length() == 0 && hosts.size() == 1) {
                        address.setText(hosts.get(0).address);
                        if (!submitted[0]) {
                            set(pairingNotice, "Found " + hosts.get(0).name + ". Enter the six digits from that host.");
                        }
                    } else if (!submitted[0] && address.getText().length() == 0) {
                        set(pairingNotice, hosts.isEmpty() ? "No host found. You can enter the host’s IPv4 address."
                            : "Several hosts found. Tap Find hosts to choose yours.");
                    }
                });
                ui.postDelayed(this, 6000);
            }
        };
        joinScan = scan;
        dialog.setOnDismissListener(d -> {
            ui.removeCallbacks(scan);
            joinScan = null;
            pairingNotice = null;
            lan.cancelJoin();
        });
        showDialog(dialog);
        scan.run();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            if (lan.pairing()) return;
            if (address.getText().length() == 0 || pin.getText().length() != 6) {
                if (pairingNotice != null) pairingNotice.setText("Choose a host and enter its six-digit code.");
                return;
            }
            if (!canLeavePractice()) return;
            leaveHome();
            practiceMode = false;
            submitted[0] = true;
            ((android.view.inputmethod.InputMethodManager) getSystemService(INPUT_METHOD_SERVICE))
                .hideSoftInputFromWindow(pin.getWindowToken(), 0);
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
        showDialog(new AlertDialog.Builder(this).setTitle("Hosts on this network").setItems(choices, (d, n) -> address.setText(hosts.get(n).address)).create());
    }

    private void configurePractice() {
        LinearLayout form = form();
        form.addView(action("Change practice master code", this::changeCode));
        form.addView(text("Configure timers and installer settings with the selected keypad.", 14, MUTED));
        EditText[] zone = new EditText[6];
        for (int i = 0; i < zone.length; i++) {
            zone[i] = field("Zone " + (i+1), practice.label(i), 32, false);
            form.addView(zone[i]);
        }
        showDialog(new AlertDialog.Builder(this).setTitle("Practice panel").setView(scroll(form)).setNegativeButton("Cancel", null)
            .setPositiveButton("Save", (d, which) -> {
                SharedPreferences.Editor save = preferences.edit();
                for (int i = 0; i < zone.length; i++) {
                    String label = zone[i].getText().toString().trim();
                    if (!label.isEmpty()) save.putString("zone_" + i, label);
                }
                save.apply();
                practice.configure();
                paint();
            }).create());
    }

    private void changeCode() {
        LinearLayout form = form();
        EditText previous = field("Current master code", "", 6, true);
        EditText next = field("New master code", "", 6, true);
        form.addView(previous);
        form.addView(next);
        showDialog(new AlertDialog.Builder(this).setTitle("Change practice PIN").setView(form).setNegativeButton("Cancel", null)
            .setPositiveButton("Save", (d, w) -> {
                try {
                    practice.changeCode(previous.getText().toString(), next.getText().toString());
                } catch (Exception error) {
                    error(error.getMessage());
                }
            }).create());
    }

    @Override public void changed() { paint(); }
    @Override public void joined() {
        wall.interact();
        if (pairingNotice != null) dismissDialogs();
        paint();
    }
    @Override public void error(String message) {
        if (pairingNotice != null) {
            wall.interact();
            set(pairingNotice, message);
        } else if (!isFinishing() && resumed) {
            showDialog(new AlertDialog.Builder(this).setMessage(message).setPositiveButton("OK", null).create());
        }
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
        layout.setPadding(dp(20), dp(6), dp(20), dp(10));
        layout.setFocusableInTouchMode(true);
        return layout;
    }

    private void section(LinearLayout layout, String label) {
        TextView heading = text(label, 13, GREEN);
        heading.setTypeface(semibold);
        heading.setPadding(0, dp(16), 0, dp(5));
        if (android.os.Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
        layout.addView(heading, new LinearLayout.LayoutParams(-1, -2));
    }

    private TextView hint(String value) {
        TextView label = text(value, 14, MUTED);
        label.setPadding(0, dp(4), 0, dp(6));
        return label;
    }

    private CheckBox checkbox() {
        CheckBox box = new CheckBox(this);
        box.setTypeface(regular);
        box.setTextSize(14);
        box.setMinHeight(dp(48));
        box.setPadding(dp(3), dp(4), dp(4), dp(4));
        return box;
    }

    private ScrollView scroll(View view) {
        ScrollView scroll = new ScrollView(this) {
            @Override public boolean dispatchTouchEvent(MotionEvent event) {
                wall.interact();
                return super.dispatchTouchEvent(event);
            }
            @Override public boolean dispatchKeyEvent(KeyEvent event) {
                wall.interact();
                return super.dispatchKeyEvent(event);
            }
        };
        scroll.setVerticalScrollBarEnabled(true);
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
        edit.setTextSize(15);
        edit.setTextColor(WHITE);
        edit.setHintTextColor(MUTED);
        edit.setMinHeight(dp(50));
        edit.setPadding(dp(12), dp(7), dp(12), dp(7));
        GradientDrawable background = surface(BACK, 9, LINE);
        GradientDrawable focused = surface(BACK, 9, GREEN);
        android.graphics.drawable.StateListDrawable states = new android.graphics.drawable.StateListDrawable();
        states.addState(new int[]{android.R.attr.state_focused}, focused);
        states.addState(new int[0], background);
        edit.setBackground(states);
        LinearLayout.LayoutParams bounds = new LinearLayout.LayoutParams(-1, -2);
        bounds.setMargins(0, dp(4), 0, dp(4));
        edit.setLayoutParams(bounds);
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

    private Button action(String label, Runnable onClick) {
        Button button = button(label, onClick);
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setPadding(dp(12), dp(5), dp(12), dp(5));
        LinearLayout.LayoutParams bounds = new LinearLayout.LayoutParams(-1, -2);
        bounds.setMargins(0, dp(3), 0, dp(3));
        button.setLayoutParams(bounds);
        return button;
    }

    private Button toolbarAction(String label, Runnable onClick) {
        Button button = button(label, onClick);
        button.setGravity(Gravity.CENTER);
        button.setMaxLines(1);
        button.setEllipsize(android.text.TextUtils.TruncateAt.END);
        button.setBackground(buttonBackground(SURFACE, 0));
        button.setPadding(dp(9), 0, dp(9), 0);
        LinearLayout.LayoutParams bounds = new LinearLayout.LayoutParams(-2, -2);
        bounds.setMargins(dp(2), 0, dp(2), 0);
        button.setLayoutParams(bounds);
        return button;
    }

    private Button button(String label, Runnable onClick) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setText(label);
        button.setTextSize(13);
        button.setTypeface(semibold);
        button.setTextColor(new ColorStateList(new int[][]{
            {-android.R.attr.state_enabled}, new int[0]
        }, new int[]{MUTED, WHITE}));
        button.setMinimumWidth(dp(48));
        button.setMinWidth(dp(48));
        button.setMinimumHeight(dp(48));
        button.setMinHeight(dp(48));
        button.setBackground(buttonBackground(CARD, LINE));
        button.setOnClickListener(view -> onClick.run());
        return button;
    }

    private RippleDrawable buttonBackground(int fill, int border) {
        return new RippleDrawable(ColorStateList.valueOf(0x34a6d6b2), surface(fill, 9, border), null);
    }

    private GradientDrawable surface(int fill, int radius, int line) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setColor(fill);
        drawable.setCornerRadius(dp(radius));
        if (line != 0) drawable.setStroke(dp(1), line);
        return drawable;
    }
    private int dp(float amount) {
        return Math.round(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, amount, getResources().getDisplayMetrics()));
    }
}
