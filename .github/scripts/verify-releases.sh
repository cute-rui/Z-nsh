#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-releases-XXXXXX")
trap 'rm -f "$work/test.pem"' EXIT
openssl genpkey -algorithm ED25519 -out "$work/test.pem"
echo 'test image' > "$work/fixture.bin"
cat > "$work/entries.json" <<'JSON'
[{"platform":"firmware","product":"Fixture","version":"1.2","build":3,"notes":"Temporary test","url":"https://example.org/test.bin","file":"fixture.bin"}]
JSON
export NX_RELEASE_MANIFEST="$work/signed.json"
export NX_RELEASE_PAYLOAD="$work/fixture.bin"
export NX_RELEASE_KEY
NX_RELEASE_KEY=$("$1" tools/sign-release.py "$work/entries.json" --key "$work/test.pem" --output "$NX_RELEASE_MANIFEST")
cargo test --locked -p nx-sync check_release_tool_output -- --ignored
