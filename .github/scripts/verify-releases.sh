#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-releases-XXXXXX")
trap 'rm -f "$work/test.pem"' EXIT
openssl genpkey -algorithm ED25519 -out "$work/test.pem"
echo 'test image' > "$work/fixture.bin"
cat > "$work/entries.json" <<'JSON'
[{"platform":"firmware","product":"Fixture","version":"1.2","build":3,"notes":"Temporary test","url":"https://example.org/test.bin","file":"fixture.bin"},
 {"platform":"android","product":"org.example.camera","version":"2.0","build":10,"notes":"Test rollout","url":"https://example.org/app.apk","file":"fixture.bin","rollout":{"channel":"stable","regions":["JP"],"percent":50,"minimum_build":5}}]
JSON
export NX_RELEASE_MANIFEST="$work/signed.json"
export NX_RELEASE_PAYLOAD="$work/fixture.bin"
export NX_RELEASE_KEY
echo '{"product":"org.example.camera","channel":"stable","parallel_download":40,"exposure_bracket":0}' > "$work/features.json"
NX_RELEASE_KEY=$("$1" tools/sign-release.py "$work/entries.json" --features "$work/features.json" --key "$work/test.pem" --output "$NX_RELEASE_MANIFEST")
cargo test --locked -p nx-sync check_release_tool_output -- --ignored
