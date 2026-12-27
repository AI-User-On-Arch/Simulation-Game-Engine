#!/usr/bin/env bash
# Export zero-copy Analysis reference marks for the generated demo datasets:
# data/demo/analysis/<name>/v<N>/manifest.json only (schema
# engine-analysis-ref/v1). Records/coverage/stats are resolved on load from the
# referenced dataset version; nothing is copied.
# Does NOT wipe storage: expects scripts/gen-storage.sh to have created data/demo.
# Only data/demo/analysis is recreated. --deterministic => exported_unix=0 so
# repeated runs are byte-identical.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

OUT="data/demo"
HEADLESS="$ROOT/target/debug/headless"

if [ ! -x "$HEADLESS" ]; then
    echo "gen-analysis.sh: $HEADLESS not built; run scripts/gen-storage.sh (or scripts/build.sh) first" >&2
    exit 1
fi
if [ ! -f "$OUT/generated.toml" ] || [ ! -d "$OUT/datasets" ]; then
    echo "gen-analysis.sh: $OUT is not a generated store; run scripts/gen-storage.sh first" >&2
    exit 1
fi

rm -rf "$OUT/analysis"

# Snapshots for Data mode plots: game-eval (outcome Won/Lost), physics-eval
# (splits/field ranges), human-demos (sources/splits), supervised-pairs.
"$HEADLESS" analysis export "$OUT" --name game-eval --deterministic >/dev/null
"$HEADLESS" analysis export "$OUT" --name physics-eval --deterministic >/dev/null
"$HEADLESS" analysis export "$OUT" --name human-demos --deterministic >/dev/null
"$HEADLESS" analysis export "$OUT" --name supervised-pairs --deterministic >/dev/null

echo "== demo analysis snapshots: $OUT/analysis =="
"$HEADLESS" analysis list "$OUT"
du -sh "$OUT"
