"""Package the companion's Java bridge with the installed Android SDK."""
import os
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
    subprocess.run(["javac", "-encoding", "UTF-8", "-source", "8", "-target", "8",
                    "-classpath", android, "-d", out, *sorted(here.glob("src/*.java"))], check=True)
    with ZipFile(out / "classes.jar", "w") as jar:
        for path in sorted(out.rglob("*.class")):
            jar.write(path, path.relative_to(out))
    with ZipFile(here / "radio.aar", "w") as aar:
        aar.write(here / "AndroidManifest.xml", "AndroidManifest.xml")
        aar.write(out / "classes.jar", "classes.jar")
