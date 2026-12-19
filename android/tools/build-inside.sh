#!/bin/sh
# Runs inside localhost/vtd-android-build: /src (read-only sources), /keys (signing key), /out.
set -eu
SDK=/opt/android
BT=$SDK/build-tools/36.1.0
JAR=$SDK/platforms/android-36/android.jar
W=$(mktemp -d)

aapt2 compile --dir /src/res -o "$W/res.zip"
aapt2 link -o "$W/linked.apk" -I "$JAR" --manifest /src/AndroidManifest.xml --proguard "$W/aapt.pro" \
  --no-auto-version "$W/res.zip"
aapt2 optimize --collapse-resource-names --shorten-resource-paths -o "$W/res.apk" "$W/linked.apk"

mkdir "$W/classes" "$W/dex"
# shellcheck disable=SC2046
javac -nowarn -Xlint:-options --release 11 -classpath "$JAR" -d "$W/classes" $(find /src/src -name '*.java')
(cd "$W/classes" && zip -qr "$W/classes.jar" .)
java -cp "$BT/lib/d8.jar" com.android.tools.r8.R8 --release --min-api 34 --lib "$JAR" \
  --pg-conf /src/proguard.pro --pg-conf "$W/aapt.pro" --pg-map-output /out/mapping.txt \
  --output "$W/dex" "$W/classes.jar"

cp "$W/res.apk" "$W/unsigned.apk"
(cd "$W/dex" && zip -q -9 "$W/unsigned.apk" classes.dex)
zipalign -P 16 -f 4 "$W/unsigned.apk" "$W/aligned.apk"

if [ ! -f /keys/debug.p12 ]; then
  keytool -genkeypair -keystore /keys/debug.p12 -storetype PKCS12 -storepass android -alias vtd \
    -keyalg EC -groupname secp256r1 -dname 'CN=VTD debug' -validity 10000 2>/dev/null
fi
apksigner sign --ks /keys/debug.p12 --ks-pass pass:android --ks-key-alias vtd --v1-signing-enabled false \
  --out /out/vtd.apk "$W/aligned.apk"
apksigner verify --print-certs /out/vtd.apk | sed -n '1,3p'
rm -f /out/vtd.apk.idsig
ls -l /out/vtd.apk
