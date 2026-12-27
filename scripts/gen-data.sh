#!/usr/bin/env bash
# Convenience wrapper: generate demo storage, then export its analysis snapshots.
# Split scripts: scripts/gen-storage.sh (wipes/recreates data/demo) and
# scripts/gen-analysis.sh (exports data/demo/analysis/ without wiping storage).
set -euo pipefail
DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
"$DIR/gen-storage.sh" "$@"
"$DIR/gen-analysis.sh" "$@"
