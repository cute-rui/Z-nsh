"""Package the companion's Java bridge with the installed Android SDK."""
import os
import time
from shutil import which
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZipFile

here = Path(__file__).resolve().parent
sdk = Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ["ANDROID_HOME"])
platforms = [jar for jar in sdk.glob("platforms/android-*/android.jar")
             if jar.parent.name[8:].isdigit() and int(jar.parent.name[8:]) >= 35]
if not platforms:
    raise SystemExit("Install Android SDK platform 35 or newer")
android = max(platforms, key=lambda jar: int(jar.parent.name[8:]))
with tempfile.TemporaryDirectory() as temp:
    out = Path(temp)
    # Resolve AndroidX separately from the compiler. Never ship annotation
    # processors, their native sqlite driver, or build-host dependencies.
    def dependencies(scope):
        directory = out / scope
        command = [which("mvn") or "mvn", "-B", "-q", "-f", here / "room-pom.xml",
                   "org.apache.maven.plugins:maven-dependency-plugin:3.8.1:copy-dependencies",
                   "-DincludeScope=" + scope, "-DoutputDirectory=" + str(directory)]
        for attempt, delay in enumerate([0, 15, 45, 90]):
            if delay:
                time.sleep(delay)
            result = subprocess.run(command + (["-U"] if attempt else []), text=True,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if not result.returncode:
                break
            print(result.stdout, flush=True)
            if delay == 90 or not any(reason in result.stdout for reason in
                                      ["429", "502", "503", "504", "timed out", "Connection reset"]):
                result.check_returncode()
        for aar in directory.glob("*.aar"):
            with ZipFile(aar) as archive:
                aar.with_suffix(".jar").write_bytes(archive.read("classes.jar"))
        return sorted(directory.glob("*.jar"))

    classes = out / "classes"
    classes.mkdir()
    runtime = dependencies("runtime")
    processor = dependencies("test")
    subprocess.run(["javac", "-encoding", "UTF-8", "-source", "8", "-target", "8",
                    "-classpath", os.pathsep.join(map(str, [android, *runtime])),
                    "-processorpath", os.pathsep.join(map(str, processor)),
                    "-processor", "androidx.room.RoomProcessor", "-Aroom.schemaLocation="+str(out / "schema"),
                    "-d", classes, *sorted(here.glob("src/*.java"))], check=True)
    with ZipFile(out / "classes.jar", "w") as jar:
        for path in sorted(classes.rglob("*.class")):
            jar.write(path, path.relative_to(classes))
        for library in runtime:
            with ZipFile(library) as archive:
                for entry in archive.namelist():
                    if entry.endswith(".class") and not entry.startswith("META-INF/") and entry != "module-info.class":
                        jar.writestr(entry, archive.read(entry))
                    elif entry.startswith("META-INF/") and ("LICENSE" in entry or "NOTICE" in entry):
                        jar.writestr("META-INF/" + library.stem + "/" + entry[9:], archive.read(entry))
    with ZipFile(here / "radio.aar", "w") as aar:
        manifest = (here / "AndroidManifest.xml").read_text()
        if os.environ.get("ZNSH_ANDROID_SIDELOAD") == "1":
            if not all(os.environ.get(name) for name in ["ZNSH_UPDATE_PUBLIC_KEY", "ZNSH_UPDATE_FEED"]):
                raise SystemExit("Configure the signed update feed before enabling APK installation")
            manifest = manifest.replace("<application>", (
                '<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES"/>'
                '<application><activity android:name="org.znsh.radio.ReleaseInstaller" '
                'android:exported="false" android:theme="@android:style/Theme.Translucent.NoTitleBar"/>'
            ))
        aar.writestr("AndroidManifest.xml", manifest)
        aar.write(out / "classes.jar", "classes.jar")
