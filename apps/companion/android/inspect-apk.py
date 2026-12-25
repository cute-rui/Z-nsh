"""CI checks for the final merged APK manifest, including AAR components."""
import os
import re
import sys
from pathlib import Path
import xml.etree.ElementTree as ET

root = Path(os.environ["RUNNER_TEMP"])
package_type = sys.argv[1]
manifest = ET.parse(root / "manifest.xml").getroot()
android = "{http://schemas.android.com/apk/res/android}"
application = manifest.find("application")
assert application.get(android+"allowBackup") == "false"
activities = {node.get(android+"name"):node for node in application.findall("activity")}
assert "org.znsh.radio.ReleaseInstaller" not in activities
for internal in ["CodeReader", "KeepMedia", "OpenTransfers", "SaveReport", "MemoCapture",
                 "RequestAccess", "ImportMedia"]:
    assert activities["org.znsh.radio."+internal].get(android+"exported")=="false", internal
for element, name in [("receiver", "UsbHost"), ("service", "Transfers"), ("service", "IntervalShooting")]:
    target = next(n for n in application.findall(element) if n.get(android+"name") == "org.znsh.radio." + name)
    assert target.get(android+"exported") == "false", name
    if element == "service":
        kind = target.get(android+"foregroundServiceType", "0")
        # apkanalyzer may emit the symbolic name or its integer value.
        label, flag = ("dataSync", 1) if name == "Transfers" else ("connectedDevice", 0x10)
        assert kind == label or int(kind, 0) == flag, target.attrib
launcher = []
for component in application:
    if component.tag not in {"activity", "activity-alias", "receiver", "service", "provider"}:
        continue
    name = component.get(android + "name")
    if component.get(android + "exported", "false") == "false":
        assert not component.findall("intent-filter") or component.get(android+"exported") == "false", name
        continue
    actions = {a.get(android+"name") for a in component.findall("intent-filter/action")}
    categories = {a.get(android+"name") for a in component.findall("intent-filter/category")}
    assert component.tag == "activity" and "android.intent.category.LAUNCHER" in categories, name
    assert actions == {"android.intent.action." + a for a in ("MAIN","SEND","SEND_MULTIPLE")}, (name,actions)
    data = component.findall("intent-filter/data")
    assert {node.get(android+"mimeType") for node in data} == {"image/*","video/*"}
    assert all(set(node.attrib) == {android+"mimeType"} for node in data), name
    launcher.append(name)
assert len(launcher) == 1, launcher
permissions = {p.get(android+"name") for p in manifest.findall("uses-permission")}
for permission in ["MANAGE_EXTERNAL_STORAGE", "READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO",
                   "WRITE_EXTERNAL_STORAGE", "READ_EXTERNAL_STORAGE", "REQUEST_INSTALL_PACKAGES"]:
    assert "android.permission." + permission not in permissions, permission
size = (root / "companion.apk").stat().st_size
print(f"Only the launcher is exported. Android {package_type} size {size:,} bytes")
with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
    summary.write(f"Android {package_type} measures {size / 1_000_000:.2f} MB. "
                  "Only the launcher accepts external intents. No installation or broad storage permissions.\n")


# Exercise the full command path at build time. Operations crossing this
# boundary must be visible to both the Rust adapter and the Java receiver.
companion = Path(__file__).resolve().parents[1]
source = (companion / "App.tsx").read_text(encoding="utf-8")
calls = set(re.findall(r'(?:radio\(\s*|operation:\s*)"([a-zA-Z]+)"',source))
adapter = (companion / "ext/companion-camera/src/android.rs").read_text(encoding="utf-8")
allowed = set(re.findall(r'"([a-zA-Z]+)"',adapter.split("fn radio(")[1].split('"Internal operation"')[0]))
receiver = (companion / "android/src/CameraRadio.java").read_text(encoding="utf-8")
receiver += (companion / "android/src/UsbHost.java").read_text(encoding="utf-8")
for action in calls:
    assert action in allowed and f'"{action}"' in receiver, f"Unreachable camera action {action}"
assert not allowed.intersection({"directRunning","directOpen","directStop","externalStart","externalStop","cameraStore","intervalService","sessionHealth","socket","installedProduct","installRelease","decodeStill","usbOpen","usbRead","usbWrite"})

for item in manifest.findall("uses-permission"):
    name=item.get(android+"name")
    if name in {"android.permission.BLUETOOTH_SCAN","android.permission.NEARBY_WIFI_DEVICES"}:
        flags=item.get(android+"usesPermissionFlags","0")
        assert flags=="neverForLocation" or int(flags,0)==65536,(name,flags)
    if name in {"android.permission.BLUETOOTH","android.permission.BLUETOOTH_ADMIN"}:
        assert item.get(android+"maxSdkVersion")=="30",name

assert "android.permission.FOREGROUND_SERVICE_DATA_SYNC" in permissions
assert "android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE" in permissions
assert "android.permission.WAKE_LOCK" in permissions
assert "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS" not in permissions
