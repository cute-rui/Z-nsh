#!/usr/bin/env bash
# Run only on a disposable GitHub runner. These credentials belong to the two loopback fixtures.
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-sync-XXXXXX")
name=rclone-v1.76.1-linux-amd64
curl -fLsS --retry 3 -o "$work/$name.zip" "https://github.com/rclone/rclone/releases/download/v1.76.1/$name.zip"
echo "76e009a1d5d9325eeec3f9e0f6140c48f7b06a8cc66cec4d8ce8f1024ffa6c31  $work/$name.zip" | sha256sum -c -
unzip -q "$work/$name.zip" -d "$work"
mkdir -p "$work/dav" "$work/buckets/library"
"$work/$name/rclone" serve s3 "$work/buckets" --addr 127.0.0.1:17941 --auth-key fixture,fixture-secret >"$work/s3.log" 2>&1 &
s3=$!
"$work/$name/rclone" serve webdav "$work/dav" --addr 127.0.0.1:17942 --user fixture --pass fixture-secret >"$work/dav.log" 2>&1 &
dav=$!
trap 'kill "$s3" "$dav" 2>/dev/null || true' EXIT
for port in 17941 17942; do
    curl -sS --retry 10 --retry-connrefused --retry-delay 1 "http://127.0.0.1:$port/" -o /dev/null
done
export NX_SYNC_SERVICES="$work"
cargo test --locked -p nx-sync git_and_both_media_providers -- --ignored --nocapture
bash .github/scripts/verify-file-delivery.sh "$work/$name/rclone"
