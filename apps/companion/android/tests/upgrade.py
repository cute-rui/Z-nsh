"""Build a successive CI package and reconstruct it with the release client."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

root = Path(os.environ["RUNNER_TEMP"])
app = Path("apps/companion")
config = app / "nsh.json"
original = config.read_bytes()
settings = json.loads(original)
settings["build"] += 1
updated, edits = re.subn(rb'("build"\s*:\s*)\d+',
                         lambda m: m[1] + str(settings["build"]).encode(), original)
assert edits == 1
try:
    config.write_bytes(updated)
    subprocess.run(["nsh", "package", "App.tsx", "--target", "android", "--abi", "x86_64"],
                   cwd=app, check=True)
    candidate, = (app / ".nsh/out").glob("*.apk")
    shutil.copyfile(candidate, root / "next.apk")
finally:
    config.write_bytes(original)

analyzer = Path(os.environ["ANDROID_HOME"]) / "cmdline-tools/latest/bin/apkanalyzer"
for name, expected in [("companion.apk", settings["build"]-1), ("next.apk", settings["build"])]:
    build = subprocess.check_output([analyzer, "manifest", "version-code", root / name], text=True)
    assert int(build) == expected, (name, build, expected)

entry = dict(platform="android", product=settings["id"], build=settings["build"],
             version=settings["version"], notes="PR runner build-number change",
             url="https://example.org/app.apk", file="next.apk", base="companion.apk")
entries = root / "upgrade-entries.json"
manifest = root / "upgrade-signed.json"
entries.write_text(json.dumps([entry]))
with tempfile.TemporaryDirectory(dir=root) as temp:
    private = Path(temp) / "release.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", private], check=True)
    public = subprocess.check_output(["/usr/bin/python3", "tools/sign-release.py", entries,
                                      "--key", private, "--output", manifest], text=True).strip()

subprocess.run(["cargo", "test", "--locked", "-p", "nx-sync", "--lib",
                "stage_signed_companion_upgrade", "--", "--ignored", "--nocapture"],
               env=dict(os.environ, NX_RELEASE_KEY=public, NX_RELEASE_MANIFEST=str(manifest),
                        CARGO_PROFILE_TEST_DEBUG="0", CARGO_INCREMENTAL="0"), check=True)
shutil.copyfile(root / "android-upgrade.json", "android-upgrade.json")

