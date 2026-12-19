package io.github.mq37.vtd;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Outline;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.view.View;
import android.view.ViewOutlineProvider;

/** The round button: draws every state in code (no bitmaps). */
final class BubbleView extends View {
    static final int IDLE = 0, RECORDING = 1, BUSY = 2, DONE = 3, ERROR = 4;

    private final float dp;
    private final int size, ring;
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint glyph = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint halo = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path = new Path();
    private final RectF r = new RectF();
    private final int accent;
    private int state = IDLE;
    private float level, shown; // target and smoothed microphone level
    private boolean warn;

    BubbleView(Context c) {
        super(c);
        dp = c.getResources().getDisplayMetrics().density;
        size = Math.round(52 * dp);
        ring = Math.round(8 * dp);
        accent = c.getColor(android.R.color.system_accent1_600);
        glyph.setStrokeCap(Paint.Cap.ROUND);
        glyph.setStrokeJoin(Paint.Join.ROUND);
        setOutlineProvider(new ViewOutlineProvider() {
            @Override
            public void getOutline(View v, Outline o) {
                o.setOval(ring, ring, ring + size, ring + size);
            }
        });
        setElevation(6 * dp);
        setClickable(true);
        setFocusable(false);
        setDefaultFocusHighlightEnabled(false);
        setHapticFeedbackEnabled(true);
        update();
    }

    void set(int state, boolean warn) {
        if (this.state != state) {
            level = shown = 0;
        }
        this.state = state;
        this.warn = warn;
        update();
        invalidate();
    }

    int state() {
        return state;
    }

    void level(float l) {
        level = l;
        invalidate();
    }

    private void update() {
        String[] labels = {"Dictate", "Stop and insert", "Transcribing", "Inserted", "Retry dictation"};
        setContentDescription(labels[state]);
    }

    @Override
    protected void onMeasure(int w, int h) {
        setMeasuredDimension(size + 2 * ring, size + 2 * ring);
    }

    @Override
    protected void onDraw(Canvas c) {
        float cx = getWidth() / 2f, cy = getHeight() / 2f, rad = size / 2f;
        int color;
        switch (state) {
            case RECORDING: color = warn ? 0xFFE37400 : 0xFFD93025; break;
            case DONE: color = 0xFF188038; break;
            case ERROR: color = 0xFFF9AB00; break;
            default: color = accent;
        }
        if (state == RECORDING) {
            shown += (level - shown) * 0.35f; // smooth toward the latest level
            halo.setColor(color);
            halo.setAlpha(70);
            c.drawCircle(cx, cy, rad + ring * shown, halo);
            if (Math.abs(level - shown) > 0.01f) postInvalidateOnAnimation();
        }
        fill.setColor(color);
        c.drawCircle(cx, cy, rad, fill);
        int ink = state == ERROR ? 0xFF202124 : Color.WHITE;
        glyph.setColor(ink);
        float u = rad / 26f; // glyph unit: drawn on a 52-unit bubble
        switch (state) {
            case RECORDING:
                glyph.setStyle(Paint.Style.FILL);
                r.set(cx - 8 * u, cy - 8 * u, cx + 8 * u, cy + 8 * u);
                c.drawRoundRect(r, 3 * u, 3 * u, glyph);
                break;
            case BUSY:
                glyph.setStyle(Paint.Style.STROKE);
                glyph.setStrokeWidth(3 * u);
                r.set(cx - 11 * u, cy - 11 * u, cx + 11 * u, cy + 11 * u);
                float t = (System.nanoTime() / 1_000_000L % 1000) * 0.36f;
                c.drawArc(r, t, 270, false, glyph);
                postInvalidateOnAnimation();
                break;
            case DONE:
                glyph.setStyle(Paint.Style.STROKE);
                glyph.setStrokeWidth(3.5f * u);
                path.reset();
                path.moveTo(cx - 9 * u, cy);
                path.lineTo(cx - 3 * u, cy + 6 * u);
                path.lineTo(cx + 9 * u, cy - 6 * u);
                c.drawPath(path, glyph);
                break;
            case ERROR:
                glyph.setStyle(Paint.Style.FILL);
                r.set(cx - 2 * u, cy - 11 * u, cx + 2 * u, cy + 3 * u);
                c.drawRoundRect(r, 2 * u, 2 * u, glyph);
                c.drawCircle(cx, cy + 8.5f * u, 2.3f * u, glyph);
                break;
            default: // microphone
                glyph.setStyle(Paint.Style.FILL);
                r.set(cx - 5 * u, cy - 13 * u, cx + 5 * u, cy + 3 * u);
                c.drawRoundRect(r, 5 * u, 5 * u, glyph);
                glyph.setStyle(Paint.Style.STROKE);
                glyph.setStrokeWidth(2.5f * u);
                r.set(cx - 9 * u, cy - 7 * u, cx + 9 * u, cy + 7 * u);
                c.drawArc(r, 0, 180, false, glyph);
                c.drawLine(cx, cy + 7 * u, cx, cy + 12 * u, glyph);
                c.drawLine(cx - 5 * u, cy + 12 * u, cx + 5 * u, cy + 12 * u, glyph);
        }
    }
}
