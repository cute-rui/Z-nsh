#!/usr/bin/env bash
# Instrumentation is separate from every app artifact, including the tested APK.
set -euo pipefail
fixture="$RUNNER_TEMP/gallery"
mkdir -p "$fixture/classes"
source_file="$PWD/apps/companion/android/tests/SeedGallery.java"
cd "$fixture"
sdk=$(find "$ANDROID_HOME/build-tools" -maxdepth 1 -type d -name '[0-9]*' | sort -V | tail -1)
jar=$(find "$ANDROID_HOME/platforms" -name android.jar | sort -V | tail -1)
cat >AndroidManifest.xml <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.znsh.galleryfixture">
  <uses-sdk android:minSdkVersion="26" android:targetSdkVersion="35"/>
  <application android:testOnly="true" android:allowBackup="false"/>
  <instrumentation android:name=".SeedGallery" android:targetPackage="com.example.cameracompanion"/>
</manifest>
XML
javac -classpath "$jar" -target 8 -source 8 -d classes "$source_file"
"$sdk/d8" --min-api 26 --lib "$jar" --output . classes/org/znsh/galleryfixture/*.class
"$sdk/aapt" package -I "$jar" -A "$RUNNER_TEMP/mobile-chart" -M AndroidManifest.xml -F base.apk
"$sdk/aapt" add base.apk classes.dex
"$sdk/zipalign" -f 4 base.apk fixture.apk
"$sdk/apksigner" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android fixture.apk
adb install -t fixture.apk
trap 'adb uninstall org.znsh.galleryfixture' EXIT
adb shell pm grant com.example.cameracompanion android.permission.POST_NOTIFICATIONS
adb shell am instrument -w org.znsh.galleryfixture/.SeedGallery | tee result.txt
grep -q 'seeded=999' result.txt
grep -q 'INSTRUMENTATION_CODE: -1' result.txt
