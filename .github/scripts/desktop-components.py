"""Add standalone command-line tools and RAW helper sources to an NSH distribution."""
from pathlib import Path
from shutil import copy2, copytree, make_archive
import subprocess
import sys
import os

target, filename = sys.argv[1:]
root = Path.cwd()
folder = root / "apps/workstation/.nsh/out/Imaging workstation"
if target == "macos":
    bundle = folder.with_suffix(".app")
    folder = bundle / "Contents/MacOS"
suffix = ".exe" if target == "windows" else ""
if not folder.is_dir():
    raise SystemExit("NSH workstation package missing")
for binary in ("nxraw", "nxcalib", "nxexport"):
    copy2(root / "target/release" / (binary + suffix), folder)
if target == "linux":
    copy2(root / "target/release/nxheif", folder)
copytree(root / "tools/heif", (bundle / "Contents/Resources" if target == "macos" else folder) / "nxheif-source")
sources = (bundle / "Contents/Resources" if target == "macos" else folder) / "nxraw-source"
copytree(root / "crates/nx-raw", sources)
copy2(root / "Cargo.lock", sources)
home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
notices = bundle / "Contents/Resources" if target == "macos" else folder
for pattern, name in (("lcms2-6.*/LICENSE", "lcms2-LICENSE.txt"), ("lcms2-sys-4.*/vendor/LICENSE", "LittleCMS-LICENSE.txt")):
    copy2(next(home.glob("registry/src/*/" + pattern)), notices / name)
package = next(home.glob("registry/cache/*/rawler-0.8.0.crate"))
copy2(package, sources)
dist = root / "dist"
dist.mkdir(exist_ok=True)
if target == "macos":
    for tool in ("nxraw", "nxcalib", "nxexport"):
        subprocess.run(["codesign", "--force", "--sign", "-", folder / tool], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", bundle], check=True)
    subprocess.run(["ditto", "-c", "-k", "--keepParent", bundle, dist / (filename + ".zip")], check=True)
else:
    make_archive(str(dist / filename), "zip" if target == "windows" else "gztar", folder.parent, folder.name)
