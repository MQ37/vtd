# VTD for Android

A floating dictation bubble for Android. It appears while the keyboard is open in any app; tap it to record, tap again to stop, and the transcript is inserted into the focused text field. Speech is transcribed by your own VTD Qwen server through the [HTTP gateway](../remote/http/README.md) over Tailscale. No accounts, no cloud, no audio on disk.


## What the research says

Wispr Flow documents its Android bubble in the most detail, so it is the main reference; Aqua, Typeless, Willow and Gboard fill gaps. Forum or review claims are marked as such.

**When the bubble shows.** Wispr shows it only when a text field has focus and the keyboard is open: "The bubble appears as the keyboard opens and hides as it starts closing", and it stays while a dictation is running ([Wispr troubleshooting][w-trouble], [Wispr hands-free][w-hands]). It is hidden in password, numeric and phone fields ([w-trouble]).

**Size and position.** 56 dp at full size; drag "releasing snaps it to the nearest left or right edge"; default "the right edge, 35% down the screen" ([Wispr size][w-size]). Users complain that it covers content and goes under the keyboard ([Reddit][r-under], [Reddit][r-space]) and that it "doesn't stay in one spot" ([review][pa]). Aqua and FlowLite hide the bubble for ten minutes when it is dragged down ([Aqua][aqua], [FlowLite][flowlite]); shake-to-restore annoys people ([Reddit][r-space]).

**Interaction.** Every app uses tap to start and tap (or ✓) to finish ([Typeless][typeless], [Aqua][aqua]). Wispr has an ✕ that discards during recording and processing, ignores a second tap within 500 ms, and at its length cap "stops and transcribes rather than discarding the audio" ([w-hands], [w-size]). Typeless users complain there is no cancel ([hex]).

**States.** Wispr: ready, recording (✓ and ✕), processing (✕ only), "taking longer than usual", grey when offline, error with Retry/Copy ([w-hands], [Wispr messaging][w-msg]). "Sorry, couldn't hear you" when nothing was said ([Wispr setup][w-setup]). Willow pauses music while dictating ([Willow][willow]). Reviews report lost dictations stuck on "transcribing" with no retry and a dropped first second of speech ([review][pa]).

**Insertion.** Products insert through an accessibility service plus an overlay, not a keyboard (IME), which keeps Gboard ([Wispr Play listing][w-play], [Willow][willow]). Wispr adds text at the end when it cannot find the cursor and refuses to insert into an app other than the one dictation started in; when insertion fails it copies to the clipboard and says so ([w-msg], [w-setup]). Willow reads the field to get spacing right ([willow]).

**Onboarding.** Wispr and Aqua: microphone, overlay, accessibility (with an explanation that it only reads the screen), then a practice text box ([w-setup], [Aqua guide][aqua-guide]). Sideloaded apps hit Android's *restricted settings*: the accessibility switch is greyed out until App info → ⋮ → **Allow restricted settings**, which appears only after trying once ([Google help][g-restricted], [Kvaesitso docs][kvae]). `adb install` is not restricted ([cryptax][cryptax]).

**Platform mechanics** (Android developer docs and AOSP):

- An accessibility service can add a `TYPE_ACCESSIBILITY_OVERLAY` window with **no "display over other apps" permission**; it is layered above the keyboard and is a trusted window for touches ([LayoutParams][lp], [AOSP PhoneWindowManager][aosp-pwm], [AOSP layers][aosp-wmp]). `TYPE_APPLICATION_OVERLAY`, which needs that permission, sits *below* the keyboard ([lp]).
- `FLAG_NOT_FOCUSABLE` keeps the caret in the app's field ([dev.to report][devto]).
- Keyboard visibility: an `AccessibilityWindowInfo.TYPE_INPUT_METHOD` window in `getWindows()`, which needs `canRetrieveWindowContent` and `flagRetrieveInteractiveWindows` ([AccessibilityService][as], [AccessibilityWindowInfo][awi]).
- `ACTION_SET_TEXT` replaces the whole field and works in Views, Chrome and Compose; splice at `getTextSelectionStart/End`, treat `isShowingHintText()` as empty, then `ACTION_SET_SELECTION` ([AccessibilityNodeInfo][ani], [Chromium][chromium], [Compose][compose]). Clipboard + `ACTION_PASTE` is the fallback; `EXTRA_IS_SENSITIVE` hides the preview ([clipboard][clip]).
- Microphone: the system binds accessibility services with `BIND_INCLUDE_CAPABILITIES` and `BIND_ALLOW_BACKGROUND_ACTIVITY_STARTS` ([AOSP][aosp-asc]); background capture by an ordinary app is silenced, detectable with `isClientSilenced()` ([sharing audio input][audio]). Microphone foreground services cannot normally start from the background ([FGS restrictions][fgs]). To be confirmed on a device.
- `View.performHapticFeedback` needs no `VIBRATE` permission ([haptics][haptics]).
- Network Security Config cannot express `100.64.0.0/10` ([security config][nsc]); MagicDNS `*.ts.net` names have an open Android 17 resolution bug, so a `100.x` address is the safer URL ([tailscale#21375][ts-bug]).

## Design decisions

**Accessibility service + accessibility overlay, no IME.** The bubble is a `TYPE_ACCESSIBILITY_OVERLAY` window owned by the accessibility service. Permissions: microphone (runtime), the accessibility service switch, and the install-time `INTERNET` and `ACCESS_NETWORK_STATE` (to say "Tailscale is off" instead of a generic network error). No overlay permission, no notification permission, no battery exemption and no foreground service: the emulator tests show capture from the accessibility service is not silenced while another app is in front, on Android 16 and 17. An IME would work in fields that block accessibility (some banking apps), but means switching away from Gboard for every dictation; that is a worse everyday trade.

**Bubble behaviour.**
- Visible whenever a keyboard window is open and the phone is unlocked, in any field the keyboard types into: text, password, number, terminal and custom editors. Stays visible while recording or transcribing even if the keyboard closes.
- 52 dp circle, snaps to the left or right edge, remembers side and height *relative to the keyboard top*, never covers the keyboard. Default: right edge, clear of a chat app's input row.
- Drag to the ✕ target at the bottom centre to hide it for 10 minutes; opening the app brings it back.
- Tap: record. Tap again: stop and insert. ✕ (placed away from the bubble) discards while recording or transcribing. Taps within 400 ms of a state change are ignored.
- Recording: red bubble with a live level ring and a `0:07` timer that starts only when the microphone delivers audio; music pauses (transient audio focus). Cap 10:00 (the gateway's limit) with a haptic warning at 9:30; at the cap it stops and transcribes.
- Transcribing: spinner, ✕ only. Inserted: green ✓ for 0.7 s. Error: amber bubble with a one-line label: *Tailscale is off*, *Can't reach server*, *Wrong token*, *Server busy*, *Speech server down*, *Took too long*, *Nothing heard*, *Microphone blocked*, *Set up VTD first*. For network/server errors the audio stays in memory and tapping the bubble retries; ✕ discards.
- Haptics on start, stop, insert and error.

**Insertion.** Into the field that had focus when recording started, at the cursor (or at the end), adding a space when the text before it does not end in whitespace. If that field is gone, insert into the current focused field only if it is in the same app; otherwise copy to the clipboard (marked sensitive) and say *Copied*. In order:
1. `ACTION_SET_TEXT` for ordinary text fields whose text is readable.
2. Otherwise the text is typed through the keyboard's own input connection (`flagInputMethodEditor`, Android 13+), as a keyboard would. This covers password and number fields, terminals and editors that expose no editable accessibility node. Where the field shows its text, VTD checks it landed; a field that rejects it (letters in a digits-only field) falls through.
3. Clipboard + `ACTION_PASTE`.
4. Clipboard only, with *Copied*.

**Settings screen.** Setup checklist (microphone, bubble switch, server; the server is tested whenever the app opens), URL, token, *Test*, and a *Try it* field. The restricted-settings steps appear only when Android reports the app was installed from a file. Plain `http://` is allowed only to `100.64.0.0/10`, `fd7a:115c:a1e0::/48` or `*.ts.net` (resolved addresses checked); anything else must be `https://`. Redirects are not followed. The token is stored in app-private storage and excluded from backups.

**Small APK.** Plain Java, platform APIs only (no AndroidX, Kotlin or Compose), UI built in code, vector icon, R8 shrinking and obfuscation, built with `aapt2`/`javac`/R8/`apksigner` directly (no Gradle). minSdk 34 (Android 14), targetSdk 36.

**Gateway.** See [remote/http](../remote/http/README.md): Tailscale-only listener, bearer token, one decode at a time shared with the SSH gateway, glossary and retry reused from `server.py`.

## Install on the phone

1. Copy `vtd.apk` to the phone and open it from Files. Allow Files to install apps if asked, then tap **Install**. (Over USB, `adb install vtd.apk` works too and skips step 3's restriction.)
2. Open **VTD**. Under *Setup*, tap **Allow** next to Microphone and choose **While using the app**.
3. Tap **Turn on** next to Dictation bubble. In Accessibility, open **VTD dictation bubble**, switch it on and confirm. If the switch is greyed out (*Restricted setting*), tap it once, go back to VTD, tap **App info**, then **⋮** (top right) → **Allow restricted settings**, confirm with your PIN, and try the switch again.
4. Under *Server*, enter `http://SERVER_TAIL_IP:8765` (the speech server's Tailscale address) and the gateway token. The Server row should say **Connected**.
   For `https://` behind a private CA (for example a reverse proxy with its own certificate), first install the CA certificate on the phone: copy its `.crt` file over, then *Settings > Security & privacy > More security settings > Encryption & credentials > Install a certificate > CA certificate*. The app trusts user-installed CAs; enter `https://NAME` instead.
5. Tap the *Try it* field, tap the bubble, speak, tap it again.

Android may show a notification a day later asking whether VTD should keep accessibility access; keep it on.

## Using it

- The bubble appears on the right whenever the keyboard is open, in any field. Tap to record (it turns red, shows a timer and a level ring, and music pauses); tap again to insert. ✕ next to the timer discards.
- If something goes wrong the bubble turns amber with the reason. For network and server problems the recording is kept: tap the bubble to send it again.
- Drag the bubble anywhere along either edge; it remembers the side and its height above the keyboard. Drop it on the ✕ at the bottom to hide it for 10 minutes; opening VTD brings it back.
- Recording stops by itself at 10:00 (the gateway's limit) and is transcribed; at 9:30 it vibrates and turns orange.

## Build and test

Everything runs in rootless Podman; nothing Android-related is installed on the host.

```sh
./build.sh                    # APK at /dev/shm/vtd-android-$UID/vtd.apk (OUT=... to change)
tools/emulator-test.sh 36     # Android 16 emulator, needs /dev/kvm
tools/emulator-test.sh 37     # Android 17
E2E_LONG=1 tools/emulator-test.sh 36   # adds silence and the 10-minute cap (about 11 more minutes)
```

`build.sh` builds the image from `Containerfile` on first use (pinned JDK base image and command-line tools checksum; SDK packages are checked by `sdkmanager`). The debug signing key is created once in `$VTD_ANDROID_KEYS` (default `~/.local/share/vtd-android/keys`); keep it, or Android will refuse to update the app over an older install.

The emulator test boots a fresh headless emulator with no network, runs the real gateway (`remote/http/gateway.txt`) in front of a fake Qwen socket in the same container, and makes a Tailscale address inside Android reach it. It drives the app through `adb` and checks what lands in the text fields and what reached the server:

| Case | Checked |
| --- | --- |
| Onboarding | microphone prompt, accessibility on, URL and token typed, *Connected* |
| Dictation | into VTD's own field, and into another app (Settings search) at the cursor with a space added |
| Microphone | not silenced while another app is in front, without a foreground service |
| Fields | shows in a password field and types into it through the keyboard's input connection; stays while recording after the keyboard closes and still inserts there |
| Errors | speech server down, server busy (another decode holds the lock), Tailscale path gone, wrong token: nothing inserted, one tap retries the kept recording and inserts it once |
| Cancel | ✕ sends nothing and inserts nothing |
| Bubble | drag to the left edge is remembered; drop on ✕ hides it; opening the app brings it back |
| Long (`E2E_LONG=1`) | silence inserts nothing; the 10-minute cap sends exactly 600 s and inserts; overlay haptics reach the vibrator |

Screenshots land in `$OUT/shots`.

## Results

Built and tested 2026-12-18 in rootless Podman; typing into any field re-tested 2026-12-19:

| | |
| --- | --- |
| APK | **33,276 bytes** (32.5 KiB), debug-signed (APK signature v2/v3); `classes.dex` 42 KB before compression |
| SDK levels | minSdk 34 (Android 14), targetSdk 36, compiled against Android 16 |
| Permissions | `RECORD_AUDIO`, `INTERNET`, `ACCESS_NETWORK_STATE`, plus the accessibility switch |
| Android 16 emulator | 25/25 checks (the 3 long cases passed on 2026-12-18 and were not re-run) |
| Android 17 emulator | 25/25 checks |
| Gateway unit tests | 14/14 (`remote/http/test_gateway.py`) |

The microphone check matters most: on both versions, capture from the accessibility service was not silenced while Settings was in front, so no foreground service, notification or overlay permission is needed.

## Not verified

- A real phone: microphone quality, haptics feel, Gboard on hardware, and the restricted-settings flow after a Files install (the emulator installs over `adb`, which Android does not restrict).
- Real Tailscale on Android (the test uses NAT to a `100.x` address; the app's "Tailscale is off" hint looks for any VPN network).
- Apps with unusual text fields beyond the emulator's password field: terminals and custom editors should take the typed path, but some apps (banking, some chat apps) block accessibility input altogether; then the text ends up on the clipboard.
- Advanced Protection mode: Android 17 revokes accessibility access from apps that are not accessibility tools, so VTD will not work with it on.

[w-trouble]: https://docs.wisprflow.ai/articles/5002934560-Troubleshooting-the-Flow-Bar-(Desktop)-and-Flow-Bubble-(Android)
[w-hands]: https://docs.wisprflow.ai/articles/6391241694-use-flow-hands-free
[w-size]: https://docs.wisprflow.ai/articles/2807859589-Customize-Flow-Bubble-Size-and-Shrink-Behavior-on-Android
[w-msg]: https://docs.wisprflow.ai/articles/2354103297-reliable-text-insertion-in-messaging-apps-on-android-whatsapp-telegram-messenger-signal-slack
[w-setup]: https://docs.wisprflow.ai/articles/8858845757-setup-wispr-flow-on-android-android-settings
[w-play]: https://play.google.com/store/apps/details?id=com.wispr.flowapp
[r-under]: https://www.reddit.com/r/WisprFlow/comments/1ygj5wp
[r-space]: https://www.reddit.com/r/WisprFlow/comments/1rqsge2
[pa]: https://productivity-apps.com/apps/wispr-flow
[aqua]: https://aquavoice.com/blog/aqua-voice-for-android
[aqua-guide]: https://aquavoice.com/guide/getting-started-android
[flowlite]: https://github.com/mchristo839/flowlite
[typeless]: https://www.typeless.com/help/release-notes/android/dictate-with-typeless-bubble
[willow]: https://play.google.com/store/apps/details?id=com.willowvoice.android
[hex]: https://github.com/anomalyco/hex/issues/2730
[g-restricted]: https://support.google.com/android/answer/12623953
[kvae]: https://kvaesitso.mm20.de/docs/user-guide/troubleshooting/restricted-settings
[cryptax]: https://cryptax.medium.com/testing-restricted-settings-of-android-13-on-an-emulator-72692da7bca4
[lp]: https://developer.android.com/reference/android/view/WindowManager.LayoutParams#TYPE_ACCESSIBILITY_OVERLAY
[aosp-pwm]: https://raw.githubusercontent.com/aosp-mirror/platform_frameworks_base/main/services/core/java/com/android/server/policy/PhoneWindowManager.java
[aosp-wmp]: https://raw.githubusercontent.com/aosp-mirror/platform_frameworks_base/main/services/core/java/com/android/server/policy/WindowManagerPolicy.java
[aosp-asc]: https://raw.githubusercontent.com/aosp-mirror/platform_frameworks_base/main/services/accessibility/java/com/android/server/accessibility/AccessibilityServiceConnection.java
[devto]: https://dev.to/pastdaking/how-i-built-a-floating-dictation-orb-on-android-and-why-the-accessibility-service-is-the-whole-app-1gbd
[as]: https://developer.android.com/reference/android/accessibilityservice/AccessibilityService#getWindows()
[awi]: https://developer.android.com/reference/android/view/accessibility/AccessibilityWindowInfo
[ani]: https://developer.android.com/reference/android/view/accessibility/AccessibilityNodeInfo#ACTION_SET_TEXT
[chromium]: https://raw.githubusercontent.com/chromium/chromium/main/content/public/android/java/src/org/chromium/content/browser/accessibility/WebContentsAccessibilityImpl.java
[compose]: https://raw.githubusercontent.com/androidx/androidx/androidx-main/compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/platform/AndroidComposeViewAccessibilityDelegateCompat.android.kt
[clip]: https://developer.android.com/privacy-and-security/risks/secure-clipboard-handling
[audio]: https://developer.android.com/media/platform/sharing-audio-input
[fgs]: https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start
[haptics]: https://developer.android.com/develop/ui/views/haptics/haptic-feedback
[nsc]: https://developer.android.com/privacy-and-security/security-config
[ts-bug]: https://github.com/tailscale/tailscale/issues/21375
