package io.github.mq37.vtd;

import android.Manifest;
import android.app.Activity;
import android.content.ComponentName;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.provider.Settings;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.WindowInsets;
import android.view.accessibility.AccessibilityManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** The only screen: setup checklist, server URL and token, and a field to try the bubble. */
public final class Main extends Activity {
    private float dp;
    private int accent, muted, primary;
    private boolean sideloaded;
    private LinearLayout page;
    private ScrollView scroll;
    private TextView micState, bubbleState, serverState, restricted;
    private Button micFix, bubbleFix, infoFix, test;
    private EditText url, token;
    private int serverResult = -1;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (getActionBar() != null) getActionBar().hide();
        if ((getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_NIGHT_MASK)
                != android.content.res.Configuration.UI_MODE_NIGHT_YES) {
            int light = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                    | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
            getWindow().getInsetsController().setSystemBarsAppearance(light, light);
        }
        dp = getResources().getDisplayMetrics().density;
        accent = getColor(android.R.color.system_accent1_600);
        TypedValue tv = new TypedValue();
        getTheme().resolveAttribute(android.R.attr.textColorSecondary, tv, true);
        muted = getColor(tv.resourceId);
        getTheme().resolveAttribute(android.R.attr.textColorPrimary, tv, true);
        primary = getColor(tv.resourceId);
        try { // Android restricts accessibility for apps installed from a downloaded or local file
            int src = getPackageManager().getInstallSourceInfo(getPackageName()).getPackageSource();
            sideloaded = src == PackageInstaller.PACKAGE_SOURCE_DOWNLOADED_FILE
                    || src == PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE;
        } catch (PackageManager.NameNotFoundException ignored) {
            // our own package always exists
        }

        scroll = new ScrollView(this);
        scroll.setOnApplyWindowInsetsListener((v, in) -> {
            android.graphics.Insets b = in.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
            v.setPadding(b.left, b.top, b.right, b.bottom);
            return WindowInsets.CONSUMED;
        });
        page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        int pad = px(20);
        page.setPadding(pad, pad, pad, pad);
        scroll.addView(page);
        setContentView(scroll);

        TextView title = text("VTD", 30, true);
        page.addView(title);
        TextView sub = text("Tap the bubble above your keyboard, speak, tap again. The text lands where your cursor is.", 15, false);
        sub.setTextColor(muted);
        page.addView(sub);

        heading("Setup");
        micState = row("Microphone", micFix = button("Allow", v -> fixMic()));
        bubbleState = row("Dictation bubble", bubbleFix = button("Turn on", v -> openAccessibility()));
        restricted = text("Switch greyed out? Android limits apps installed from a file. Tap the switch once, "
                + "then App info → ⋮ → Allow restricted settings, and come back.", 13, false);
        restricted.setTextColor(muted);
        page.addView(restricted);
        infoFix = button("App info", v -> startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", getPackageName(), null))));
        LinearLayout infoRow = new LinearLayout(this);
        infoRow.setGravity(Gravity.END);
        infoRow.addView(infoFix);
        page.addView(infoRow);
        serverState = row("Server", test = button("Test", v -> test()));

        heading("Server");
        SharedPreferences p = Gateway.prefs(this);
        url = field("Server URL, e.g. https://vtd.example or http://100.x.y.z:8765",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI, p.getString("url", ""));
        token = field("Token", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD,
                p.getString("token", ""));
        TextWatcher dirty = new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int a, int b, int c) {
            }

            public void onTextChanged(CharSequence s, int a, int b, int c) {
            }

            public void afterTextChanged(Editable e) {
                serverResult = -1;
                showServer();
                save(false); // the bubble uses new values at once; errors show when leaving the field
            }
        };
        url.addTextChangedListener(dirty);
        token.addTextChangedListener(dirty);
        url.setOnFocusChangeListener((v, has) -> {
            if (!has) save(true);
        });

        heading("Try it");
        EditText tryIt = field("Tap here, then tap the bubble", InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES, "");
        tryIt.setMinLines(3);
        tryIt.setGravity(Gravity.TOP | Gravity.START);
        tryIt.setOnFocusChangeListener((v, has) -> { // keep it above the keyboard once that has opened
            if (has) scroll.postDelayed(() -> scroll.smoothScrollTo(0, page.getHeight()), 400);
        });

        TextView privacy = text("Audio stays in memory and goes only to your server. Nothing is stored or logged.", 13, false);
        privacy.setTextColor(muted);
        privacy.setPadding(0, px(24), 0, 0);
        page.addView(privacy);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (BubbleService.running != null) BubbleService.running.unhide();
        refresh();
        if (serverResult < 0 && new Gateway(this).configured()) test(); // the checklist reflects reality
    }

    @Override
    protected void onPause() {
        save(true);
        super.onPause();
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] perms, int[] results) {
        refresh();
    }

    private void refresh() {
        boolean mic = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
        state(micState, mic, mic ? "Allowed" : "Needed to hear you");
        micFix.setVisibility(mic ? View.GONE : View.VISIBLE);
        boolean on = serviceOn();
        state(bubbleState, on, on ? "On" : "Off. Turn on “VTD dictation bubble” in Accessibility");
        bubbleFix.setVisibility(on ? View.GONE : View.VISIBLE);
        restricted.setVisibility(on || !sideloaded ? View.GONE : View.VISIBLE);
        ((View) infoFix.getParent()).setVisibility(on || !sideloaded ? View.GONE : View.VISIBLE);
        showServer();
    }

    private void showServer() {
        if (serverResult < 0) {
            serverState.setText("Server\nNot tested");
            serverState.setCompoundDrawablesRelative(null, null, null, null);
            return;
        }
        state(serverState, serverResult == Gateway.OK,
                serverResult == Gateway.OK ? "Connected" : Gateway.message(serverResult));
    }

    private boolean serviceOn() {
        ComponentName me = new ComponentName(this, BubbleService.class);
        for (android.accessibilityservice.AccessibilityServiceInfo i : getSystemService(AccessibilityManager.class)
                .getEnabledAccessibilityServiceList(android.accessibilityservice.AccessibilityServiceInfo.FEEDBACK_ALL_MASK)) {
            if (me.equals(ComponentName.unflattenFromString(i.getId()))) return true;
        }
        return false;
    }

    private void fixMic() {
        if (shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
                || !Gateway.prefs(this).getBoolean("asked_mic", false)) {
            Gateway.prefs(this).edit().putBoolean("asked_mic", true).apply();
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 1);
        } else { // permanently denied: only Settings can change it
            startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", getPackageName(), null)));
        }
    }

    private void openAccessibility() {
        // The per-service page is not public API; Settings highlights the entry named by these extras.
        String me = new ComponentName(this, BubbleService.class).flattenToString();
        Bundle args = new Bundle();
        args.putString(":settings:fragment_args_key", me);
        startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
                .putExtra(":settings:fragment_args_key", me).putExtra(":settings:show_fragment_args", args));
    }

    /** Saves the fields; returns false when the URL is not acceptable (and marks it if asked). */
    private boolean save(boolean mark) {
        SharedPreferences.Editor e = Gateway.prefs(this).edit().putString("token", token.getText().toString().trim());
        String raw = url.getText().toString();
        boolean ok = true;
        try {
            e.putString("url", raw.trim().isEmpty() ? "" : Gateway.check(raw));
            url.setError(null);
        } catch (IllegalArgumentException ex) {
            ok = false;
            if (mark) url.setError(ex.getMessage());
        }
        e.apply();
        return ok;
    }

    private void test() {
        if (!test.isEnabled() || !save(true)) return; // one test at a time
        test.setEnabled(false);
        serverState.setText("Server\nTesting…");
        Gateway g = new Gateway(this);
        new Thread(() -> {
            Gateway.Result r = g.health();
            runOnUiThread(() -> {
                if (isDestroyed()) return;
                test.setEnabled(true);
                serverResult = r.code;
                showServer();
            });
        }, "vtd-test").start();
    }

    // ---- small view helpers ----

    private int px(float v) {
        return Math.round(v * dp);
    }

    private TextView text(String s, float sp, boolean bold) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextColor(primary);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        if (bold) t.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        return t;
    }

    private void heading(String s) {
        TextView h = text(s, 14, true);
        h.setTextColor(accent);
        h.setPadding(0, px(24), 0, px(8));
        h.setAccessibilityHeading(true);
        page.addView(h);
    }

    private Button button(String label, View.OnClickListener l) {
        Button b = new Button(this, null, android.R.attr.borderlessButtonStyle);
        b.setText(label);
        b.setTextColor(accent);
        b.setOnClickListener(l);
        return b;
    }

    private TextView row(String label, Button action) {
        LinearLayout r = new LinearLayout(this);
        r.setGravity(Gravity.CENTER_VERTICAL);
        r.setMinimumHeight(px(56));
        TextView t = text(label, 16, false);
        t.setCompoundDrawablePadding(px(12));
        r.addView(t, new LinearLayout.LayoutParams(0, -2, 1));
        r.addView(action);
        page.addView(r);
        return t;
    }

    private void state(TextView t, boolean ok, String detail) {
        String label = t.getText().toString().split("\n")[0];
        android.text.SpannableString s = new android.text.SpannableString(label + "\n" + detail);
        s.setSpan(new android.text.style.ForegroundColorSpan(ok ? muted : 0xFFB3261E), label.length() + 1,
                s.length(), 0);
        s.setSpan(new android.text.style.RelativeSizeSpan(0.85f), label.length() + 1, s.length(), 0);
        t.setText(s);
        GradientDrawable dot = new GradientDrawable();
        dot.setShape(GradientDrawable.OVAL);
        dot.setColor(ok ? 0xFF188038 : 0xFFB3261E);
        dot.setSize(px(10), px(10));
        dot.setBounds(0, 0, px(10), px(10));
        t.setCompoundDrawablesRelative(dot, null, null, null);
        t.setContentDescription(label + ": " + detail);
    }

    private EditText field(String hint, int type, String value) {
        EditText e = new EditText(this);
        e.setHint(hint);
        e.setInputType(type);
        e.setText(value);
        e.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        page.addView(e, new LinearLayout.LayoutParams(-1, -2));
        return e;
    }
}
