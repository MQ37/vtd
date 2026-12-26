#!/bin/sh
# Emulator end-to-end test; runs inside the emulator container (see emulator-test.sh).
# Real gateway + fake Qwen in the container, the app installed in a headless emulator, and
# 100.64.0.10:8765 inside Android NATed to the container, so the app sees a Tailscale address.
# uiautomator suspends other accessibility services while it dumps, which restarts the bubble service
# and drops a kept recording, so between a failure and its retry only dumpsys/screenshots are used.
# no set -e/-u: every step reports PASS/FAIL and the run continues
API=${1:-36}
U="python3 -I /tools/ui.py"
SHOTS=/tmp/shots
mkdir -p "$SHOTS" /tmp/home /tmp/avd
fails=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { name=$1; shift; if "$@"; then pass "$name"; else fail "$name"; fi; }
shot() { adb exec-out screencap -p > "$SHOTS/$API-$1.png"; }
tapb() { set -- $($U bubble) && adb shell input tap "$1" "$2"; }
field() { $U text "$1" 2>/dev/null; }
requests() { wc -l < /tmp/e2e-requests.log 2>/dev/null || echo 0; }
mode() { printf '%s' "$1" > /tmp/e2e-mode; }
search_field() { # Settings search with an empty, focused field and the keyboard up
  adb shell am force-stop com.android.settings
  adb shell am force-stop com.google.android.settings.intelligence
  adb shell am start -a android.settings.SETTINGS >/dev/null; sleep 3
  $U tap '^Search Settings$'; sleep 2
}

# ---- boot ----
case $API in
  36) IMG='system-images;android-36;google_apis;x86_64' ;;
  37) IMG='system-images;android-37.0;google_apis;x86_64' ;;
esac
echo no | /opt/android/cmdline-tools/latest/bin/avdmanager create avd -n t -k "$IMG" -d pixel_7 >/dev/null 2>&1
sed -i 's/^disk.dataPartition.size=.*/disk.dataPartition.size=4G/' /tmp/avd/t.avd/config.ini
emulator -avd t -no-window -no-snapshot -no-boot-anim -gpu swiftshader_indirect -memory 3072 -cores 4 \
  -no-metrics > /tmp/emu.log 2>&1 &
adb wait-for-device
until [ "$(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; do sleep 2; done
adb shell getprop ro.build.version.release | sed 's/^/Android /'
umask 077; printf 'test-token-0123456789-abcdefghijklmnop' > /tmp/token; umask 022
python3 -I /tools/e2e_server.py /remote/http 8765 /tmp/token > /tmp/gw.log 2>&1 &
adb root >/dev/null; sleep 3; adb wait-for-device
DNAT="-p tcp -d 100.64.0.10 --dport 8765 -j DNAT --to-destination 10.0.2.2:8765"
adb shell iptables -t nat -A OUTPUT $DNAT
adb install /apk/vtd.apk >/dev/null
adb shell settings put system pointer_location 0
sleep 5

# ---- onboarding through the app's own screen ----
adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 3
shot 01-first-run
check "first run shows microphone needed" sh -c "$U text 'Microphone' | grep -q 'Needed'"
$U tap '^Allow$'; sleep 2
shot 02-mic-prompt
$U tap 'While using the app' || $U tap 'Only this time'; sleep 2
adb shell settings put secure enabled_accessibility_services io.github.mq37.vtd/io.github.mq37.vtd.BubbleService
adb shell settings put secure accessibility_enabled 1
adb shell input keyevent HOME; sleep 1
adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 2
$U tap 'Server URL'; sleep 1; adb shell input text 'http://100.64.0.10:8765'
$U tap '^Token$'; sleep 1; adb shell input text 'test-token-0123456789-abcdefghijklmnop'
adb shell input keyevent BACK; sleep 1
$U tap '^Test$'; sleep 3
shot 03-setup-done
check "settings: mic allowed, bubble on, server connected" sh -c \
  "$U text Microphone | grep -q Allowed && $U text 'Dictation bubble' | grep -q On && $U text '^Server' | grep -q Connected"

# ---- 1. own app: try-it field ----
$U tap 'Tap here, then tap the bubble'; sleep 2
shot 04-bubble-idle
check "bubble shows over a focused field" $U bubble
tapb; sleep 2.5; shot 05-recording; tapb; sleep 0.4; shot 06-transcribing; sleep 2.5
shot 07-inserted
check "inserted into own field" sh -c "$U text 'Hello from VTD' | grep -qx 'Hello from VTD.'"

# ---- 2. another app: Settings search, appended with a space ----
search_field
adb shell input text wifi; sleep 1
before=$(requests)
tapb; sleep 3; tapb; sleep 3
shot 08-other-app
check "inserted into another app at the cursor" sh -c "$U text 'wifi' | grep -qx 'wifi Hello from VTD.'"
check "capture not silenced while another app is in front" sh -c \
  "adb shell dumpsys audio | grep 'pack:io.github.mq37.vtd' | tail -1 | grep -q 'not silenced'"
check "one request for one dictation" test "$(requests)" -eq $((before + 1))

# ---- 3. password field (VTD's token): no accessibility text access, so it is typed like a keyboard ----
$U tap 'Clear text'; sleep 1
adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 2
dots() { $U text '^••••' | python3 -I -c 'import sys; print(len(sys.stdin.read().strip()))'; }
n0=$(dots)
$U tap '^••••'; sleep 1; adb shell input keyevent MOVE_END; sleep 1
check "bubble shows in password fields" $U bubble
tapb; sleep 3; tapb; sleep 3
shot 08b-password
n1=$(dots)
added=$((n1 - n0))
check "typed into a password field (+$added chars)" sh -c "[ $added -eq 15 ] || [ $added -eq 16 ]"
# put the token back: the bubble uses the saved token at once
[ "$added" -gt 0 ] && adb shell input keyevent $(yes 67 | head -n "$added" | tr '\n' ' ')
sleep 1
check "token restored" test "$(dots)" -eq "$n0"
adb shell input keyevent BACK

# ---- 4. speech server down, then retry the same audio ----
search_field
mode down
tapb; sleep 2; tapb; sleep 2
shot 09-server-down
mode ''; sleep 1
before=$(requests)
tapb; sleep 3
shot 10-retried
check "server down, then one tap retries the kept recording; inserted once" sh -c \
  "$U text 'Hello from VTD' | grep -qx 'Hello from VTD.'"
check "retry made exactly one request" test "$(requests)" -eq $((before + 1))

# ---- 5. server busy (another decode holds the lock) ----
$U tap 'Clear text'; sleep 1
mode slow
python3 -I - <<'PY' &
import http.client, io, wave
b = io.BytesIO()
with wave.open(b, 'wb') as w:
    w.setparams((1, 2, 16000, 0, 'NONE', ''))
    w.writeframes(b'\0\1' * 16000)
c = http.client.HTTPConnection('127.0.0.1', 8765, timeout=60)
c.request('POST', '/v1/transcribe', b.getvalue(), {'Authorization': 'Bearer test-token-0123456789-abcdefghijklmnop'})
c.getresponse().read()
PY
busy=$!
sleep 1
tapb; sleep 2; tapb; sleep 2
shot 11-busy
mode ''
wait "$busy"
before=$(requests)
tapb; sleep 3
check "busy, then retry inserts once" sh -c "$U text 'Hello from VTD' | grep -qx 'Hello from VTD.'"
check "busy retry made exactly one request" test "$(requests)" -eq $((before + 1))

# ---- 6. Tailscale path gone: warning while recording, then retry once it is back ----
$U tap 'Clear text'; sleep 1
adb shell iptables -t nat -D OUTPUT $DNAT
tapb; sleep 7; shot 12-unreachable-recording; tapb; sleep 8
shot 13-unreachable
adb shell iptables -t nat -A OUTPUT $DNAT; sleep 2 # let the emulator's NAT settle
tapb; sleep 6
check "unreachable, then retry after reconnect inserts once" sh -c \
  "$U text 'Hello from VTD' | grep -qx 'Hello from VTD.'"

# ---- 7. cancel while recording ----
$U tap 'Clear text'; sleep 1
before=$(requests)
tapb; sleep 2; set -- $($U cancel); adb shell input tap "$1" "$2"; sleep 2
check "cancel sends nothing" test "$(requests)" -eq "$before"
check "cancel inserts nothing" sh -c "! $U text 'Hello from VTD' >/dev/null"

# ---- 8. keyboard closes mid-dictation: bubble stays, text still lands in the field ----
tapb; sleep 2; adb shell input keyevent BACK; sleep 1
shot 14-keyboard-closed-recording
check "bubble stays while recording without keyboard" $U bubble
tapb; sleep 3
check "inserted after keyboard closed" sh -c "$U text 'Hello from VTD' | grep -qx 'Hello from VTD.'"
sleep 1
check "bubble hides when idle without keyboard" sh -c "! $U bubble"

# ---- 9. drag to the left edge; remembered; drag onto ✕ hides it ----
search_field
set -- $($U bubble)
adb shell input swipe "$1" "$2" 150 "$(($2 - 300))" 600; sleep 1
shot 15-dragged-left
check "snapped to the left edge" sh -c "$U bubble | awk '{exit !(\$1 < 200)}'"
adb shell input keyevent BACK; sleep 1; $U tap '(?i)^search settings$'; sleep 2
check "left side remembered" sh -c "$U bubble | awk '{exit !(\$1 < 200)}'"
set -- $($U bubble)
adb shell input swipe "$1" "$2" 540 2190 900; sleep 1
check "dropping on ✕ hides the bubble" sh -c "! $U bubble"
adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 2
adb shell dumpsys input_method | grep -q 'mInputShown=true' && adb shell input keyevent BACK; sleep 1
$U tap 'Hello from VTD|Tap here, then tap the bubble'; sleep 2
shot 16-back-in-app
check "opening the app brings it back" $U bubble

# ---- 10. wrong token ----
search_field
adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 2
$U tap '••••'; sleep 1; adb shell input keyevent KEYCODE_MOVE_END; adb shell input text x
adb shell input keyevent BACK; sleep 1
search_field
tapb; sleep 3; shot 17-wrong-token-recording; tapb; sleep 2
shot 18-wrong-token
check "wrong token: nothing inserted" sh -c "! $U text 'Hello from VTD' >/dev/null"

echo "debug log:"; adb logcat -d -s vtdbg | sed 's/^/  /'
# ---- 11. optional long cases (E2E_LONG=1): silence, and the 10-minute cap ----
if [ -n "${E2E_LONG:-}" ]; then
  adb shell am start -n io.github.mq37.vtd/.Main >/dev/null; sleep 2
  $U tap '••••'; sleep 1; adb shell input keyevent KEYCODE_MOVE_END; adb shell input keyevent KEYCODE_DEL
  adb shell input keyevent BACK; sleep 1
  search_field
  mode empty
  tapb; sleep 2; tapb; sleep 2
  shot 19-nothing-heard
  mode ''
  check "silence inserts nothing" sh -c "! $U text 'Hello from VTD' >/dev/null"
  search_field
  before=$(requests)
  tapb; sleep 580; shot 20-cap-warning; sleep 35
  check "10-minute cap stops and transcribes on its own" sh -c "$U text 'Hello from VTD' | grep -q 'Hello from VTD. Hello from VTD.'"
  check "capped recording is exactly 600 s" sh -c "tail -n +$((before + 1)) /tmp/e2e-requests.log | awk '{s += \$1} END {exit !(s > 599.7 && s < 600.3)}'"
  check "haptics fired from the overlay" sh -c "adb shell dumpsys vibrator_manager | grep -q 'io.github.mq37.vtd'"
fi

echo "gateway log:"; sed 's/^/  /' /tmp/gw.log
echo "requests:"; sed 's/^/  /' /tmp/e2e-requests.log
echo "FAILURES: $fails"
exit "$fails"
