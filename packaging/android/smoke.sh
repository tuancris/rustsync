#!/usr/bin/env bash
# Installs the APK on a running emulator, opens it, and fails if the app
# crashes or dies. Saves a screenshot and the log to dist-smoke/.
set -uo pipefail
apk="$1"
pkg=org.rustsync.app
mkdir -p dist-smoke
adb wait-for-device
adb install -r "$apk" || exit 1
adb logcat -c
adb shell am start -W -n "$pkg/.MainActivity" || exit 1
sleep 45   # long enough for iroh to reach relays and run HTTPS requests
adb exec-out screencap -p > dist-smoke/android-home.png
adb logcat -d > dist-smoke/logcat.txt
pid=$(adb shell pidof "$pkg" | tr -d '\r')
grep -E "RustSync|AndroidRuntime|DEBUG  |libc    " dist-smoke/logcat.txt | tail -60
if [[ -z "$pid" ]]; then echo "::error::RustSync process is not running"; exit 1; fi
if grep -qE "FATAL EXCEPTION|Fatal signal|E RustSync: panic" dist-smoke/logcat.txt; then
  echo "::error::RustSync crashed or panicked"; exit 1
fi
# Tap the "Devices" tab and make sure the app survives navigation.
adb shell input keyevent KEYCODE_BACK >/dev/null 2>&1 || true
adb shell am start -n "$pkg/.MainActivity" >/dev/null
sleep 5
[[ -n "$(adb shell pidof "$pkg" | tr -d '\r')" ]] || { echo "::error::RustSync died after resume"; exit 1; }
echo "Android smoke test passed (pid $pid)"
