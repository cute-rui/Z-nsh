"""Create an offline catalog with the publisher's existing Ed25519 PEM key."""
import re
import argparse
import base64
import getpass
import hashlib
import json
from pathlib import Path
import struct
import sys
import time
import zipfile
from urllib.parse import urlsplit

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat, load_pem_private_key


def blocks(path):
    """Anchor blocks at ZIP payloads even when zipalign changes the padding."""
    size = path.stat().st_size
    if not 0 < size <= 2**31:
        raise ValueError("Base and target must be between one byte and two GiB")
    ends = {size}
    if zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as archive, path.open("rb") as source:
            for entry in archive.infolist():
                # The central directory can omit the local alignment field.
                source.seek(entry.header_offset)
                header = source.read(30)
                if len(header) != 30 or header[:4] != b"PK\x03\x04":
                    raise ValueError("Invalid ZIP local header")
                name, extra = struct.unpack_from("<HH", header, 26)
                start = entry.header_offset + 30 + name + extra
                end = start + entry.compress_size
                if end > size:
                    raise ValueError("ZIP payload exceeds package length")
                ends.update([entry.header_offset, start, end])
    with path.open("rb") as source:
        for end in sorted(ends):
            while source.tell() < end:
                offset = source.tell()
                data = source.read(min(65536, end - offset))
                if not data:
                    raise ValueError("File changed while generating reuse map")
                yield offset, data


def reuse_map(base, target):
    digest = hashlib.sha256()
    lookup = {}
    for offset, data in blocks(base):
        digest.update(data)
        if len(data) >= 256:
            lookup.setdefault(hashlib.sha256(data).digest(), offset)
    spans = []
    with base.open("rb") as previous:
        for offset, data in blocks(target):
            pos = lookup.get(hashlib.sha256(data).digest())
            if pos is None:
                continue
            previous.seek(pos)
            if previous.read(len(data)) != data:
                continue
            if spans and spans[-1][0] + spans[-1][2] == offset and spans[-1][1] + spans[-1][2] == pos:
                spans[-1][2] += len(data)
            else:
                spans.append([offset, pos, len(data)])
    spans = sorted((span for span in spans if span[2] >= 32768),
                   key=lambda span: -span[2])[:1024]
    if not spans:
        raise ValueError("No reusable ranges found. Remove the base field for a full download")
    print(f"{target.name} can reuse {sum(s[2] for s in spans) * 100 / target.stat().st_size:.1f}%", file=sys.stderr)
    return dict(sha256=digest.hexdigest(), size=base.stat().st_size, spans=sorted(spans))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path, help="JSON array with one local file per entry")
    parser.add_argument("--key", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--days", type=int, default=14, choices=range(1, 91), metavar="1..90")
    parser.add_argument("--features", type=Path, help="Optional Android feature percentages")
    args = parser.parse_args()
    raw = args.key.read_bytes()
    secret = getpass.getpass("Signing key passphrase > ").encode() if b"ENCRYPTED" in raw else None
    key = load_pem_private_key(raw, password=secret)
    if not isinstance(key, Ed25519PrivateKey):
        parser.error("An Ed25519 key is required")
    entries = json.loads(args.catalog.read_text(encoding="utf-8"))
    if not isinstance(entries, list) or not 1 <= len(entries) <= 512:
        parser.error("Supply 1 to 512 entries")
    seen = set()
    for e in entries:
        if set(e) - {"rollout", "base"} != {"platform", "product", "version", "build", "notes", "url", "file"}:
            parser.error("Check the entry fields against docs/updates.md")
        url = urlsplit(e["url"])
        if (url.scheme != "https" or not url.hostname or url.username is not None or
                url.password is not None or url.query or url.fragment):
            parser.error("Use a public HTTPS artifact URL without credentials or a query string")
        identity = (e["platform"], e["product"], e["build"])
        if (identity in seen or e["platform"] not in {"android","linux","macos","windows","firmware"}
                or type(e["build"]) is not int or not 0 < e["build"] < 2**63
                or not e["version"] or not e["product"]):
            parser.error("Invalid or duplicate product, platform or build")
        if "rollout" in e:
            rule = e["rollout"]
            if (e["platform"] == "firmware" or not isinstance(rule, dict)
                    or set(rule) != {"channel", "regions", "percent", "minimum_build"}
                    or not isinstance(rule["channel"], str)
                    or not re.fullmatch(r"[a-zA-Z0-9_-]{1,40}", rule["channel"])
                    or not isinstance(rule["regions"], list) or len(rule["regions"]) > 256
                    or not all(isinstance(x, str) and re.fullmatch(r"[A-Z]{2}", x) for x in rule["regions"])
                    or type(rule["percent"]) is not int or not 0 <= rule["percent"] <= 100
                    or type(rule["minimum_build"]) is not int or not 0 <= rule["minimum_build"] <= e["build"]):
                parser.error("Invalid app rollout rule")
        seen.add(identity)
        source = args.catalog.parent / e.pop("file")
        digest = hashlib.sha256()
        size = 0
        with source.open("rb") as binary:
            while chunk := binary.read(1024 * 1024):
                digest.update(chunk)
                size += len(chunk)
        if not 0 < size <= 2**31:
            parser.error("Artifact must be between one byte and two GiB")
        e.update(size=size, sha256=digest.hexdigest())
        if "base" in e:
            if e["platform"] == "firmware":
                parser.error("Firmware requires a complete download")
            e["reuse"] = reuse_map(args.catalog.parent / e.pop("base"), source)
    payload = dict(schema=1, expires=int(time.time()) + args.days * 86400, entries=entries)
    if args.features:
        features = json.loads(args.features.read_text(encoding="utf-8"))
        if (not isinstance(features, dict)
                or set(features) != {"product", "channel", "parallel_download", "exposure_bracket"}
                or not isinstance(features["product"], str) or not 1 <= len(features["product"].encode()) <= 200
                or not isinstance(features["channel"], str)
                or not re.fullmatch(r"[a-zA-Z0-9_-]{1,40}", features["channel"])
                or any(type(features[k]) is not int or not 0 <= features[k] <= 100
                       for k in ("parallel_download", "exposure_bracket"))):
            parser.error("Invalid Android feature configuration")
        payload["features"] = features
    data = json.dumps(payload,
                      separators=(",",":"), ensure_ascii=False).encode()
    signature = key.sign(b"Z-nsh release catalog v1\n" + data)
    envelope = json.dumps(dict(manifest=base64.b64encode(data).decode(),
                               signature=base64.b64encode(signature).decode()))
    if len(envelope) > 1024 * 1024:
        parser.error("Catalog exceeds one MiB")
    with args.output.open("x", encoding="ascii") as out:
        out.write(envelope)
    public = key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    print(base64.b64encode(public).decode())


if __name__ == "__main__":
    main()
