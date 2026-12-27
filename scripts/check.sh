#!/usr/bin/env bash
# Build/check/run/test helpers around the headless CLI and cargo.
# (For launching the windowed app use ./run.sh from the project root.)
# Usage: scripts/check.sh <command> [args...]   (see --help)
set -euo pipefail

# Resolve the workspace root from this script's location, so it works from anywhere.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

SCENARIO="scenarios/demo.toml"

usage() {
    cat <<'EOF'
usage: scripts/check.sh <command> [args...]

Commands:
  check [scenario.toml]  Validate a scenario (default: scenarios/demo.toml)
  run [scenario.toml] [--steps N ...]
                         Build + step a scenario headlessly (default scenario:
                         scenarios/demo.toml, default --steps 60)
  schema                 Print the scenario TOML schema
  record [scenario.toml] --out <dir> [--steps N] [--sample K] [--source kind]
         [--tag k=v]... [--notes text] [--run-id id]
                         Record a run from a scenario (default scenario:
                         scenarios/demo.toml; source: experiment|sweep|policy|
                         human_demo|manual|other)
  runs <dir>             List recorded runs in a data directory
  dataset <create|export|list> [args...]
                         Create/list/export datasets from recorded runs
                         (e.g. dataset export <dir> --name N --out F.jsonl)
  test                   cargo test --workspace
  build                  cargo build --workspace
  bench                  Run the engine-core benchmark (release)
  smoke                  Headless load->edit->save->reload check on a temp copy
                         of scenarios/demo.toml (repo file untouched)
  -h, --help             Show this help
EOF
}

case "${1:-}" in
    -h | --help)
        usage
        exit 0
        ;;
    check)
        shift
        scenario="${1:-$SCENARIO}"
        cargo run -q -p headless -- check "$scenario"
        ;;
    run)
        shift
        scenario="$SCENARIO"
        if [[ $# -gt 0 && "$1" != -* ]]; then
            scenario="$1"
            shift
        fi
        args=("$@")
        has_steps=0
        for arg in "${args[@]}"; do
            [[ "$arg" == "--steps" ]] && has_steps=1
        done
        if [[ $has_steps -eq 0 ]]; then
            args+=(--steps 60)
        fi
        cargo run -q -p headless -- run "$scenario" "${args[@]}"
        ;;
    schema)
        cargo run -q -p headless -- schema
        ;;
    record)
        shift
        scenario="$SCENARIO"
        if [[ $# -gt 0 && "$1" != -* ]]; then
            scenario="$1"
            shift
        fi
        cargo run -q -p headless -- record "$scenario" "$@"
        ;;
    runs)
        shift
        cargo run -q -p headless -- runs "$@"
        ;;
    dataset)
        shift
        cargo run -q -p headless -- dataset "$@"
        ;;
    test)
        cargo test --workspace
        ;;
    build)
        cargo build --workspace
        ;;
    bench)
        cargo run --release -p engine-core --example bench
        ;;
    smoke)
        tmpdir="$(mktemp -d /tmp/opencode/engine-smoke.XXXXXX)"
        trap 'rm -rf "$tmpdir"' EXIT
        copy="$tmpdir/demo.toml"
        cp "$SCENARIO" "$copy"
        cargo run -q -p demo -- --smoke-save "$copy"
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
