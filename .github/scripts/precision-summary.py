"""Keep the release note tied to this build's measurements."""
import json
import math
import os
from pathlib import Path

reports = Path("reports/precision")
styles = ["auto", "standard", "flat", "vivid"]


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def measurements(report):
    if report["passed"] is not True or report["tablesReproduced"] is not True:
        raise ValueError("A calibration profile did not pass its release gate")
    snr = report["psnrDb"]
    return (report["neutralMaxLsb"], 100 * report["rmse"], 100 * report["p50"],
            math.inf if snr == "infinite" else float(snr))


def worst(rows):
    neutral, rmse, p50, snr = zip(*rows)
    return (f"neutral error {max(neutral)} LSB, dominant RMSE {max(rmse):.4f}%, "
            f"median error {max(p50):.4f}% and minimum PSNR {min(snr):.2f} dB.")


synthetic = [measurements(read(reports / "synthetic" / f"{style}.json")) for style in styles]
registered = []
for directory in sorted(Path("calibration").glob("*/")):
    summary = read(directory / "suite-report.json")
    if summary["passed"] is not True or summary["shots"] < 9:
        raise ValueError("Incomplete camera calibration suite")
    suite = summary["profiles"]
    if [r["style"] for r in suite] != styles or any(
        r[k] != summary[k] for r in suite for k in ("camera", "version", "shots")
    ):
        raise ValueError("The four calibration reports must describe one camera and exposure set")
    registered.extend(map(measurements, suite))

notes = ["Encoded sRGB can map different sensor values to the same color. A calibrated style cannot recover lost detail or guarantee a pixel match."]
if registered:
    notes.append(f"Across {len(registered)} registered profiles, the worst results were {worst(registered)}")
else:
    notes.append("No camera profile was registered for this build. Camera accuracy is unverified.")
notes.append(f"The four synthetic pipeline checks recorded {worst(synthetic)}")
linear = read(reports / "linear-study.json")["linear"]
snr = linear["psnrDb"]
db = "infinite" if snr == "infinite" else f"{snr:.2f} dB"
notes.append(f"The separate synthetic Bayer experiment recorded {100 * linear['fullRmse']:.4f}% full RMSE and PSNR of {db}. It remains experimental.")
summary = " ".join(notes)
(reports / "summary.md").write_text(summary + "\n", encoding="utf-8")
with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as output:
    print("### Calibration evidence\n", *notes, sep="\n\n", file=output)
with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
    print(f"accuracy={summary}", file=output)

