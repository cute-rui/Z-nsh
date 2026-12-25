#!/usr/bin/env bash
# Instrumentation is separate from every app artifact, including the tested APK.
set -euo pipefail
fixture="$RUNNER_TEMP/gallery"
mkdir -p "$fixture/classes"
source_file="$PWD/apps/companion/android/tests/SeedGallery.java"
cd "$fixture"
sdk=$(find "$ANDROID_HOME/build-tools" -maxdepth 1 -type d -name '[0-9]*' | sort -V | tail -1)
jar=$(find "$ANDROID_HOME/platforms" -name android.jar | sort -V | tail -1)
# Each sample is a manifest-only update candidate. Never install these packages.
build=$("$ANDROID_HOME/cmdline-tools/latest/bin/apkanalyzer" manifest version-code "$RUNNER_TEMP/companion.apk")
mkdir -p candidates
cp "$RUNNER_TEMP/mobile-chart/chart.dng" candidates/
keytool -genkeypair -keystore other.jks -storepass android -keypass android \
    -alias unrelated -keyalg RSA -dname "CN=Unrelated test identity" -validity 2
make_candidate() {
    local name=$1 package=$2 version=$3 store=$4
    cat >AndroidManifest.xml <<XML
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="$package" android:versionCode="$version">
  <uses-sdk android:minSdkVersion="26" android:targetSdkVersion="35"/>
  <application android:hasCode="false" android:allowBackup="false"/>
</manifest>
XML
    "$sdk/aapt" package -I "$jar" -M AndroidManifest.xml -F "$name.apk"
    "$sdk/zipalign" -f 4 "$name.apk" "candidates/$name.apk"
    "$sdk/apksigner" sign --ks "$store" --ks-pass pass:android --v4-signing-enabled false "candidates/$name.apk"
}
package=com.example.cameracompanion
signer="$HOME/.android/debug.keystore"
make_candidate newer "$package" "$((build+1))" "$signer"
make_candidate same "$package" "$build" "$signer"
make_candidate other "$package" "$((build+1))" other.jks
make_candidate unrelated org.znsh.unrelated "$((build+1))" "$signer"
cat >AndroidManifest.xml <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.znsh.galleryfixture">
  <uses-sdk android:minSdkVersion="26" android:targetSdkVersion="35"/>
  <application android:testOnly="true" android:allowBackup="false"/>
  <instrumentation android:name=".SeedGallery" android:targetPackage="com.example.cameracompanion"/>
</manifest>
XML
javac -classpath "$jar" -target 8 -source 8 -d classes "$source_file"
"$sdk/d8" --min-api 26 --lib "$jar" --output . classes/org/znsh/galleryfixture/*.class
"$sdk/aapt" package -I "$jar" -A candidates -M AndroidManifest.xml -F base.apk
"$sdk/aapt" add base.apk classes.dex
"$sdk/zipalign" -f 4 base.apk fixture.apk
"$sdk/apksigner" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android fixture.apk
adb install -t fixture.apk
trap 'adb uninstall org.znsh.galleryfixture' EXIT
adb shell pm grant com.example.cameracompanion android.permission.POST_NOTIFICATIONS
adb shell am instrument -w org.znsh.galleryfixture/.SeedGallery | tee result.txt
grep -q 'updateCandidates=6' result.txt
grep -q 'seeded=999' result.txt
grep -q 'INSTRUMENTATION_CODE: -1' result.txt
