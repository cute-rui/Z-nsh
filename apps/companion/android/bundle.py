"""Measure and inspect a CI-signed ARM64 App Bundle without publishing it."""
import json
from pathlib import Path
import os
import subprocess
import zipfile

bundle, = Path(".nsh/out").glob("*.aab")
result = subprocess.run(["jarsigner", "-verify", str(bundle)], text=True, capture_output=True, check=True)
if "jar verified." not in result.stdout.lower():
    raise SystemExit("Missing App Bundle signature")
size = bundle.stat().st_size
with zipfile.ZipFile(bundle) as archive:
    paths = archive.namelist()
    required = {"BundleConfig.pb", "base/manifest/AndroidManifest.xml", "base/dex/classes.dex"}
    assert required.issubset(paths), required.difference(paths)
    assert any(p.startswith("base/lib/arm64-v8a/") and p.endswith(".so") for p in paths)
    assert archive.testzip() is None
report = dict(bundleBytes=size, abi="arm64-v8a", budget=120_000_000, signing="CI only")
print(json.dumps(report))
(Path(os.environ["RUNNER_TEMP"]) / "bundle-size.json").write_text(json.dumps(report, indent=2))
with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
    print(f"ARM64 Android App Bundle {size/1e6:.2f} MB. CI key only. No Play upload.", file=summary)
if size > report["budget"]:
    raise SystemExit("Bundle exceeds the 120 MB budget")
