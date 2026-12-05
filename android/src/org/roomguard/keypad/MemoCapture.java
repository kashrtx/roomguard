package org.roomguard.keypad;

import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Handler;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/** The microphone exists only during a requested Vista voice message. */
final class MemoCapture {
    interface Result { void finish(short[] samples, int rate); }
    private final Handler ui;
    private final Result result;
    private Recording active;

    MemoCapture(Handler ui, Result result) { this.ui = ui; this.result = result; }

    void start() {
        if (active != null) return;
        Recording request = new Recording();
        active = request;
        new Thread(() -> capture(request), "roomguard-voice-memo").start();
    }
    void stop() {
        Recording request = active;
        if (request != null) request.stop();
    }
    void cancel() {
        Recording request = active;
        active = null;
        if (request != null) request.stop();
    }
    private static final class Recording {
        volatile boolean stopping;
        AudioRecord microphone;
        synchronized void stop() {
            stopping = true;
            if (microphone != null && microphone.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) {
                try { microphone.stop(); }
                catch (IllegalStateException ignored) { }
            }
        }
    }

    private void capture(Recording request) {
        short[] clip = null;
        int rate = 16000;
        AudioRecord recording = null;
        try {
            int size = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
            if (size <= 0) {
                rate = 44100;
                size = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
            }
            if (size <= 0) throw new IllegalStateException("Microphone unavailable");
            recording = new AudioRecord(MediaRecorder.AudioSource.MIC, rate, AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT, Math.max(size, 4096));
            if (recording.getState() != AudioRecord.STATE_INITIALIZED)
                throw new IllegalStateException("Microphone unavailable");
            synchronized (request) {
                if (request.stopping) throw new IllegalStateException("Recording canceled");
                request.microphone = recording;
                recording.startRecording();
            }
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] block = new byte[4096];
            int limit = rate * 150 * 2;
            while (!request.stopping && bytes.size() < limit) {
                int count = recording.read(block, 0, Math.min(block.length, limit - bytes.size()));
                if (count < 0) break;
                if (count > 0) bytes.write(block, 0, count);
            }
            if (bytes.size() >= rate / 5 * 2) {
                clip = new short[bytes.size() / 2];
                ByteBuffer.wrap(bytes.toByteArray()).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer().get(clip);
            }
        } catch (RuntimeException unavailable) {
            // The panel plays its own recording error tone when no samples are returned.
        } finally {
            synchronized (request) {
                request.stop();
                request.microphone = null;
                if (recording != null) recording.release();
            }
        }
        final short[] captured = clip;
        final int sampleRate = rate;
        ui.post(() -> {
            if (active != request) return;
            active = null;
            result.finish(captured, sampleRate);
        });
    }
}
