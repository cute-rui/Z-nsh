#!/usr/bin/env bash
# Temporary home and private DBus bus. No access to a developer's normal keyring.
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-keyring-XXXXXX")
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$work" XDG_RUNTIME_DIR="$work/run" XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config"
mkdir -m 700 "$XDG_RUNTIME_DIR" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
unset GNOME_KEYRING_CONTROL DBUS_SESSION_BUS_ADDRESS
export NX_KEYRING_FIXTURE=isolated
dbus-run-session -- bash -eu -c '
  printf "%s" "ci-ephemeral-session" | gnome-keyring-daemon --unlock --components=secrets
  timeout 120 cargo test --locked -p nx-sync credential_service_round_trip -- --ignored
'
