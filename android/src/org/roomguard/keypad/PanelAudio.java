package org.roomguard.keypad;

import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.SystemClock;
import org.json.JSONObject;

/** Small mono synthesizer. It opens an output only while a keypad tone is active. */
final class PanelAudio {
    private static final int RATE = 24000;
    private final Object signal = new Object();
    private volatile boolean running = true;
    private volatile long tapEnd;
    private volatile String model = "Pc1832";
    private volatile Tones tones = new Tones(null, "Off", SystemClock.elapsedRealtime());
    private final Thread worker;

    PanelAudio() {
        worker = new Thread(this::play, "roomguard-keypad-audio");
        worker.start();
    }

    void key(String panel) {
        model = panel;
        tapEnd = SystemClock.elapsedRealtime() + (panel.equals("Vista20p") ? 46 : 67);
        wake();
    }
    void update(String panel, Object pattern, String bell) {
        model = panel;
        Tones current = tones;
        String descriptor = pattern == null ? "Off" : pattern.toString();
        if (!current.descriptor.equals(descriptor) || !current.bell.equals(bell)) {
            tones = new Tones(pattern, bell, SystemClock.elapsedRealtime());
            wake();
        }
    }
    void stop() {
        tapEnd = 0;
        update(model, "Off", "Off");
    }
    void close() {
        running = false;
        wake();
        worker.interrupt();
    }
    private void wake() { synchronized (signal) { signal.notifyAll(); } }

    private void play() {
        AudioTrack output = null;
        short[] samples = new short[240];
        double keypadPhase = 0, bellPhase = 0;
        double keypadLevel = 0, bellLevel = 0;
        try {
            while (running) {
                long now = SystemClock.elapsedRealtime();
                Tones current = tones;
                if (current.descriptor.equals("Off") && current.bell.equals("Off") && tapEnd <= now
                        && keypadLevel < .001 && bellLevel < .001) {
                    if (output != null) {
                        output.release();
                        output = null;
                    }
                    synchronized (signal) {
                        Tones latest = tones;
                        if (running && latest.descriptor.equals("Off") && latest.bell.equals("Off")
                                && tapEnd <= SystemClock.elapsedRealtime()) signal.wait();
                    }
                    continue;
                }
                if (output == null) {
                    int minimum = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
                    if (minimum < 0) { Thread.sleep(350); continue; }
                    output = new AudioTrack.Builder()
                        .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
                        .setAudioFormat(new AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setSampleRate(RATE).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                        .setBufferSizeInBytes(Math.max(minimum, samples.length * 4))
                        .setTransferMode(AudioTrack.MODE_STREAM).build();
                    if (output.getState() != AudioTrack.STATE_INITIALIZED) {
                        output.release(); output = null; Thread.sleep(350); continue;
                    }
                    output.play();
                }
                int base = model.equals("Vista20p") ? 1360 : model.equals("Pc1550") ? 2780 : 2295;
                for (int i = 0; i < samples.length; i++) {
                    long sampleTime = now + i * 1000 / RATE;
                    long elapsed = Math.max(0, sampleTime - current.since);
                    boolean tapped = sampleTime < tapEnd;
                    int hz = tapped ? base : current.frequency(elapsed, base);
                    boolean siren = current.bellOn(elapsed);
                    keypadLevel += ((hz > 0 ? 0.30 : 0.0) - keypadLevel) * .05;
                    bellLevel += ((siren ? (hz > 0 ? 0.22 : 0.43) : 0.0) - bellLevel) * .02;
                    keypadPhase = (keypadPhase + (hz == 0 ? base : hz) / (double) RATE) % 1.0;
                    double t = (elapsed % 120) / 120.0;
                    bellPhase = (bellPhase + (1570.0 + 660.0 * t) / RATE) % 1.0;
                    double dry = keypadLevel * Math.sin(keypadPhase * 2 * Math.PI);
                    double external = bellLevel * (Math.sin(bellPhase * 2 * Math.PI) + .10 * Math.sin(bellPhase * 6 * Math.PI));
                    samples[i] = (short) ((dry + external) * 30000.0);
                }
                if (output.write(samples, 0, samples.length) < 0) {
                    output.release();
                    output = null;
                    Thread.sleep(200);
                }
            }
        } catch (InterruptedException ignored) {
        } catch (RuntimeException ignored) {
            // The keypad remains usable if this device cannot open audio.
        } finally {
            if (output != null) output.release();
        }
    }

    private static final class Tones {
        final String descriptor, bell, kind;
        final long since;
        final int period, on, off, count, shortMs, gapMs, longMs, hi, lo, step;
        Tones(Object pattern, String bell, long since) {
            this.descriptor = pattern == null ? "Off" : pattern.toString();
            this.bell = bell;
            this.since = since;
            JSONObject pair = pattern instanceof JSONObject ? (JSONObject) pattern : new JSONObject();
            java.util.Iterator<String> names = pair.keys();
            this.kind = names.hasNext() ? names.next() : descriptor;
            JSONObject p = pair.optJSONObject(kind);
            if (p == null) p = new JSONObject();
            period = Math.max(1, p.optInt("period_ms", 1000));
            on = p.optInt("on_ms", 100);
            off = p.optInt("off_ms", 0);
            count = p.optInt("count", 1);
            shortMs = p.optInt("short_ms", 94);
            gapMs = p.optInt("gap_ms", 26);
            longMs = p.optInt("long_ms", 731);
            hi = p.optInt("hi_hz", 1360);
            lo = p.optInt("lo_hz", 1019);
            step = Math.max(1, p.optInt("step_ms", 505));
        }
        int frequency(long elapsed, int base) {
            switch (kind) {
                case "Steady": return base;
                case "HiLo": return (elapsed / step) % 2 == 0 ? hi : lo;
                case "Beeps":
                    long p = elapsed % period;
                    int span = Math.max(1, on + off);
                    return p / span < count && p % span < on ? base : 0;
                case "ShortShortLong":
                    long s = elapsed % Math.max(1, 2 * (shortMs + gapMs) + longMs + gapMs);
                    return s < shortMs || (s >= shortMs + gapMs && s < 2 * shortMs + gapMs)
                        || (s >= 2 * (shortMs + gapMs) && s < 2 * (shortMs + gapMs) + longMs) ? base : 0;
                default: return 0;
            }
        }
        boolean bellOn(long elapsed) {
            switch (bell) {
                case "Steady": return true;
                case "Pulsed": return elapsed % 1000 < 500;
                case "Temporal3": return elapsed % 4000 < 3000 && elapsed % 1000 < 500;
                case "Temporal4": return elapsed % 5200 < 1200 && elapsed % 300 < 150;
                default: return false;
            }
        }
    }
}
