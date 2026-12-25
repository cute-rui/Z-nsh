#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-releases-XXXXXX")
trap 'rm -f "$work/test.pem"' EXIT
openssl genpkey -algorithm ED25519 -out "$work/test.pem"
echo 'test image' > "$work/fixture.bin"
"$1" - "$work" <<'PYTHON'
from pathlib import Path
import runpy
import struct
import sys
import zipfile
root = Path(sys.argv[1])
for name, order in [("base.apk", b"ABCDE"), ("target.apk", b"DEXAB")]:
    (root / name).write_bytes(b"".join(bytes([n])*65536 for n in order))

# Moving the native library and changing its local header padding must leave
# the entire unchanged payload available for reuse, including the last block.
payload = b"A" * 65536 + b"B" * 4096
for name, padding in [("first.zip", 4), ("second.zip", 28)]:
    with zipfile.ZipFile(root / name, "w") as archive:
        archive.writestr("manifest", name)
        info = zipfile.ZipInfo("lib/test.so")
        info.extra = struct.pack("<HH", 0xD935, padding) + bytes(padding)
        archive.writestr(info, payload)
base, target = root / "first.zip", root / "second.zip"
reuse_map = runpy.run_path("tools/sign-release.py")["reuse_map"]
assert reuse_map(base, target)["spans"] == [[target.read_bytes().index(payload),
                                             base.read_bytes().index(payload), len(payload)]]
PYTHON
cat > "$work/entries.json" <<'JSON'
[{"platform":"firmware","product":"Fixture","version":"1.2","build":3,"notes":"Temporary test","url":"https://example.org/test.bin","file":"fixture.bin"},
 {"platform":"android","product":"org.example.camera","version":"2.0","build":10,"notes":"Test rollout","url":"https://example.org/app.apk","file":"target.apk","base":"base.apk","rollout":{"channel":"stable","regions":["JP"],"percent":50,"minimum_build":5}}]
JSON
export NX_RELEASE_MANIFEST="$work/signed.json"
export NX_RELEASE_PAYLOAD="$work/fixture.bin"
export NX_RELEASE_KEY
echo '{"product":"org.example.camera","channel":"stable","parallel_download":40,"exposure_bracket":0}' > "$work/features.json"
NX_RELEASE_KEY=$("$1" tools/sign-release.py "$work/entries.json" --features "$work/features.json" --key "$work/test.pem" --output "$NX_RELEASE_MANIFEST")
cargo test --locked -p nx-sync check_release_tool_output -- --ignored
