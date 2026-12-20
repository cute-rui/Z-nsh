#!/usr/bin/env bash
set -euo pipefail
pkg=com.example.cameracompanion
adb install -r "$RUNNER_TEMP/companion.apk"
adb logcat -c
trap 'adb logcat -b crash -d > android-crash.txt; adb exec-out screencap -p > android-home.png' EXIT
adb shell monkey -p "$pkg" -c android.intent.category.LAUNCHER 1
for attempt in {1..20}; do
    sleep 1
    adb shell pidof "$pkg" || continue
    adb shell uiautomator dump /sdcard/znsh.xml || continue
    adb exec-out cat /sdcard/znsh.xml > "$RUNNER_TEMP/home.xml"
    if grep -q 'Saved cameras\|Connect over Wi-Fi\|Camera companion' "$RUNNER_TEMP/home.xml"; then
        sleep 2
        adb shell pidof "$pkg"
        adb exec-out screencap -p > android-home.png
        python3 apps/companion/android/accessibility.py "$RUNNER_TEMP/home.xml"
        adb shell pidof "$pkg"
        adb logcat -b crash -d > android-crash.txt
        trap - EXIT
        exit 0
    fi
done
adb logcat -d -t 100
exit 1
