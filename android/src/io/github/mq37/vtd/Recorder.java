package io.github.mq37.vtd;

import android.annotation.SuppressLint;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.AudioRecordingConfiguration;
import android.media.MediaRecorder;
import android.os.Handler;

import java.io.ByteArrayOutputStream;

/** 16 kHz mono 16-bit capture into memory; the result is a complete WAV. Never touches disk. */
final class Recorder implements Runnable {
    static final int RATE = 16000;
    static final int MAX_SECONDS = 600; // the gateway's limit
    private static final int MAX_BYTES = MAX_SECONDS * RATE * 2;

    interface Listener {
        /** First audio arrived: capture is really running. */
        void onCaptureStarted();

        /** 0..1, about 16 times a second. */
        void onLevel(float level);

        /** wav is null when cancelled or failed; silenced means the system fed us zeros. */
        void onFinished(byte[] wav, float seconds, boolean silenced, boolean failed);
    }

    private static final class Buffer extends ByteArrayOutputStream {
        Buffer() {
            super(44 + 10 * RATE * 2);
            count = 44; // header filled in by wav()
        }

        byte[] wav() {
            int data = count - 44;
            int[] fields = {0x46464952, 36 + data, 0x45564157, 0x20746d66, 16, 0x00010001, RATE, RATE * 2,
                    0x00100002, 0x61746164, data};
            for (int i = 0; i < fields.length; i++) {
                int v = fields[i];
                for (int k = 0; k < 4; k++) buf[i * 4 + k] = (byte) (v >>> (8 * k));
            }
            return count == buf.length ? buf : java.util.Arrays.copyOf(buf, count);
        }
    }

    private final AudioRecord record;
    private final Listener listener;
    private final Handler ui;
    private volatile boolean stop, cancel;

    @SuppressLint("MissingPermission") // checked by the caller
    Recorder(Listener listener, Handler ui) {
        int min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        record = new AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT, Math.max(min, RATE)); // >= 0.5 s of slack
        if (record.getState() != AudioRecord.STATE_INITIALIZED) {
            record.release();
            throw new IllegalStateException("AudioRecord init failed");
        }
        this.listener = listener;
        this.ui = ui;
        new Thread(this, "vtd-rec").start();
    }

    void stop() {
        stop = true;
    }

    void cancel() {
        cancel = true;
        stop = true;
    }

    @Override
    public void run() {
        Buffer pcm = new Buffer();
        byte[] chunk = new byte[2048]; // 64 ms
        boolean started = false, failed = false, silenced = false;
        try {
            record.startRecording();
            if (record.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) failed = true;
            while (!failed && !stop) {
                int n = record.read(chunk, 0, Math.min(chunk.length, 44 + MAX_BYTES - pcm.size()));
                if (n < 0) {
                    failed = true;
                    break;
                }
                if (n == 0) continue;
                pcm.write(chunk, 0, n);
                if (!started) {
                    started = true;
                    ui.post(listener::onCaptureStarted);
                }
                final float level = level(chunk, n);
                ui.post(() -> listener.onLevel(level));
                if (pcm.size() - 44 >= MAX_BYTES) break; // cap reached: transcribe what we have
            }
            AudioRecordingConfiguration conf = record.getActiveRecordingConfiguration();
            silenced = conf != null && conf.isClientSilenced();
        } catch (RuntimeException e) {
            failed = true;
        } finally {
            try {
                record.stop();
            } catch (RuntimeException ignored) {
                // never started
            }
            record.release();
        }
        final byte[] wav = cancel || failed ? null : pcm.wav();
        final float seconds = (pcm.size() - 44) / (2f * RATE);
        final boolean s = silenced, f = failed && !cancel;
        ui.post(() -> listener.onFinished(wav, seconds, s, f));
    }

    private static float level(byte[] b, int n) {
        long sum = 0;
        for (int i = 0; i + 1 < n; i += 2) {
            int v = (short) ((b[i] & 0xff) | (b[i + 1] << 8));
            sum += (long) v * v;
        }
        double rms = Math.sqrt(sum / Math.max(1.0, n / 2.0));
        double db = 20 * Math.log10(Math.max(rms, 1) / 32768.0); // -90..0
        return (float) Math.max(0, Math.min(1, (db + 55) / 45)); // speech sits roughly at -40..-10 dBFS
    }
}
