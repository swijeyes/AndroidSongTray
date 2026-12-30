#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the release APK and installs it on the phone connected over USB
# (or wireless) debugging, then grants the permissions it needs.
set -e
cd "$(dirname "$0")/.."
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}"
ADB="${ADB:-adb}"

# The first device that isn't an emulator.
SERIAL=$("$ADB" devices | awk 'NR>1 && $2=="device" && $1 !~ /^emulator-/ {print $1; exit}')
if [ -z "$SERIAL" ]; then
  echo "No phone found. Turn on USB debugging (Settings → System → Developer options) and accept the prompt on the phone." >&2
  "$ADB" devices -l >&2
  exit 1
fi
echo "Installing on $SERIAL ($("$ADB" -s "$SERIAL" shell getprop ro.product.model | tr -d '\r'))"

./gradlew :app:assembleRelease --console=plain -q
"$ADB" -s "$SERIAL" install -r app/build/outputs/apk/release/app-release.apk
"$ADB" -s "$SERIAL" shell appops set app.xtunes.android MANAGE_EXTERNAL_STORAGE allow
"$ADB" -s "$SERIAL" shell pm grant app.xtunes.android android.permission.READ_MEDIA_AUDIO || true
"$ADB" -s "$SERIAL" shell pm grant app.xtunes.android android.permission.POST_NOTIFICATIONS || true
"$ADB" -s "$SERIAL" shell am start -n app.xtunes.android/.ui.MainActivity >/dev/null
echo "Installed and started SongTray."
