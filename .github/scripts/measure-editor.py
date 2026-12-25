"""Measure one native 100 MP edit in an isolated Linux process on the PR runner."""
import json
import os
from pathlib import Path
import resource
import struct
import subprocess
import tempfile
import time
import zlib


def chunk(out, name, data):
    out.write(struct.pack(">I", len(data)) + name + data)
    out.write(struct.pack(">I", zlib.crc32(name + data)))


def fixture(path, width, height):
    # Stream a patterned RGB16 source without retaining a frame in the parent.
    rows = [
        b"\0" + b"".join(
            struct.pack(">HHH", x * 6, ((x % 512) * 113 + y) % 65536, y * 250)
            for x in range(width)
        ) for y in range(0, 256, 8)
    ]
    with path.open("wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n")
        chunk(out, b"IHDR", struct.pack(">IIBBBBB", width, height, 16, 2, 0, 0, 0))
        stream = zlib.compressobj(1)
        for y in range(height):
            data = stream.compress(rows[y % len(rows)])
            if data:
                chunk(out, b"IDAT", data)
        chunk(out, b"IDAT", stream.flush())
        chunk(out, b"IEND", b"")


with tempfile.TemporaryDirectory() as directory:
    source = Path(directory) / "sensor.png"
    dest = source.with_suffix(".jpg")
    width = height = 10_000
    edits = dict(exposure=0.3, contrast=8, nr=dict(luma=10, chroma=15),
                 sharpen=dict(amount=40, radius=1.25, threshold=2))
    fixture(source, width, height)
    source.with_suffix(".nxs").write_text(json.dumps(
        dict(schema=2, editor="CI/2", orientation="Rotate90", adjust=edits)))
    start = time.monotonic()
    subprocess.run(["target/release/nxexport", source, dest, "{}"], check=True)
    peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * 1024
    report = dict(pixels=width * height, input="RGB16 PNG", edits=edits,
                  peakResidentBytes=peak, elapsedSeconds=time.monotonic() - start,
                  jpegBytes=dest.stat().st_size)
    print(json.dumps(report))
    Path(os.environ["NX_EDITOR_REPORT"]).write_text(json.dumps(report, indent=2))
    if not 0 < peak <= 4_000_000_000 or report["jpegBytes"] < 1024:
        raise SystemExit("100 MP editor exceeded the memory budget or produced no image")
