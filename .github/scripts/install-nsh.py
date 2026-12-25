"""Install the Native Shell CLI and selected runtime components on CI runners."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import zipfile

# 0.9.0 includes the Linux window teardown fix in longbridge/nsh#4694.
# Keep the CLI, linkers and both native extension manifests on one release.
release = "0.9.0"
digests = {
    "macos-arm64.tar.gz": "eed54ce5bdcafee33fcc99d63203b5bfcae478cb805c72df35c8b65aa27a9913",
    "macos-linker.tar.gz": "6900b7fe9422ec43207e1e4f2eeff2c982146e9fd36c0939bfad5c077f8e472c",
    "linux-x86_64.tar.gz": "d6fd87bed647299bafbe81da9b1f5d65a035e4c8af420a237c285cbd632cd200",
    "windows-x86_64.zip": "2fded0e8d9634a81e4d9cabba297a7e1a17786664f318eb19851c873e856a8c4",
    "linux-linker.tar.gz": "ecf15c436caa86b54ac39e67694de0a26423bf15b16162ed639926128b444dec",
    "windows-linker.tar.gz": "eff9e79bee1c2dd226892f99deec64c10f94aab23a23b7c4c8f82865b73fcb44",
    "android.tar.gz": "7ebe9a4e84ca30f1a9cd2e929b18b80d5037caab5a3ceab03142c523fa492b56",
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
