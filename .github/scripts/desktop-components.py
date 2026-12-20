"""Add standalone command-line tools and RAW helper sources to an NSH distribution."""
from pathlib import Path
from shutil import copy2, copytree, make_archive
import sys
import os

target, filename = sys.argv[1:]
root = Path.cwd()
folder = root / "apps/workstation/.nsh/out/Imaging workstation"
suffix = ".exe" if target == "windows" else ""
if not folder.is_dir():
    raise SystemExit("NSH workstation package missing")
for binary in ("nxraw", "nxcalib", "nxexport"):
    copy2(root / "target/release" / (binary + suffix), folder)
sources = folder / "nxraw-source"
copytree(root / "crates/nx-raw", sources)
copy2(root / "Cargo.lock", sources)
home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
package = next(home.glob("registry/cache/*/rawler-0.8.0.crate"))
copy2(package, sources)
dist = root / "dist"
dist.mkdir(exist_ok=True)
make_archive(str(dist / filename), "zip" if target == "windows" else "gztar", folder.parent, folder.name)
