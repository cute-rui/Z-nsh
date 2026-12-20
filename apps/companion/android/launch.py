"""Record the OS-reported launch state and latency on this emulator."""
import json
import os
from pathlib import Path
import subprocess
import time
import xml.etree.ElementTree as ET

root = Path(os.environ["RUNNER_TEMP"])
manifest = ET.parse(root / "manifest.xml").getroot()
pkg = manifest.get("package")
ns = "{http://schemas.android.com/apk/res/android}"
activity, = [a.get(ns+"name") for a in manifest.findall("application/activity")
             if a.get(ns+"exported") == "true"]


def adb(*args):
    return subprocess.check_output(["adb", "shell", *args], text=True)


def launch():
    output = adb("am", "start", "-W", "-a", "android.intent.action.MAIN", "-c",
                 "android.intent.category.LAUNCHER", "-f", "0x10200000", "-n", pkg+"/"+activity)
    fields = dict(line.split(": ", 1) for line in output.splitlines() if ": " in line)
    assert fields["Status"] == "ok", output
    return {k: fields[k] for k in ("Status", "LaunchState", "TotalTime", "WaitTime") if k in fields}


adb("am", "force-stop", pkg)
cold = launch()
time.sleep(3)
adb("input", "keyevent", "KEYCODE_HOME")
time.sleep(1)
resume = launch()
report = dict(first=cold, resume=resume, device="Android 15 x86_64 emulator")
print(json.dumps(report))
Path("android-startup.json").write_text(json.dumps(report, indent=2))
