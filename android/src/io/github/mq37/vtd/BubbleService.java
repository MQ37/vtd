package io.github.mq37.vtd;

import android.Manifest;
import android.accessibilityservice.AccessibilityService;
import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.app.KeyguardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

/**
 * Owns the bubble: shows it while a keyboard is open, records on tap, sends the audio to the
 * gateway and inserts the transcript. Everything runs on the main thread except capture and HTTP.
 */
public final class BubbleService extends AccessibilityService implements Recorder.Listener {
    static BubbleService running; // main thread only

    private static final long HIDE_MS = 10 * 60_000L, DEBOUNCE_MS = 400, WARN_AT_MS = (Recorder.MAX_SECONDS - 30) * 1000L;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final Runnable refresh = this::refresh, tick = this::tick;
    private final Runnable settle = () -> {
        setState(BubbleView.IDLE);
        refresh();
    };
    private final Runnable collapse = () -> pill(null);
    private final Runnable slow = () -> pill("Still transcribing…");

    private WindowManager wm;
    private float dp;
    private int box; // bubble window height
    private LinearLayout root;
    private BubbleView bubble;
    private TextView pill, cancel, target;
    private WindowManager.LayoutParams lp, targetLp;
    private boolean right, visible, dragging, overTarget;
    private float lift; // dp between the bubble window and the keyboard top
    private int absY = -1;
    private Rect ime;
    private long hiddenUntil, changedAt, capturedAt;
    private float downX, downY;
    private int startY;

    private AccessibilityNodeInfo field;
    private CharSequence fieldPkg;
    private Recorder recorder;
    private Gateway call;
    private byte[] pending;
    private int error, serverWarn;
    private boolean warned;
    private AudioFocusRequest focus;

    @Override
    protected void onServiceConnected() {
        running = this;
        wm = getSystemService(WindowManager.class);
        dp = getResources().getDisplayMetrics().density;
        SharedPreferences p = Gateway.prefs(this);
        right = p.getBoolean("right", true);
        lift = p.getFloat("lift", 88);
        bubble = new BubbleView(this);
        bubble.measure(0, 0);
        box = bubble.getMeasuredHeight();
        pill = chip("", false);
        pill.setOnClickListener(v -> onTap());
        cancel = chip("✕", true);
        cancel.setContentDescription("Cancel dictation");
        cancel.setOnClickListener(v -> cancel());
        root = new LinearLayout(this);
        root.setGravity(Gravity.CENTER_VERTICAL);
        arrange();
        bubble.setOnTouchListener(this::touch);
        lp = new WindowManager.LayoutParams(WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                PixelFormat.TRANSLUCENT);
        lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
        lp.setFitInsetsTypes(0);
        lp.gravity = Gravity.TOP | (right ? Gravity.RIGHT : Gravity.LEFT);
        lp.setTitle("VTD bubble");
        root.setVisibility(View.GONE);
        wm.addView(root, lp);
        setState(BubbleView.IDLE);
        refresh();
    }

    private TextView chip(String text, boolean round) {
        TextView t = new TextView(this);
        t.setText(text);
        t.setTextColor(0xFFFFFFFF);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, round ? 18 : 14);
        t.setFontFeatureSettings("tnum");
        t.setMaxLines(2);
        t.setGravity(Gravity.CENTER);
        t.setMaxWidth(Math.round(230 * dp));
        t.setEllipsize(android.text.TextUtils.TruncateAt.END);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xEB202124);
        bg.setCornerRadius(20 * dp);
        t.setBackground(bg);
        int h = Math.round(40 * dp);
        t.setMinHeight(h);
        t.setMinWidth(h);
        if (!round) t.setPadding(Math.round(14 * dp), Math.round(6 * dp), Math.round(14 * dp), Math.round(6 * dp));
        t.setVisibility(View.GONE);
        return t;
    }

    /** Child order keeps the bubble at the screen edge and the ✕ farthest from the thumb's target. */
    private void arrange() {
        root.removeAllViews();
        View[] order = right ? new View[]{cancel, pill, bubble} : new View[]{bubble, pill, cancel};
        for (View v : order) {
            LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-2, -2);
            if (v == cancel) p.setMargins(Math.round(4 * dp), 0, Math.round(4 * dp), 0);
            root.addView(v, p);
        }
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        ui.removeCallbacks(refresh);
        ui.postDelayed(refresh, 60); // coalesce bursts of window events
    }

    @Override
    public void onInterrupt() {
    }

    @Override
    public void onConfigurationChanged(Configuration c) {
        super.onConfigurationChanged(c);
        ui.post(refresh);
    }

    @Override
    public void onDestroy() {
        cancel();
        ui.removeCallbacksAndMessages(null);
        if (root != null) wm.removeViewImmediate(root);
        hideTarget();
        running = null;
        super.onDestroy();
    }

    /** Called by the app's settings screen: brings a hidden bubble back. */
    void unhide() {
        hiddenUntil = 0;
        refresh();
    }

    private void refresh() {
        if (root == null || dragging) return;
        Rect kb = null;
        AccessibilityNodeInfo focused = null;
        try {
            for (AccessibilityWindowInfo w : getWindows()) {
                if (w.getType() == AccessibilityWindowInfo.TYPE_INPUT_METHOD) {
                    kb = new Rect();
                    w.getBoundsInScreen(kb);
                    if (kb.height() < 50 * dp) kb = null; // collapsed or floating stub
                    break;
                }
            }
            focused = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        } catch (RuntimeException ignored) {
            // the window list can change underneath us; next event retries
        }
        int st = bubble.state();
        boolean active = st == BubbleView.RECORDING || st == BubbleView.BUSY;
        // Any field the keyboard types into qualifies; Inserter picks a way in that the field accepts.
        boolean ok = kb != null && SystemClock.uptimeMillis() >= hiddenUntil
                && !getSystemService(KeyguardManager.class).isKeyguardLocked();
        if (ok && st == BubbleView.ERROR && fieldPkg != null && !TextUtils.equals(fieldPkg, inputPackage(focused))) {
            pending = null; // a failed dictation from another app: never retry it here
            setState(BubbleView.IDLE);
        }
        if (kb != null || !active) ime = kb;
        boolean show = active || ok;
        if (show != visible) {
            visible = show;
            root.setVisibility(show ? View.VISIBLE : View.GONE);
        }
        if (show) place();
    }

    private void place() {
        WindowMetrics m = wm.getCurrentWindowMetrics();
        Rect screen = m.getBounds();
        int top = m.getWindowInsets().getInsets(WindowInsets.Type.statusBars() | WindowInsets.Type.displayCutout()).top;
        int bottom = ime != null ? ime.top : screen.bottom;
        int y = ime != null ? ime.top - Math.round(lift * dp) - box : absY >= 0 ? absY : screen.height() * 35 / 100;
        y = Math.max(top, Math.min(y, bottom - box));
        int gravity = Gravity.TOP | (right ? Gravity.RIGHT : Gravity.LEFT);
        absY = y;
        if (lp.gravity == gravity && lp.x == 0 && lp.y == y) return; // most events change nothing
        lp.gravity = gravity;
        lp.x = 0;
        lp.y = y;
        wm.updateViewLayout(root, lp);
    }

    // ---- touch: tap, drag to an edge, or drag onto the ✕ target to hide ----

    private boolean touch(View v, MotionEvent e) {
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                downX = e.getRawX();
                downY = e.getRawY();
                startY = lp.y;
                dragging = false;
                v.animate().scaleX(0.9f).scaleY(0.9f).setDuration(80).start();
                return true;
            case MotionEvent.ACTION_MOVE:
                float dx = e.getRawX() - downX, dy = e.getRawY() - downY;
                if (!dragging && Math.hypot(dx, dy) > ViewConfiguration.get(this).getScaledTouchSlop() * 1.5) {
                    dragging = true;
                    lp.gravity = Gravity.TOP | Gravity.LEFT;
                    showTarget();
                }
                if (dragging) drag(e.getRawX(), e.getRawY());
                return true;
            case MotionEvent.ACTION_UP:
                v.animate().scaleX(1f).scaleY(1f).setDuration(120).start();
                if (dragging) drop(e.getRawX());
                else onTap();
                return true;
            case MotionEvent.ACTION_CANCEL:
                v.animate().scaleX(1f).scaleY(1f).setDuration(120).start();
                if (dragging) drop(e.getRawX());
                return true;
            default:
                return false;
        }
    }

    private int bubbleOffset() {
        return right ? root.getWidth() - bubble.getWidth() : 0;
    }

    private void drag(float x, float y) {
        lp.x = Math.round(x) - bubbleOffset() - bubble.getWidth() / 2;
        lp.y = startY + Math.round(y - downY);
        wm.updateViewLayout(root, lp);
        boolean over = nearTarget();
        if (over != overTarget) {
            overTarget = over;
            target.animate().scaleX(over ? 1.25f : 1f).scaleY(over ? 1.25f : 1f).setDuration(120).start();
            if (over) bubble.performHapticFeedback(HapticFeedbackConstants.SEGMENT_TICK);
        }
    }

    private boolean nearTarget() {
        if (target == null) return false;
        Rect s = wm.getCurrentWindowMetrics().getBounds();
        float bx = lp.x + bubbleOffset() + bubble.getWidth() / 2f, by = lp.y + bubble.getHeight() / 2f;
        float tx = s.width() / 2f, ty = s.height() - targetLp.y - target.getHeight() / 2f;
        return Math.hypot(bx - tx, by - ty) < 72 * dp;
    }

    private void drop(float x) {
        boolean hide = nearTarget();
        hideTarget();
        Rect s = wm.getCurrentWindowMetrics().getBounds();
        if (hide) {
            dragging = false;
            cancel();
            hiddenUntil = SystemClock.uptimeMillis() + HIDE_MS;
            Toast.makeText(this, "Bubble hidden for 10 minutes. Open VTD to bring it back.", Toast.LENGTH_SHORT).show();
            refresh();
            return;
        }
        right = x > s.width() / 2f;
        if (ime != null) lift = Math.max(0, (ime.top - lp.y - box) / dp);
        absY = lp.y;
        Gateway.prefs(this).edit().putBoolean("right", right).putFloat("lift", lift).apply();
        ValueAnimator a = ValueAnimator.ofInt(lp.x, right ? s.width() - root.getWidth() : 0).setDuration(160);
        a.addUpdateListener(an -> {
            lp.x = (int) an.getAnimatedValue();
            wm.updateViewLayout(root, lp);
        });
        a.addListener(new AnimatorListenerAdapter() {
            @Override
            public void onAnimationEnd(Animator an) {
                dragging = false;
                arrange();
                refresh();
            }
        });
        a.start();
    }

    private void showTarget() {
        if (target != null) return;
        target = chip("✕", true);
        target.setTextSize(TypedValue.COMPLEX_UNIT_SP, 22);
        target.setMinWidth(Math.round(56 * dp));
        target.setMinHeight(Math.round(56 * dp));
        target.setVisibility(View.VISIBLE);
        target.setContentDescription("Drop here to hide the bubble for 10 minutes");
        targetLp = new WindowManager.LayoutParams(-2, -2, WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                PixelFormat.TRANSLUCENT);
        targetLp.setFitInsetsTypes(0);
        targetLp.gravity = Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL;
        targetLp.y = Math.round(56 * dp);
        wm.addView(target, targetLp);
    }

    private void hideTarget() {
        if (target != null) wm.removeViewImmediate(target);
        target = null;
        overTarget = false;
    }

    // ---- dictation ----

    private void onTap() {
        if (SystemClock.uptimeMillis() - changedAt < DEBOUNCE_MS) return;
        switch (bubble.state()) {
            case BubbleView.RECORDING:
                bubble.performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK);
                recorder.stop();
                setState(BubbleView.BUSY);
                return;
            case BubbleView.BUSY:
                return;
            case BubbleView.ERROR:
                if (pending != null) {
                    send(pending);
                    return;
                }
                // fall through: start a new dictation
            default:
                start();
        }
    }

    private void start() {
        Gateway g = new Gateway(this);
        if (!g.configured()) {
            fail(Gateway.NOT_SET);
            openApp();
            return;
        }
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            fail(Gateway.MIC);
            openApp();
            return;
        }
        if (Gateway.network(this, g.base()) == Gateway.OFFLINE) {
            fail(Gateway.OFFLINE); // don't record speech we already know we cannot send
            return;
        }
        field = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        fieldPkg = inputPackage(field);
        pending = null;
        serverWarn = Gateway.OK;
        warned = false;
        capturedAt = 0;
        try {
            recorder = new Recorder(this, ui);
        } catch (RuntimeException e) {
            fail(Gateway.MIC);
            return;
        }
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANT)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .build();
        getSystemService(AudioManager.class).requestAudioFocus(focus); // pauses music while dictating
        setState(BubbleView.RECORDING);
        pill("0:00");
        // Probe the server while the user talks, so a problem shows before they finish.
        Gateway probe = new Gateway(this);
        Recorder mine = recorder;
        new Thread(() -> {
            Gateway.Result r = probe.health();
            ui.post(() -> {
                if (recorder == mine && r.code != Gateway.OK) {
                    serverWarn = r.code;
                    tick();
                }
            });
        }, "vtd-probe").start();
    }

    @Override
    public void onCaptureStarted() {
        if (bubble.state() != BubbleView.RECORDING) return;
        capturedAt = SystemClock.uptimeMillis();
        bubble.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
        tick();
    }

    private void tick() {
        ui.removeCallbacks(tick);
        if (bubble.state() != BubbleView.RECORDING || capturedAt == 0) return;
        long ms = SystemClock.uptimeMillis() - capturedAt;
        if (ms >= WARN_AT_MS && !warned) {
            warned = true;
            bubble.set(BubbleView.RECORDING, true);
            bubble.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
        }
        long s = ms / 1000;
        String time = s / 60 + ":" + (s % 60 < 10 ? "0" : "") + s % 60;
        pill(serverWarn == Gateway.OK ? time : time + " · " + Gateway.message(serverWarn));
        ui.postDelayed(tick, 250);
    }

    @Override
    public void onLevel(float level) {
        if (bubble.state() == BubbleView.RECORDING) bubble.level(level);
    }

    @Override
    public void onFinished(byte[] wav, float seconds, boolean silenced, boolean failed) {
        recorder = null;
        abandonFocus();
        ui.removeCallbacks(tick);
        int st = bubble.state();
        if (st != BubbleView.RECORDING && st != BubbleView.BUSY) return; // cancelled
        if (failed) fail(Gateway.MIC);
        else if (silenced) fail(Gateway.MIC_BLOCKED);
        else if (wav == null || seconds < 0.3f) fail(Gateway.NOTHING_HEARD);
        else send(wav);
    }

    private void send(byte[] wav) {
        pending = wav;
        setState(BubbleView.BUSY);
        Gateway g = new Gateway(this);
        call = g;
        ui.postDelayed(slow, 12_000);
        new Thread(() -> {
            Gateway.Result r = g.transcribe(wav);
            ui.post(() -> done(g, r));
        }, "vtd-send").start();
    }

    private void done(Gateway g, Gateway.Result r) {
        if (call != g) return; // cancelled meanwhile
        call = null;
        if (r.code != Gateway.OK) {
            fail(r.code);
            return;
        }
        pending = null;
        if (r.text.isEmpty()) {
            fail(Gateway.NOTHING_HEARD);
            return;
        }
        int how = Inserter.insert(this, field, fieldPkg, r.text);
        field = null;
        setState(BubbleView.DONE);
        bubble.performHapticFeedback(HapticFeedbackConstants.CONFIRM);
        if (how == Inserter.COPIED) pill("Copied. Paste it where you want it");
        ui.postDelayed(settle, how == Inserter.COPIED ? 3000 : 700);
    }

    private void fail(int code) {
        error = code;
        if (!Gateway.retryable(code)) pending = null;
        setState(BubbleView.ERROR);
        bubble.performHapticFeedback(HapticFeedbackConstants.REJECT);
        pill(Gateway.message(code) + (pending != null ? "\nTap to retry" : ""));
        ui.postDelayed(collapse, 8000);
    }

    private void cancel() {
        boolean active = recorder != null || call != null;
        if (recorder != null) recorder.cancel();
        if (call != null) call.cancel();
        recorder = null;
        call = null;
        pending = null;
        abandonFocus();
        if (bubble != null) {
            if (active) bubble.performHapticFeedback(HapticFeedbackConstants.REJECT);
            setState(BubbleView.IDLE);
            refresh();
        }
    }

    private void setState(int s) {
        changedAt = SystemClock.uptimeMillis();
        ui.removeCallbacks(settle);
        ui.removeCallbacks(collapse);
        ui.removeCallbacks(slow);
        bubble.set(s, false);
        cancel.setVisibility(s == BubbleView.RECORDING || s == BubbleView.BUSY ? View.VISIBLE : View.GONE);
        pill(null);
    }

    private void pill(String text) {
        // Announce results and errors to screen readers, not every timer tick.
        pill.setAccessibilityLiveRegion(bubble.state() == BubbleView.RECORDING
                ? View.ACCESSIBILITY_LIVE_REGION_NONE : View.ACCESSIBILITY_LIVE_REGION_POLITE);
        pill.setText(text);
        pill.setVisibility(text == null ? View.GONE : View.VISIBLE);
    }

    private void abandonFocus() {
        if (focus != null) getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
        focus = null;
    }

    /** The app being typed into: the keyboard's editor, else the focused node's app. */
    private CharSequence inputPackage(AccessibilityNodeInfo focused) {
        CharSequence pkg = Inserter.editorPackage(this);
        return pkg != null ? pkg : focused != null ? focused.getPackageName() : null;
    }

    private void openApp() {
        startActivity(new Intent(this, Main.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
    }
}
