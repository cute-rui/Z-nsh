"""Install the Native Shell CLI and selected runtime components on CI runners."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import zipfile

release = "0.8.1"
digests = {
    "macos-arm64.tar.gz": "9ecbf28fb7ecca8793c07adda622df5aaed51bf16bdd148c98738750f2f12c55",
    "macos-linker.tar.gz": "bd1ee3f38c619407895bdb4d7856f15fca6f49e3d172a3e7acc21acda8ee2ebb",
    "linux-x86_64.tar.gz": "3c75ac3c33a3e1b589a920e7c13899b412e403387e4882f9ebca5d73a144b076",
    "windows-x86_64.zip": "8f9f818b5fa36c576adc910689842fe241c919b59fe4fff51d45caacda79d274",
    "linux-linker.tar.gz": "81c171a359083c927671bc6da4b3619b1f303bf42b12f8dba801b4dc1bcf9f13",
    "windows-linker.tar.gz": "204431c7d3f215195f5a59c8961452ddd9d4c0f0eab21c5c399c0778116dad68",
    "android.tar.gz": "4e748c4188e55037eba8c2e5c640af8b51366ce352e9e7b2979099df2ecf58b5",
}
work = Path(os.environ["RUNNER_TEMP"]) / "native-shell"
work.mkdir(exist_ok=True)
cli = "windows-x86_64.zip" if os.name == "nt" else "linux-x86_64.tar.gz"
if sys.platform == "darwin":
    cli = "macos-arm64.tar.gz"
for target in [cli] + [name + ".tar.gz" for name in sys.argv[1:]]:
    archive = work / ("nsh-" + target)
    url = f"https://github.com/longbridge/nsh/releases/download/v{release}/{archive.name}"
    subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", str(archive), url], check=True)
    with archive.open("rb") as src:
        if hashlib.file_digest(src, "sha256").hexdigest() != digests[target]:
            raise SystemExit(f"Unexpected checksum for {target}")
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as files:
            files.extractall(work)
    else:
        subprocess.run(["tar", "-xzf", str(archive), "-C", str(work)], check=True)
with open(os.environ["GITHUB_PATH"], "a", encoding="utf-8") as env:
    print(work / "nsh/bin", file=env)
