#!/bin/sh
# Runs tools/e2e.sh against a fresh headless emulator in rootless Podman (needs /dev/kvm).
#   tools/emulator-test.sh [36|37]    screenshots land in $OUT/shots
# Build the APK first (./build.sh); the emulator images come from the Containerfile (emu / emu37 targets).
set -eu
API=${1:-36}
HERE=$(cd "$(dirname "$0")/.." && pwd)
OUT=${OUT:-/dev/shm/vtd-android-$(id -u)}
IMAGE=localhost/vtd-android-emu:1
[ "$API" = 37 ] && IMAGE=localhost/vtd-android-emu37:1
NAME=vtd-e2e-$API
mkdir -p "$OUT/shots"
podman rm -f "$NAME" >/dev/null 2>&1 || true
podman run -d --name "$NAME" --network=none --device /dev/kvm --cap-drop=ALL --security-opt=no-new-privileges \
  --read-only --tmpfs /tmp:rw,size=12g,exec --memory=8g --pids-limit=4096 \
  -e HOME=/tmp/home -e ANDROID_AVD_HOME=/tmp/avd -e ANDROID_USER_HOME=/tmp/home/.android \
  -v "$OUT":/apk:ro,Z -v "$HERE/../remote":/remote:ro,Z -v "$HERE/tools":/tools:ro,Z \
  "$IMAGE" sleep infinity >/dev/null
status=0
podman exec -e E2E_LONG="${E2E_LONG:-}" "$NAME" sh /tools/e2e.sh "$API" || status=$?
podman cp "$NAME:/tmp/shots/." "$OUT/shots/"
[ -n "${KEEP:-}" ] || podman rm -f "$NAME" >/dev/null
exit "$status"
