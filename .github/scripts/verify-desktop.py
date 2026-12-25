"""Run the packaged exporter with a generated original from outside the bundle."""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

binary = Path(sys.argv[1]).resolve() / ("nxexport.exe" if os.name == "nt" else "nxexport")
with TemporaryDirectory(prefix="studio fixture ") as work:
    root = Path(work).resolve()
    source = root / "Test image.bmp"
    output = root / "developed.jpg"
    data = b"\x08\x50\x80" * 32
    header = struct.pack("<2sIHHI", b"BM", len(data) + 54, 0, 0, 54)
    info = struct.pack("<IiiHHIIiiII", 40, 8, 4, 1, 24, 0, len(data), 0, 0, 0, 0)
    original = header + info + data
    source.write_bytes(original)
    request = [str(root), {
        "source": source.name,
        "destination": str(output),
        "document": {"schema": 2, "editor": "CI", "orientation": "Rotate90"},
        "options": {"format": "jpeg"},
    }]

    def run():
        return subprocess.run(
            [str(binary), "--snapshot", str(output)], cwd=root,
            input=json.dumps(request).encode(), timeout=45,
        )

    run().check_returncode()
    jpeg = output.read_bytes()
    start = jpeg.index(b"\xff\xc0")
    if struct.unpack_from(">HH", jpeg, start + 5) != (8, 4):
        raise SystemExit("Packaged export did not apply the rotation")
    if run().returncode == 0 or output.read_bytes() != jpeg or source.read_bytes() != original:
        raise SystemExit("Failed to protect existing files")
    print("Verified rotation, source preservation and collision handling")
