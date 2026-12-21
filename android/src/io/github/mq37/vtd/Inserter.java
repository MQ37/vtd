package io.github.mq37.vtd;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.InputMethod;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.os.PersistableBundle;
import android.text.InputType;
import android.text.TextUtils;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.SurroundingText;

/** Puts a transcript into a text field of another app, or on the clipboard when that is not possible. */
final class Inserter {
    static final int INSERTED = 0, PASTED = 1, COPIED = 2;

    private Inserter() {
    }

    /** Fields whose whole text we may rewrite: editable plain text, not a password or number/phone/date field. */
    static boolean rewritable(AccessibilityNodeInfo n) {
        if (n == null || n.isPassword() || !n.isEnabled()) return false;
        CharSequence cls = n.getClassName();
        if (!n.isEditable() && (cls == null || !cls.toString().endsWith("EditText"))) return false;
        int kind = n.getInputType() & InputType.TYPE_MASK_CLASS;
        return kind != InputType.TYPE_CLASS_NUMBER && kind != InputType.TYPE_CLASS_PHONE
                && kind != InputType.TYPE_CLASS_DATETIME;
    }

    /**
     * Inserts into the field that had focus when recording started. If it is gone, only a focused field
     * in the same app qualifies; text never lands in a different app.
     */
    static int insert(AccessibilityService s, AccessibilityNodeInfo target, CharSequence pkg, String text) {
        AccessibilityNodeInfo node = null;
        if (target != null && target.refresh() && rewritable(target)) {
            node = target;
        } else {
            AccessibilityNodeInfo f = s.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
            if (rewritable(f) && pkg != null && TextUtils.equals(pkg, f.getPackageName())) node = f;
        }
        if (node != null && setText(node, text)) return INSERTED;
        if (type(s, pkg, text)) return INSERTED;
        if (node != null && paste(s, node, text)) return PASTED;
        clip(s, text);
        return COPIED;
    }

    /** Package of the editor the keyboard is typing into, or null when no input is active. */
    static CharSequence editorPackage(AccessibilityService s) {
        InputMethod im = s.getInputMethod();
        EditorInfo ei = im != null && im.getCurrentInputStarted() ? im.getCurrentInputEditorInfo() : null;
        return ei != null ? ei.packageName : null;
    }

    /**
     * Types through the input connection the keyboard uses, so it works in fields that expose no editable
     * accessibility node or cannot be rewritten: passwords, numbers, terminals, custom editors.
     */
    private static boolean type(AccessibilityService s, CharSequence pkg, String text) {
        InputMethod im = s.getInputMethod();
        if (im == null || pkg == null || !TextUtils.equals(pkg, editorPackage(s))) return false;
        InputMethod.AccessibilityInputConnection ic = im.getCurrentInputConnection();
        if (ic == null) return false;
        SurroundingText before = ic.getSurroundingText(1, 1, 0);
        String t = text.trim();
        if (before != null && before.getText() != null) {
            CharSequence cur = before.getText();
            int a = Math.min(before.getSelectionStart(), before.getSelectionEnd());
            int b = Math.max(before.getSelectionStart(), before.getSelectionEnd());
            if (a >= 0 && b <= cur.length()) t = spaced(cur, a, b, text);
        }
        if (t.isEmpty()) return false;
        ic.commitText(t, 1, null);
        if (before == null) return true; // the editor hides its text (terminals): nothing to check against
        // commitText reports nothing; a field that filters input (digits only) must not swallow the text.
        SurroundingText after = ic.getSurroundingText(t.length(), 0, 0);
        if (after == null || after.getText() == null) return true;
        CharSequence got = after.getText();
        int end = after.getSelectionStart();
        return end >= t.length() && end <= got.length() && t.contentEquals(got.subSequence(end - t.length(), end));
    }

    private static boolean setText(AccessibilityNodeInfo node, String text) {
        if (!node.getActionList().contains(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_TEXT)) return false;
        CharSequence cur = node.isShowingHintText() ? "" : node.getText();
        // Unreadable field: replacing it could erase content we cannot see, so paste instead.
        if (cur == null) return false;
        int len = cur.length();
        int a = node.getTextSelectionStart(), b = node.getTextSelectionEnd();
        if (a < 0 || b < 0 || a > len || b > len) a = b = len;
        if (a > b) {
            int t = a;
            a = b;
            b = t;
        }
        String ins = spaced(cur, a, b, text);
        String out = cur.subSequence(0, a) + ins + cur.subSequence(b, len);
        int max = node.getMaxTextLength();
        if (max >= 0 && out.length() > max) return false;
        Bundle args = new Bundle();
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, out);
        if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) return false;
        Bundle sel = new Bundle();
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, a + ins.length());
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, a + ins.length());
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel);
        return true;
    }

    /** Adds a space before/after the transcript where it would otherwise glue onto a word. */
    static String spaced(CharSequence cur, int a, int b, String text) {
        String t = text.trim();
        if (t.isEmpty()) return t;
        if (a > 0 && !Character.isWhitespace(cur.charAt(a - 1)) && ".,;:!?)]}…".indexOf(t.charAt(0)) < 0
                && "([{/-\"'„“".indexOf(cur.charAt(a - 1)) < 0)
            t = " " + t;
        if (b < cur.length() && Character.isLetterOrDigit(cur.charAt(b))) t = t + " ";
        return t;
    }

    private static boolean paste(AccessibilityService s, AccessibilityNodeInfo node, String text) {
        if (!node.getActionList().contains(AccessibilityNodeInfo.AccessibilityAction.ACTION_PASTE)) return false;
        clip(s, text);
        return node.performAction(AccessibilityNodeInfo.ACTION_PASTE);
    }

    private static void clip(AccessibilityService s, String text) {
        ClipData data = ClipData.newPlainText("VTD dictation", text);
        PersistableBundle extras = new PersistableBundle();
        extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true); // no clipboard preview or history
        data.getDescription().setExtras(extras);
        s.getSystemService(ClipboardManager.class).setPrimaryClip(data);
    }
}
