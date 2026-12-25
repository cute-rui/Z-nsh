"""Capture Android startup classification and time to the first drawn frame."""
import csv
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


def adb(*args, stdin=None):
    return subprocess.check_output(["adb", "shell", *args], text=True, input=stdin, timeout=40)


def launch():
    output = adb("am", "start", "-W", "-a", "android.intent.action.MAIN", "-c",
                 "android.intent.category.LAUNCHER", "-f", "0x10200000", "-n", pkg+"/"+activity)
    fields = dict(line.split(": ", 1) for line in output.splitlines() if ": " in line)
    assert fields["Status"] == "ok", output
    return {k: fields[k] for k in ("Status", "LaunchState", "TotalTime", "WaitTime") if k in fields}


def trace_launches():
    # Include the app lifecycle, WindowManager launch markers and FrameTimeline.
    # Keep the system trace on this disposable runner.
    config = """
    buffers { size_kb: 32768 fill_policy: RING_BUFFER }
    data_sources { config { name: "linux.ftrace" ftrace_config {
      atrace_categories: "am"
      atrace_categories: "wm"
      atrace_categories: "view"
      atrace_categories: "gfx"
      ftrace_events: "task/task_newtask"
      ftrace_events: "task/task_rename"
    } } }
    data_sources { config { name: "linux.process_stats" process_stats_config {
      scan_all_processes_on_start: true
    } } }
    data_sources { config { name: "android.packages_list" } }
    data_sources { config { name: "android.surfaceflinger.frametimeline" } }
    """
    seconds = 16
    remote = "/data/misc/perfetto-traces/znsh-launch.pftrace"
    adb("am", "force-stop", pkg)
    adb("perfetto", "--background-wait", "--txt", "-c", "-", "-o", remote,
        stdin=config + f"duration_ms: {seconds * 1000}\n")
    finish = time.monotonic() + seconds + 1
    first = launch()
    time.sleep(3)
    pid = adb("pidof", pkg).strip()
    resumes = []
    for _ in range(2):
        adb("input", "keyevent", "KEYCODE_HOME")
        time.sleep(1.5)
        resumes.append(launch())
        time.sleep(1)
        assert pid and adb("pidof", pkg).strip() == pid, "Process changed across HOME"
    print(json.dumps(dict(first=first, resumes=resumes)), flush=True)
    time.sleep(max(0, finish - time.monotonic()))
    trace = root / "launch.pftrace"
    subprocess.run(["adb", "pull", remote, trace], check=True, timeout=30)
    adb("rm", remote)
    return first, resumes, trace


def measurements(trace):
    query = """
    INCLUDE PERFETTO MODULE android.startup.time_to_display;
    SELECT s.package, s.startup_type, d.time_to_initial_display, d.ttid_frame_id
    FROM android_startups s
    LEFT JOIN android_startup_time_to_display d USING (startup_id)
    ORDER BY s.ts;
    """
    output = subprocess.check_output([root / "trace_processor_shell", "query", trace, query],
                                     text=True, timeout=60)
    samples = []
    for row in csv.DictReader(output.splitlines()):
        if row["package"] != pkg:
            continue
        kind = row["startup_type"]
        nanos = row["time_to_initial_display"]
        valid = nanos.isdecimal() and int(nanos) > 0
        target = {"hot": 800, "cold": 2500}.get(kind)
        samples.append(dict(kind=kind, initialDisplayMs=int(nanos)/1e6 if valid else None,
                            frameId=row["ttid_frame_id"], targetMs=target,
                            withinTarget=int(nanos) <= target*1_000_000 if valid and target else None))
    return samples


cold, resumes, trace = trace_launches()
samples = measurements(trace)
report = dict(first=cold, resume=resumes[0], secondResume=resumes[1],
              device="Android 15 x86_64 emulator", perfetto=samples)
print(json.dumps(report), flush=True)
Path("android-startup.json").write_text(json.dumps(report, indent=2))
measured = {s["kind"] for s in samples if s["initialDisplayMs"] is not None}
if not {"cold", "hot"}.issubset(measured):
    raise SystemExit("Missing cold or hot launch frame in Perfetto")

