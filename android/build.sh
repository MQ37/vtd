#!/bin/sh
# Builds the APK in rootless Podman; nothing Android-related is installed on the host.
#   ./build.sh            -> $OUT/vtd.apk (OUT defaults to /dev/shm/vtd-android-$UID)
# The debug signing key lives in $VTD_ANDROID_KEYS (kept so updates install over the old app).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-/dev/shm/vtd-android-$(id -u)}
KEYS=${VTD_ANDROID_KEYS:-$HOME/.local/share/vtd-android/keys}
IMAGE=localhost/vtd-android-build:1
mkdir -p "$OUT" "$KEYS"
chmod 700 "$KEYS"
podman image exists "$IMAGE" || podman build --target build -t "$IMAGE" -f "$HERE/Containerfile" "$HERE"
podman run --rm --network=none --read-only --cap-drop=ALL --security-opt=no-new-privileges \
  -e HOME=/tmp --tmpfs /tmp:rw,size=512m --memory=3g --pids-limit=512 \
  -v "$HERE":/src:ro,Z -v "$KEYS":/keys:rw,Z -v "$OUT":/out:rw,Z \
  "$IMAGE" sh /src/tools/build-inside.sh
