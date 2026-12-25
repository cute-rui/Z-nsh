"""Sample active scrolling, excluding idle time between gestures."""
import csv
import json
import re
import statistics
import subprocess
from pathlib import Path


def shell(*command):
    return subprocess.check_output(["adb", "shell", *command], text=True)


def profile(pkg, width, height):
    def pss():
        output = shell("dumpsys", "meminfo", pkg)
        match = re.search(r"TOTAL PSS:\s*(\d+)", output)
        assert match, output[-2000:]
        return int(match[1])

    def gesture(duration):
        shell("input","swipe",str(width//2),str(4*height//5),
              str(width//2),str(height//3),str(duration))

    # Move past the filter panel into the first page of the 1,000-file library.
    gesture(620)
    gesture(620)
    data = Path("android-grid.png")
    data.write_bytes(subprocess.check_output(["adb","exec-out","screencap","-p"]))
    samples = [pss()]
    results = []
    for _ in range(4):
        shell("dumpsys","gfxinfo",pkg,"reset")
        gesture(1200)
        stats = shell("dumpsys","gfxinfo",pkg,"framestats")
        samples.append(pss())
        rows = []
        for section in stats.split("---PROFILEDATA---")[1::2]:
            frames = list(csv.DictReader(section.strip().splitlines()))
            window = [f for f in frames if f.get("Flags") == "0"
                      and 0 < int(f["IntendedVsync"]) < int(f["FrameCompleted"]) < 2**62]
            if len(window) > len(rows):
                rows = window
        assert len(rows) >= 2, stats[-2000:]
        elapsed = (int(rows[-1]["IntendedVsync"]) - int(rows[0]["IntendedVsync"])) / 1e9
        assert elapsed > 0
        durations = [(int(r["FrameCompleted"]) - int(r["IntendedVsync"])) / 1e6 for r in rows]
        results.append(dict(frames=len(rows), elapsed=elapsed, renderedFps=(len(rows)-1)/elapsed,
                            medianFrameMs=statistics.median(durations)))
    fps = sum(s["frames"]-1 for s in results)/sum(s["elapsed"] for s in results)
    report = dict(target="Android 15 x86_64 emulator", library=1000, page=48,
                  gestures=results, renderedFps=fps, sampledPssKiB=samples,
                  maxSampledPssMiB=max(samples)/1024, fpsAtLeast55=fps>=55,
                  pssAtMost300MB=max(samples)*1024<=300_000_000)
    print(json.dumps(report))
    Path("android-gallery.json").write_text(json.dumps(report,indent=2))
