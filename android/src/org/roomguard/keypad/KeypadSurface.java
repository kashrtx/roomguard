package org.roomguard.keypad;

import android.content.Context;
import android.content.res.AssetManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RadialGradient;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Shader;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.widget.Button;
import android.app.AlertDialog;
import android.widget.FrameLayout;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;

/** Displays the desktop painter's rasterized surfaces with live LEDs and dot-matrix pixels. */
final class KeypadSurface extends FrameLayout {
    interface DialogPresenter { void show(AlertDialog dialog); }
    interface Input { void key(int key, boolean down, boolean canceled); }
    private static final int WALL = 0xffd2ccc0;
    private static final String[] KEYS = {
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "Star", "Pound",
        "Fire", "Auxiliary", "Panic", "Left", "Right", "Stay", "Away", "Chime", "Reset", "Exit"
    };
    private static final String[] VISTA = {
        "0", "1 Off", "2 Away", "3 Stay", "4 Max", "5 Test", "6 Bypass", "7 Instant", "8 Code", "9 Chime",
        "Star Ready", "Pound", "Fire", "Medical", "Police", "Left", "Right", "Stay", "Away"
    };
    private final Paint bitmapPaint = new Paint(Paint.FILTER_BITMAP_FLAG);
    private final Paint ink = new Paint();
    private final Paint haloPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final AssetManager assets;
    private final Input input;
    private final Runnable reveal;
    private final DialogPresenter showDialog;
    private final byte[] glyphs;
    private final RectF drawBox = new RectF();
    private final RectF source = new RectF();
    private final RectF mapped = new RectF();
    private Bitmap background, active;
    private RectF lcd;
    private Rect[] lights;
    private RectF[] lightDestinations;
    private Halo[] halos;
    private boolean[] lit;
    private float unit;
    private String model = "";
    private boolean open, compact, wall, night, shift;
    private JSONObject state = new JSONObject();
    private int down = -1;
    private long pressId;
    private String lastVisual = "";

    private static final class Halo {
        final float x, y, radius;
        final RadialGradient bloom;

        Halo(JSONArray shape, boolean dark) throws Exception {
            x = (float) shape.getDouble(0);
            y = (float) shape.getDouble(1);
            radius = (float) shape.getDouble(2);
            JSONArray rgb = shape.getJSONArray(3);
            int color = Color.rgb(rgb.getInt(0), rgb.getInt(1), rgb.getInt(2)) & 0x00ffffff;
            bloom = new RadialGradient(x, y, radius, new int[]{
                color | ((dark ? 182 : 150) << 24), color | ((dark ? 100 : 73) << 24),
                color | ((dark ? 33 : 21) << 24), color
            }, new float[]{0f, .26f, .57f, 1f}, Shader.TileMode.CLAMP);
        }
    }

    KeypadSurface(Context context, Input input, Runnable reveal, DialogPresenter showDialog) {
        super(context);
        this.input = input;
        this.reveal = reveal;
        this.showDialog = showDialog;
        assets = context.getAssets();
        glyphs = asset("glyphs.bin");
        setMotionEventSplittingEnabled(true);
        setWillNotDraw(false);
        setBackgroundColor(WALL);
    }

    boolean isHeld() { return down >= 0; }

    void layoutFor(String next, boolean coverOpen, boolean fullCover, boolean onWall, boolean dark, boolean pixelShift) {
        dark &= onWall;
        pixelShift &= onWall;
        Configuration config = getResources().getConfiguration();
        boolean compactFace = !onWall && coverOpen && !fullCover && !next.equals("Pc1550")
            && config.smallestScreenWidthDp < 600 && config.orientation == Configuration.ORIENTATION_LANDSCAPE;
        boolean newArtwork = !next.equals(model) || open != coverOpen || wall != onWall
            || night != dark || compact != compactFace;
        if (!newArtwork && shift == pixelShift) return;
        model = next;
        open = coverOpen;
        compact = compactFace;
        wall = onWall;
        night = dark;
        shift = pixelShift;
        setBackgroundColor(wall ? Color.BLACK : WALL);
        if (!newArtwork) {
            requestLayout();
            invalidate();
            return;
        }
        int previousKey = down;
        down = -1;
        String theme = wall ? (night ? "wall-night." : "wall-day.") : compact ? "compact-day." : "";
        String prefix = theme + model + (open ? ".open" : ".closed");
        background = image(prefix + ".png");
        active = image(prefix + ".lights.png");
        try {
            JSONObject art = new JSONObject(new String(asset(prefix + ".json"), "UTF-8"));
            unit = (float) art.getDouble("scale");
            JSONArray glass = art.optJSONArray("lcd");
            lcd = glass == null ? null : rect(glass);
            JSONArray leds = art.getJSONArray("lights");
            lights = new Rect[leds.length()];
            lightDestinations = new RectF[leds.length()];
            halos = new Halo[leds.length()];
            lit = new boolean[leds.length()];
            JSONArray glow = art.optJSONArray("halos");
            for (int i = 0; i < lights.length; i++) {
                RectF r = rect(leds.getJSONArray(i));
                lights[i] = new Rect((int) r.left, (int) r.top, (int) r.right, (int) r.bottom);
                lightDestinations[i] = r;
                JSONArray shape = glow == null ? null : glow.optJSONArray(i);
                if (shape != null) halos[i] = new Halo(shape, night);
            }
            removeAllViews();
            JSONArray keys = art.getJSONArray("keys");
            for (int i = 0; i < keys.length(); i++) {
                JSONArray item = keys.getJSONArray(i);
                int key = item.getInt(0);
                addView(button(key, rect(item.getJSONArray(1))));
            }
            if (wall) {
                JSONArray controls = art.optJSONArray("controls");
                addView(menuTarget(controls == null ? lcd : rect(controls)));
            }
        } catch (Exception error) {
            throw new IllegalStateException("Invalid desktop keypad artwork", error);
        }
        requestLayout();
        invalidate();
        if (previousKey >= 0) input.key(previousKey, false, true);
    }

    void panel(JSONObject panel) {
        if (panel == state) return;
        state = panel;
        String visual = panel.opt("lcd") + "|" + panel.opt("lcd_cursor") + "|" + panel.opt("leds")
            + "|" + panel.opt("lcd_leds") + "|" + panel.optString("status") + "|" + panel.optDouble("backlight")
            + "|" + panel.optDouble("contrast") + "|" + panel.optBoolean("all_on");
        if (!visual.equals(lastVisual)) {
            lastVisual = visual;
            invalidate();
        }
    }

    void cancel() {
        int previous = down;
        down = -1;
        if (previous >= 0) input.key(previous, false, true);
        invalidate();
    }

    private View menuTarget(RectF hit) {
        View target = new View(getContext());
        target.setTag(hit);
        target.setFocusable(true);
        target.setContentDescription("Wall keypad controls");
        target.setSoundEffectsEnabled(false);
        target.setOnLongClickListener(view -> { reveal.run(); return true; });
        // Provide a direct accessibility action without making a short touch open the controls.
        target.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override public void onInitializeAccessibilityNodeInfo(View view, android.view.accessibility.AccessibilityNodeInfo node) {
                super.onInitializeAccessibilityNodeInfo(view, node);
                node.addAction(new android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction(
                    android.view.accessibility.AccessibilityNodeInfo.ACTION_LONG_CLICK, "Show controls"));
            }
        });
        return target;
    }

    private Button button(int key, RectF hit) {
        Button button = new Button(getContext());
        String[] labels = model.equals("Vista20p") ? VISTA : KEYS;
        button.setContentDescription(labels[Math.min(key, labels.length - 1)]);
        button.setBackgroundColor(Color.TRANSPARENT);
        button.setTag(hit);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinHeight(0);
        button.setMinimumHeight(0);
        button.setPadding(0, 0, 0, 0);
        button.setSoundEffectsEnabled(false);
        button.setOnClickListener(v -> {
            if (key >= 12 && key <= 14) {
                showDialog.show(new AlertDialog.Builder(getContext()).setTitle(labels[key])
                    .setMessage("Activate this emergency key?")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Activate", (d, which) -> accessibleHold(button, key)).create());
            } else if (key == 17 || key == 18 || key == 20 || key == 21 || key == 19) {
                accessibleHold(button, key);
            } else {
                input.key(key, true, false);
                input.key(key, false, false);
            }
        });
        button.setOnTouchListener((view, event) -> {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    // Two thumbs can overlap on adjacent digits. Complete the first
                    // digit immediately, but keep long-press controls exclusive.
                    if (down >= 0) {
                        if (down > 11 || key > 11) return true;
                        int previous = down;
                        down = -1;
                        input.key(previous, false, false);
                        if (!button.isAttachedToWindow()) return true;
                    }
                    ++pressId;
                    down = key;
                    input.key(key, true, false);
                    invalidate();
                    return true;
                case MotionEvent.ACTION_MOVE:
                    float margin = getResources().getDisplayMetrics().density * 6;
                    if (down == key && (event.getX() < -margin || event.getY() < -margin
                            || event.getX() > view.getWidth() + margin || event.getY() > view.getHeight() + margin)) cancel();
                    return true;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    if (down == key) {
                        down = -1;
                        input.key(key, false, event.getActionMasked() == MotionEvent.ACTION_CANCEL);
                        invalidate();
                    }
                    return true;
                default: return true;
            }
        });
        return button;
    }

    private void accessibleHold(Button button, int key) {
        if (down >= 0 || !button.isAttachedToWindow()) return;
        final long press = ++pressId;
        down = key;
        input.key(key, true, false);
        invalidate();
        String selected = model;
        button.postDelayed(() -> {
            if (pressId == press && down == key && model.equals(selected) && button.isAttachedToWindow()) {
                down = -1;
                input.key(key, false, false);
                invalidate();
            }
        }, model.equals("Pc1550") ? 1130 : 2130);
    }

    @Override protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        if (background == null || getWidth() <= 0 || getHeight() <= 0) return;
        source.set(0, 0, background.getWidth(), background.getHeight());
        float inset = shift ? Math.min(getResources().getDisplayMetrics().density * 7,
            Math.min(getWidth(), getHeight()) * 0.1f) : 0;
        float scale = Math.min((getWidth() - 2 * inset) / source.width(), (getHeight() - 2 * inset) / source.height());
        float w = source.width() * scale;
        float h = source.height() * scale;
        drawBox.set((getWidth() - w) / 2, (getHeight() - h) / 2, (getWidth() + w) / 2, (getHeight() + h) / 2);
        for (int i = 0; i < getChildCount(); i++) {
            View key = getChildAt(i);
            RectF hit = (RectF) key.getTag();
            map(hit, mapped);
            int l = Math.round(mapped.left), t = Math.round(mapped.top), r = Math.round(mapped.right), b = Math.round(mapped.bottom);
            key.measure(MeasureSpec.makeMeasureSpec(r - l, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(b - t, MeasureSpec.EXACTLY));
            key.layout(l, t, r, b);
        }
    }

    @Override protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (background == null || drawBox.isEmpty()) return;
        canvas.drawBitmap(background, null, drawBox, bitmapPaint);
        long time = SystemClock.uptimeMillis();
        int checkpoint = canvas.save();
        canvas.translate(drawBox.left, drawBox.top);
        canvas.scale(drawBox.width() / source.width(), drawBox.height() / source.height());
        JSONArray indicators = state.optJSONArray(model.equals("Pc1550") ? "leds" : "lcd_leds");
        boolean allOn = state.optBoolean("all_on");
        long nextChange = state.optJSONArray("lcd_cursor") == null ? Long.MAX_VALUE : 500 - time % 500;
        if (indicators != null) {
            // Draw the optical spill on the case first, then each lit lens or symbol.
            for (int i = 0; i < lights.length; i++) {
                String light = indicators.optString(i);
                if (!allOn && light.equals("Flash")) nextChange = Math.min(nextChange, 500 - time % 500);
                if (!allOn && light.equals("Fast")) nextChange = Math.min(nextChange, 200 - time % 200);
                lit[i] = allOn || light.equals("On") || light.equals("Flash") && time % 1000 < 500
                    || light.equals("Fast") && time % 400 < 200;
                Halo halo = halos[i];
                if (lit[i] && halo != null) {
                    haloPaint.setShader(halo.bloom);
                    canvas.drawCircle(halo.x, halo.y, halo.radius, haloPaint);
                }
            }
            for (int i = 0; i < lights.length; i++) {
                if (lit[i] && !lights[i].isEmpty())
                    canvas.drawBitmap(active, lights[i], lightDestinations[i], bitmapPaint);
            }
        }
        if (lcd != null) drawLcd(canvas, time);
        canvas.restoreToCount(checkpoint);
        if (down >= 0) {
            for (int i = 0; i < getChildCount(); i++) {
                View target = getChildAt(i);
                String[] labels = model.equals("Vista20p") ? VISTA : KEYS;
                if (labels[down].contentEquals(target.getContentDescription())) {
                    map((RectF) target.getTag(), mapped);
                    float radius = model.equals("Vista20p") ? mapped.height() * 0.17f : mapped.height() / 2;
                    ink.setColor(0x34000000);
                    canvas.drawRoundRect(mapped, radius, radius, ink);
                    break;
                }
            }
        }
        if (nextChange != Long.MAX_VALUE) postInvalidateDelayed(nextChange);
    }

    private void drawLcd(Canvas canvas, long time) {
        JSONArray rows = state.optJSONArray("lcd");
        JSONArray cursor = state.optJSONArray("lcd_cursor");
        boolean vista = model.equals("Vista20p");
        double brightness = state.optDouble("backlight", 1);
        if (brightness < 0.98) {
            int shade = (int) (Math.max(0, 1 - brightness) * 126);
            ink.setColor((shade << 24) | 0x26321a);
            canvas.drawRoundRect(lcd, unit * 2.5f, unit * 2.5f, ink);
        }
        if (rows == null || (!vista && brightness < 0.1 && state.optString("status").equals("Ready"))) return;
        float pitch = (lcd.width() - unit * 18) / 95f;
        float cell = (lcd.width() - unit * 16) / 16f;
        float rowSize = (lcd.height() - unit * 14) / 2f;
        float dx = vista ? cell * .82f / 5 : pitch;
        float dy = vista ? rowSize * .80f / 7 : pitch;
        float dotW = vista ? dx - .5f : pitch * .84f;
        float dotH = vista ? dy - .5f : pitch * .84f;
        float shadowX = vista ? .7f : pitch * .34f;
        float shadowY = vista ? .9f : pitch * .38f;
        boolean allOn = state.optBoolean("all_on");
        int shade = (int) (8 + Math.max(0, 1 - state.optDouble("contrast", .8)) * 18);
        int color = Color.rgb(shade, shade + (vista ? 12 : 16), shade / 2);
        for (int row = 0; row < 2; row++) {
            String line = rows.optString(row);
            for (int col = 0; col < 16; col++) {
                char ch = col < line.length() ? line.charAt(col) : ' ';
                int charIndex = (ch >= 32 && ch <= 126 ? ch - 32 : '?' - 32) * 5;
                float x = vista ? lcd.left + unit * 8 + col * cell + (cell - 5 * dx) / 2
                    : lcd.left + unit * 9 + col * 6 * pitch;
                float y = vista ? lcd.top + unit * 7 + row * rowSize + (rowSize - 7 * dy) / 2
                    : lcd.centerY() - 9.25f * pitch + row * 10.5f * pitch;
                boolean mark = cursor != null && cursor.optInt(0) == row && cursor.optInt(1) == col && time % 1000 < 500;
                for (int gx = 0; gx < 5; gx++) for (int gy = 0; gy < (vista ? 7 : 8); gy++) {
                    boolean pixel = ch == '\u2588' ? gy < 7 : ((glyphs[charIndex + gx] >> gy) & 1) != 0;
                    if (!(allOn && gy < 7 || pixel || !vista && mark && gy == 7)) continue;
                    float xx = x + gx * dx, yy = y + gy * dy;
                    ink.setColor(0x30132609);
                    canvas.drawRect(xx + shadowX, yy + shadowY, xx + shadowX + dotW, yy + shadowY + dotH, ink);
                    ink.setColor(color);
                    if (vista) canvas.drawRect(xx, yy, xx + dotW, yy + dotH, ink);
                    else canvas.drawRoundRect(xx, yy, xx + dotW, yy + dotH, dotW * .14f, dotW * .14f, ink);
                }
                if (vista && mark) {
                    ink.setColor(color);
                    canvas.drawRect(x, y + dy * 7.2f, x + 5 * dx - .5f, y + dy * 8f, ink);
                }
            }
        }
    }

    private void map(RectF original, RectF dest) {
        float scale = drawBox.width() / source.width();
        dest.set(drawBox.left + original.left * scale, drawBox.top + original.top * scale,
            drawBox.left + original.right * scale, drawBox.top + original.bottom * scale);
    }
    private static RectF rect(JSONArray value) throws Exception {
        return new RectF((float) value.getDouble(0), (float) value.getDouble(1),
            (float) value.getDouble(2), (float) value.getDouble(3));
    }
    private Bitmap image(String file) {
        try (InputStream input = assets.open(file)) {
            Bitmap bitmap = BitmapFactory.decodeStream(input);
            if (bitmap == null) throw new IllegalStateException("Cannot decode " + file);
            return bitmap;
        } catch (Exception error) { throw new IllegalStateException("Missing desktop artwork " + file, error); }
    }
    private byte[] asset(String file) {
        try (InputStream input = assets.open(file)) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int read;
            while ((read = input.read(buffer)) != -1) bytes.write(buffer, 0, read);
            return bytes.toByteArray();
        } catch (Exception error) { throw new IllegalStateException("Missing desktop artwork " + file, error); }
    }
}
