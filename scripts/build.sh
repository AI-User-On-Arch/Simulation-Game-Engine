#!/usr/bin/env bash
# Build the windowed app (and optionally the whole workspace). Compiles only;
# use ./run.sh (or target/<profile>/demo directly) to launch.
# Usage: scripts/build.sh [--debug] [--workspace] [-h|--help]
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

usage() {
    cat <<'EOF'
usage: scripts/build.sh [--debug] [--workspace] [-h|--help]

Builds the windowed demo binary (does not launch it):
  default      cargo build --release -p demo -p headless
               -> target/release/demo + target/release/headless
  --debug      cargo build -p demo             -> target/debug/demo
  --workspace  also build every workspace member (--release unless --debug)

After building, launch with:
  ./run.sh                        # release build (default)
  ENGINE_DEBUG=1 ./run.sh         # debug build

  -h, --help   show this help
EOF
}

debug=0
workspace=0
for arg in "$@"; do
    case "$arg" in
        -h | --help)
            usage
            exit 0
            ;;
        --debug)
            debug=1
            ;;
        --workspace)
            workspace=1
            ;;
        *)
            echo "build.sh: unknown argument: $arg" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [[ $workspace -eq 1 ]]; then
    if [[ $debug -eq 1 ]]; then
        cargo build --workspace
    else
        cargo build --release --workspace
    fi
else
    if [[ $debug -eq 1 ]]; then
        cargo build -p demo
    else
        # Release ships both the windowed demo and the headless CLI so
        # target/release/headless never goes stale against the scenarios.
        cargo build --release -p demo -p headless
    fi
fi

if [[ $debug -eq 1 ]]; then
    echo "target/debug/demo"
else
    echo "target/release/demo"
    echo "target/release/headless"
fi
