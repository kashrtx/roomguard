package org.roomguard.keypad;

import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;

/** Streams the shared Rust synthesizer while it has audio to play. */
final class PanelAudio implements AutoCloseable {
    private static final int RATE = 48000;
    private final Object lock = new Object();
    private final Thread worker;
    private boolean running = true;
    private long handle, revision;

    PanelAudio() {
        worker = new Thread(this::play, "roomguard-keypad-audio");
        worker.start();
    }

    void source(long next) {
        synchronized (lock) {
            if (handle == next) return;
            if (handle != 0) PanelCore.audioEvent(handle, "\"Silence\"");
            handle = next;
            revision++;
            lock.notifyAll();
        }
    }

    void wake() {
        synchronized (lock) {
            revision++;
            lock.notifyAll();
        }
    }

    @Override public void close() {
        synchronized (lock) {
            running = false;
            lock.notifyAll();
        }
        // render() runs under lock and no new render can start after running
        // becomes false. Native handles are safe to destroy now, even when the
        // audio driver is still finishing a write on the worker thread.
        worker.interrupt();
    }

    private void play() {
        AudioTrack output = null;
        short[] samples = new short[480];
        try {
            while (true) {
                int count;
                long renderedAt;
                synchronized (lock) {
                    if (!running) return;
                    renderedAt = revision;
                    count = handle == 0 ? 0 : PanelCore.render(handle, samples);
                }
                if (count == 0) {
                    if (output != null) {
                        output.release();
                        output = null;
                    }
                    synchronized (lock) {
                        while (running && revision == renderedAt) lock.wait();
                    }
                    continue;
                }
                try {
                    if (output == null) output = open();
                    int written = 0;
                    while (output != null && written < count) {
                        int n = output.write(samples, written, count - written);
                        if (n <= 0) break;
                        written += n;
                        synchronized (lock) {
                            if (!running) return;
                        }
                    }
                    if (written < count) {
                        if (output != null) output.release();
                        output = null;
                        Thread.sleep(250);
                    }
                } catch (RuntimeException unavailable) {
                    if (output != null) output.release();
                    output = null;
                    Thread.sleep(250);
                }
            }
        } catch (InterruptedException stopped) {
            Thread.currentThread().interrupt();
        } finally {
            if (output != null) output.release();
        }
    }

    private static AudioTrack open() {
        int min = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        if (min < 0) return null;
        AudioTrack track = new AudioTrack.Builder()
            .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
            .setAudioFormat(new AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(RATE).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
            .setBufferSizeInBytes(Math.max(min, 1920)).setTransferMode(AudioTrack.MODE_STREAM).build();
        if (track.getState() != AudioTrack.STATE_INITIALIZED) {
            track.release();
            return null;
        }
        track.play();
        return track;
    }
}
