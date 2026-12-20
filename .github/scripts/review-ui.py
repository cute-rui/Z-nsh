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
missing = {}
for root in ["sync-panel", "companion", "workstation"]:
    for path in sorted(Path("apps", root).glob("*.tsx")):
        if path.name.endswith(".test.tsx"):
            continue
        contents = path.read_text()
        for hit in labels.finditer(contents):
            key = json.loads(hit.group(1))
            if key in known or not re.search("[a-zA-Z]", key):
                continue
            missing.setdefault(key, path.name)
print(f"{len(known)} localized entries, {len(missing)} literal labels to review")
for path in sorted(set(missing.values())):
    print(path, json.dumps(sorted(key for key, file in missing.items() if file == path), ensure_ascii=False))

