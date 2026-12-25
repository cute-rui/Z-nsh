"""Inspect Android system and app accessibility bounds on a disposable emulator."""
import os
import json
from pathlib import Path
import re
import subprocess
import time
import sys
import xml.etree.ElementTree as ET

nodes = list(ET.parse(sys.argv[1]).iter("node"))
def rect(node):
    return tuple(map(int, re.findall(r"-?\d+", node.get("bounds", ""))))

def label(node):
    return node.get("text", "") or node.get("content-desc", "")

def button(name):
    matches = [n for n in nodes if label(n) == name]
    assert matches, f"Missing accessible name for {name}"
    return rect(matches[0])

def inspect_targets(names):
    # Android reports physical pixels. Honour the last (override) density.
    output = subprocess.check_output(["adb", "shell", "wm", "density"], text=True)
    density = int(re.findall(r"density: (\d+)", output)[-1])
    minimum = round(48 * density / 160)
    previous = []
    for name in names:
        controls = [node for node in nodes if label(node) == name and node.get("clickable") == "true"]
        assert len(controls) == 1, (name, "expected one clickable accessibility node")
        x, y, right, bottom = rect(controls[0])
        assert min(right - x, bottom - y) >= minimum - 1, (name, rect(controls[0]), minimum)
        for other in previous:
            a, b, c, d = rect(other)
            assert max(x,a) >= min(right,c) or max(y,b) >= min(bottom,d), (name,label(other))
        previous.append(controls[0])
    print(f"Verified {len(names)} distinct accessible navigation targets at {density} dpi")


inspect_targets(["Cloud sync", "Privacy", "Cameras", "Nearby", "Remote", "Card", "Library", "Cloud", "Tasks", "Settings"])
cloud = button("Cloud sync")
assert cloud[1] > 0 and cloud[3] > cloud[1]
for node in nodes:
    resource = node.get("resource-id", "").split("/")[-1]
    if resource in {"statusBarBackground", "status_bar"}:
        assert cloud[1] >= rect(node)[3], "Cloud sync overlaps the status bar"
    if resource in {"navigationBarBackground", "navigation_bar"}:
        for candidate in nodes:
            if label(candidate) == "Connect camera":
                assert rect(candidate)[3] <= rect(node)[1], "Connection action overlaps navigation"

def tap(name):
    left, top, right, bottom = button(name)
    subprocess.run(["adb", "shell", "input", "tap", str((left+right)//2), str((top+bottom)//2)], check=True)


def wait_for(name):
    global nodes
    for _ in range(5):
        time.sleep(0.6)
        subprocess.run(["adb", "shell", "uiautomator", "dump", "/sdcard/znsh.xml"], check=True)
        document = subprocess.check_output(["adb", "exec-out", "cat", "/sdcard/znsh.xml"])
        nodes = list(ET.fromstring(document).iter("node"))
        if any(label(n) == name for n in nodes):
            return
    raise AssertionError((name, [label(n) for n in nodes if label(n)]))


# Exercise the JNI bridge from the packaged application without granting
# Bluetooth, location, notification or media access.
tap("Cloud sync")
wait_for("Check system keyring")
tap("Check system keyring")
wait_for("Keyring check passed")
print("Android Keystore and encrypted preferences passed write, reopen, read and removal")
tap("Back to library")
wait_for("Nearby")
tap("Nearby")
wait_for("Use the current Wi-Fi network")
# Decline the nearby group. A location dialog would be a regression on API 35.
tap("Allow discovery")
for attempt in range(5):
    time.sleep(.6)
    subprocess.run(["adb","shell","uiautomator","dump","/sdcard/znsh.xml"],check=True)
    popup=ET.fromstring(subprocess.check_output(["adb","exec-out","cat","/sdcard/znsh.xml"]))
    deny=next((n for n in popup.iter("node") if n.get("resource-id","").endswith("permission_deny_button")),None)
    if deny is not None:
        prompt=" ".join(label(n).lower() for n in popup.iter("node"))
        assert "nearby" in prompt and "location" not in prompt,prompt
        left,top,right,bottom=rect(deny)
        subprocess.run(["adb","shell","input","tap",str((left+right)//2),str((top+bottom)//2)],check=True)
        break
else:
    raise AssertionError("No nearby permission prompt")
wait_for("Use the current Wi-Fi network")
# The PR emulator has a 320 x 640 viewport. Scroll the content below the
# fixed navigation when the USB action is outside the accessibility tree.
width = max(rect(n)[2] for n in nodes)
height = max(rect(n)[3] for n in nodes)
if not any(label(n) == "Refresh USB" for n in nodes):
    subprocess.run(["adb","shell","input","swipe",str(width//2),str(height*4//5),
                    str(width//2),str(height*2//5),"550"], check=True)
wait_for("Refresh USB")
tap("Refresh USB")
wait_for("No USB camera found")
# Tab changes must reset content offsets in the application itself.
tap("Settings")
wait_for("Language")
tap("中文")
wait_for("云同步")
tap("日本語")
wait_for("クラウド同期")
tap("English")
wait_for("Cloud sync")
tap("Library")
wait_for("Choose photos")
if not any(label(n) == "Files or SD card" for n in nodes):
    subprocess.run(["adb","shell","input","swipe",str(width//2),str(height*4//5),
                    str(width//2),str(height*3//5),"450"], check=True)
wait_for("Files or SD card")
tap("Files or SD card")
for attempt in range(15):
    time.sleep(0.4)
    activities = subprocess.check_output(["adb","shell","dumpsys","activity","activities"],text=True)
    if any("documentsui" in line.lower() and "resumed" in line.lower() for line in activities.splitlines()):
        break
else:
    raise AssertionError("Storage Access Framework did not open")
subprocess.run(["adb","shell","input","keyevent","KEYCODE_BACK"],check=True)
wait_for("Choose photos")
tap("Cameras")
wait_for("Saved cameras")

manifest=ET.parse(os.path.join(os.environ["RUNNER_TEMP"],"manifest.xml")).getroot()
pkg=manifest.get("package")
android="{http://schemas.android.com/apk/res/android}"
entry=next(a.get(android+"name") for a in manifest.findall("application/activity")
           if a.get(android+"exported")=="true")
component=pkg+"/"+entry
# Share a screenshot from this same disposable runner. Give the app a single
# content URI, then use the review action to put a copy into its own library.
source="/sdcard/Pictures/znsh-fixture.png"
subprocess.run(["adb","shell","mkdir","-p","/sdcard/Pictures"],check=True)
subprocess.run(["adb","push","android-home.png",source],check=True)
subprocess.run(["adb","shell","am","broadcast","-a","android.intent.action.MEDIA_SCANNER_SCAN_FILE",
                "-d","file://"+source],check=True)
for _ in range(14):
    result=subprocess.check_output(["adb","shell","content","query","--uri","content://media/external/images/media",
                                    "--projection","_id:_display_name"],text=True)
    match=re.search(r"_id=(\d+), _display_name=znsh-fixture.png",result)
    if match:
        break
    time.sleep(.6)
else:
    raise AssertionError("Emulator MediaStore failed to index the fixture")
uri="content://media/external/images/media/"+match.group(1)
subprocess.run(["adb","shell","am","start","-W","-a","android.intent.action.SEND","--grant-read-uri-permission",
                "-t","image/png","-d",uri,"--eu","android.intent.extra.STREAM",uri,"-n",component],check=True)
wait_for("Shared files in Library")
wait_for("znsh-fixture.png")
for attempt in range(4):
    if any(label(n)=="Import shared copies" for n in nodes):
        break
    subprocess.run(["adb","shell","input","swipe",str(width//2),str(height*4//5),
                    str(width//2),str(height*3//5),"550"],check=True)
    wait_for("Library")
tap("Import shared copies")
tap("Cameras")
wait_for("Saved cameras")
tap("Library")
wait_for("Local library  ·  1")
tap("Settings")
wait_for("Language")
for attempt in range(12):
    if any(label(n)=="Keep media outside this app" and rect(n)[3]-rect(n)[1]>=24 for n in nodes):
        break
    subprocess.run(["adb","shell","input","swipe",str(width//2),str(height*4//5),
                    str(width//2),str(height*2//5),"230"],check=True)
    wait_for("Settings")
tap("Keep media outside this app")
wait_for("Choose destination")
assert any("1 local file · " in label(n) for n in nodes), [label(n) for n in nodes]
subprocess.run(["adb","shell","input","keyevent","KEYCODE_BACK"],check=True)
wait_for("Settings")
tap("Cameras")
wait_for("Saved cameras")
# Relaunch with a larger system type size and scrollable navigation.
try:
    subprocess.run(["adb","shell","settings","put","system","font_scale","2.0"],check=True)
    subprocess.run(["adb","shell","cmd","uimode","night","yes"],check=True)
    subprocess.run(["adb","shell","am","force-stop",pkg],check=True)
    time.sleep(1)
    subprocess.run(["adb","shell","am","start","-W","-a","android.intent.action.MAIN",
                    "-c","android.intent.category.LAUNCHER","-n",component],check=True)
    wait_for("Cloud sync")
    inspect_targets(["Cloud sync", "Privacy", "Cameras"])
    for name in ["Cloud sync", "Privacy", "Cameras"]:
        left, top, right, bottom = button(name)
        assert 0 <= left < right <= width and 0 <= top < bottom <= height, name
    with open("android-large-dark.png","wb") as screen:
        subprocess.run(["adb","exec-out","screencap","-p"],stdout=screen,check=True)
    # A 320 dp device used to clip the last word with large text.
    heading=button("Camera companion")
    status=button("Disconnected")
    density=int(re.findall(r"density: (\d+)",subprocess.check_output(
        ["adb","shell","wm","density"],text=True))[-1])
    assert 0<=heading[0]<heading[2]<=width,heading
    assert heading[1]<heading[3]<=status[1]<status[3]<=button("Cameras")[1],(heading,status)
    if width*160<=320*density:
        assert (heading[3]-heading[1])*160>=58*density,("Large heading needs two lines",heading)
    print("Large text heading and status bounds",heading,status)
    tap("Privacy")
    wait_for("Data and privacy · v1")
    tap("Back")
    wait_for("Cameras")
finally:
    subprocess.run(["adb","shell","cmd","uimode","night","no"])
    subprocess.run(["adb","shell","settings","put","system","font_scale","1.0"])

# Leave the production application unmodified. Only the separate test APK can
# populate the disposable emulator's private library.
subprocess.run(["bash","apps/companion/android/tests/gallery-fixture.sh"],check=True)
subprocess.run(["adb","shell","am","start","-W","-a","android.intent.action.MAIN",
                "-c","android.intent.category.LAUNCHER","-n",component],check=True)
wait_for("Cameras")
tap("Library")
wait_for("Local library  ·  1000")
time.sleep(2)
sys.path.insert(0,os.path.join(os.path.dirname(__file__),"tests"))
from gallery import profile
profile(pkg,width,height)

# Test the reconstructed package after the gallery has real files. The
# platform verifies the APK signature and permits a data-preserving upgrade.
report = Path("android-upgrade.json")
upgrade = json.loads(report.read_text())
rebuilt = Path(os.environ["RUNNER_TEMP"]) / "rebuilt.apk"
subprocess.run(["adb", "install", "-r", rebuilt], check=True, timeout=90)
installed = subprocess.check_output(["adb", "shell", "dumpsys", "package", pkg], text=True)
assert re.search(r"\bversionCode=" + str(upgrade["build"]) + r"\b", installed), "Upgrade missing"
subprocess.run(["adb","shell","am","start","-W","-a","android.intent.action.MAIN",
                "-c","android.intent.category.LAUNCHER","-n",component],check=True)
wait_for("Cameras")
tap("Library")
wait_for("Local library  ·  1000")
upgrade["galleryAfterInstall"] = 1000
report.write_text(json.dumps(upgrade, indent=2))
print("Installed reconstructed upgrade", json.dumps(upgrade))
