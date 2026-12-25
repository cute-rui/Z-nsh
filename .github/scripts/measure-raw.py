"""Measure the Linux preview and export queues with their packaged helpers."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def memory(process):
    try:
        fields = Path(f"/proc/{process}/status").read_text().splitlines()
    except (FileNotFoundError, ProcessLookupError):
        return 0, 0
    sizes = {line.split(":")[0]: int(line.split()[1]) * 1024 for line in fields
             if line.startswith(("VmRSS:", "VmHWM:"))}
    return sizes.get("VmRSS", 0), sizes.get("VmHWM", 0)


def children(pid):
    for path in Path(f"/proc/{pid}/task").glob("*/children"):
        try:
            yield from path.read_text().split()
        except (FileNotFoundError, ProcessLookupError):
            pass


def run(binary, report):
    maximum = parent_peak = decoder_peak = 0
    seen = set()
    with subprocess.Popen([binary, "--ignored", "--exact", "raw_catalog_edit_and_inspect"],
                          env=dict(os.environ, NX_RAW_CATALOG_REPORT=str(report))) as worker:
        while worker.poll() is None:
            rss, hwm = memory(worker.pid)
            parent_peak = max(hwm, parent_peak)
            for child in children(worker.pid):
                current, peak = memory(child)
                if current:
                    seen.add(child)
                rss += current
                decoder_peak = max(peak, decoder_peak)
            maximum = max(maximum, rss)
            time.sleep(0.02)
        if worker.returncode:
            raise SystemExit("RAW catalog test failed")
    data = json.loads(report.read_text())
    data.update(peakSampledTreeBytes=maximum, editorHighWaterBytes=parent_peak,
                decoderHighWaterBytes=decoder_peak, observedDecoders=len(seen),
                sampleIntervalMs=20, budgetBytes=4_000_000_000)
    print(json.dumps(data))
    report.write_text(json.dumps(data, indent=2))
    if len(seen) != 2:
        raise SystemExit("Expected a RAW helper for initial preview and full size only")
    if not all(0 < measured <= data["budgetBytes"] for measured in
               (maximum, parent_peak, decoder_peak)):
        raise SystemExit("Missing memory measurements or RAW editing exceeded 4 GB")


with tempfile.TemporaryDirectory() as directory:
    # Resolve the test executable from Cargo, without assuming a hash or
    # changing the installed helpers used by another job.
    build = subprocess.check_output([
        "cargo", "test", "--locked", "--release", "-p", "nx-studio",
        "--test", "raw_scale", "--no-run", "--message-format=json-render-diagnostics"], text=True)
    result = [json.loads(line) for line in build.splitlines()]
    [executable] = [obj["executable"] for obj in result if obj.get("executable")
                    and obj["target"]["name"] == "raw_scale"]
    host = Path(directory) / "catalog"
    shutil.copy2(executable, host)
    shutil.copy2("target/release/nxraw", directory)
    run(host, Path(os.environ["NX_RAW_REPORT"]))
    shutil.copy2("target/release/nxexport", directory)
    subprocess.run([host, "--ignored", "--exact", "full_size_batch", "--nocapture"],
                   check=True, timeout=360)
    if not Path(os.environ["NX_BATCH_REPORT"]).is_file():
        raise SystemExit("Missing batch export report")
