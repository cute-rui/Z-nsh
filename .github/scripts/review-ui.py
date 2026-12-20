"""Review literal labels in the two NSH apps and their shared panel."""
import json
import re
from pathlib import Path

source = Path("apps/sync-panel/Messages.ts").read_text()
quoted = r'"(?:[^"\\]|\\.)*"'
pairs = re.compile(rf"({quoted})\s*:\s*\[\s*({quoted})\s*,\s*({quoted})\s*\]")
known = {}
for match in pairs.finditer(source):
    key, zh, ja = map(json.loads, match.groups())
    assert key and zh.strip() and ja.strip(), key
    assert known.setdefault(key, (zh, ja)) == (zh, ja), key

labels = re.compile(rf'(?:\bt\(\s*|\b(?:label|text|name|title|accessibilityLabel)\s*=\s*|\bfield\(\s*{quoted}\s*,\s*)({quoted})')
unchanged = {"EXIF", "PNG", "JPEG", "HEIF", "TIFF", "BMP", "RAW", "WebP", "ISO", "IPTC", "GPS", "USB", "PTP/IP", "RGB", "S3", "WebDAV", "SFTP", "FTPS", "N-Log", "Log3G10", "Wi-Fi"}
choices = re.compile(r'(?:values=\{\[|const (?:tone|details) = \[)([^\]\n]+)\]')
conditional = re.compile(r'(?:\b(?:text|name|label)=\{|\bt\()([^{}\n]*?\?[^{}\n]*?)(?:\}|\)\})')
dynamic = set()
missing = {}
for root in ["sync-panel", "companion", "workstation"]:
    for path in sorted(Path("apps", root).glob("*.tsx")):
        if path.name.endswith(".test.tsx"):
            continue
        contents = path.read_text()
        for hit in labels.finditer(contents):
            key = json.loads(hit.group(1))
            if key in known or key in unchanged or not re.search("[a-zA-Z]", key):
                continue
            missing.setdefault(key, path.name)
        for pattern in [choices, conditional]:
            for hit in pattern.finditer(contents):
                for raw in re.findall(quoted, hit.group(1)):
                    key = json.loads(raw).strip()
                    if key not in known and key not in unchanged and re.search("[a-zA-Z]", key):
                        dynamic.add(key)
print(f"{len(known)} localized entries, {len(missing)} literal labels to review")
for path in sorted(set(missing.values())):
    print(path, json.dumps(sorted(key for key, file in missing.items() if file == path), ensure_ascii=False))

print("Choice and conditional candidates", json.dumps(sorted(dynamic), ensure_ascii=False))
assert not missing, "Add Chinese and Japanese entries for literal labels"

# Read the actual palette definitions instead of maintaining a second color list.
def luminance(color):
    channels = [int(color[i:i+2], 16) / 255 for i in (1, 3, 5)]
    linear = [v/12.92 if v <= .04045 else ((v+.055)/1.055)**2.4 for v in channels]
    return sum(a*b for a, b in zip(linear, (.2126, .7152, .0722)))


def contrast(theme, foreground, background):
    a, b = sorted(luminance(theme[k]) for k in (foreground, background))
    return (b+.05)/(a+.05)


appearance = Path("apps/sync-panel/Appearance.ts").read_text()
palettes = {}
for name, base in [("day", None), ("night", None), ("strongDay", "day"), ("strongNight", "night")]:
    body = re.search(rf"const {name}=\{{([^}}]+)\}}", appearance).group(1)
    colors = dict(re.findall(r'(\w+):"(#[a-fA-F0-9]{6})"', body))
    palettes[name] = {**palettes.get(base, {}), **colors}
for name, body in re.findall(r'case "(\w+)":return \{\.\.\.base,([^}]+)\}', appearance):
    values = re.findall(r'(\w+):dark\?"(#[a-fA-F0-9]{6})":"(#[a-fA-F0-9]{6})"', body)
    for i, base in enumerate(["night", "day"]):
        palettes[name + base] = {**palettes[base], **{key: pair[i] for key, *pair in values}}

for name, colors in palettes.items():
    pairs = [(fg, bg) for fg in ["text", "muted"] for bg in ["surface", "background", "inset", "control", "selection"]]
    pairs += [("onActive","active"), ("warning","surface"), ("danger","surface"), ("danger","alert"), ("accent","surface")]
    for fg, bg in pairs:
        ratio = contrast(colors, fg, bg)
        assert ratio >= 4.5, (name, fg, bg, ratio)
    print(name, "minimum text contrast", min(contrast(colors, fg, bg) for fg, bg in pairs))
