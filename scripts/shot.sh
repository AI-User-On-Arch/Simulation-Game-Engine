#!/usr/bin/env bash
# Visual verification helper: capture a screenshot of the windowed app in a private,
# invisible sway session (sway-test; never touches the KDE desktop).
# Usage: scripts/shot.sh <state> [out.png]   (states: scene3d scene2d data fullscreen)
set -euo pipefail

# Resolve the workspace root from this script's location, so it works from anywhere.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BIN="$ROOT/target/debug/demo"

usage() {
    cat <<'EOF'
usage: scripts/shot.sh <state> [out.png]

Captures the windowed app in a private invisible sway-test session.
States (app arguments):
  scene3d     --paused scenarios/demo.toml
  scene2d     --2d --paused scenarios/demo.toml
  data        --data --data-dir <dir> --paused scenarios/demo.toml
              (dir = /tmp/opencode/runsTest if it exists, else a temp empty dir)
  fullscreen  --fullscreen --paused scenarios/demo.toml

out.png defaults to .opencode/artifacts/sway-<state>.png
Always stops the sway-test session (use `sway-test status` to confirm it is gone).
EOF
}

case "${1:-}" in
    -h | --help)
        usage
        exit 0
        ;;
    scene3d | scene2d | data | fullscreen)
        state="$1"
        ;;
    "")
        echo "error: state is required" >&2
        usage >&2
        exit 2
        ;;
    *)
        echo "error: unknown state '$1' (expected scene3d|scene2d|data|fullscreen)" >&2
        exit 2
        ;;
esac

out="${2:-.opencode/artifacts/sway-${state}.png}"

if ! command -v sway-test >/dev/null 2>&1; then
    echo "error: sway-test not found in PATH" >&2
    exit 1
fi
if [[ ! -x "$BIN" ]]; then
    echo "error: $BIN not found; build it first with: cargo build -p demo" >&2
    exit 1
fi

started=0
tmp_dir=""
stop_session() {
    if [[ $started -eq 1 ]]; then
        sway-test msg kill >/dev/null 2>&1 || true
        sway-test stop >/dev/null 2>&1 || true
        started=0
    fi
}
cleanup() {
    stop_session
    if [[ -n "$tmp_dir" ]]; then
        rm -rf "$tmp_dir"
    fi
}
trap cleanup EXIT INT TERM

mkdir -p "$(dirname -- "$out")"

case "$state" in
    scene3d)
        flags=(--paused scenarios/demo.toml)
        ;;
    scene2d)
        flags=(--2d --paused scenarios/demo.toml)
        ;;
    data)
        if [[ -d /tmp/opencode/runsTest ]]; then
            data_dir=/tmp/opencode/runsTest
        else
            tmp_dir="$(mktemp -d /tmp/opencode/engine-data-shot.XXXXXX)"
            data_dir="$tmp_dir"
        fi
        flags=(--data --data-dir "$data_dir" --paused scenarios/demo.toml)
        ;;
    fullscreen)
        flags=(--fullscreen --paused scenarios/demo.toml)
        ;;
esac

sway-test start --size 1280x800
started=1
sway-test run -b "$BIN" "${flags[@]}"
sleep 3
sway-test shot "$out"
stop_session

if [[ ! -s "$out" ]]; then
    echo "error: screenshot missing or empty: $out" >&2
    exit 1
fi
size="$(stat -c %s "$out")"
echo "shot: $out ($size bytes, state=$state)"
