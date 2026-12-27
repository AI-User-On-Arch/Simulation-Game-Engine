#!/usr/bin/env bash
# Launch the already-built windowed engine app (scene editor). Does NOT compile:
# build first with ./scripts/build.sh (release) or ./scripts/build.sh --debug.
# Usage: ./run.sh [scenario.toml] [flags...]   (see --help)
set -euo pipefail

# Resolve the workspace root from this script's own directory (repo root), so it works from anywhere.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

usage() {
    cat <<'EOF'
usage: ./scripts/build.sh [--debug]     # build first (release default; --debug for debug)
       ./run.sh [scenario.toml] [flags...]

Launches the already-built windowed scene editor. Does not compile anything.
Uses target/release/demo by default (build with scripts/build.sh);
set ENGINE_DEBUG=1 to run target/debug/demo (build with scripts/build.sh --debug).

  scenario.toml          scenario file to open (default: assets_playground.toml via app;
                         scenarios/physics_demo.toml and scenarios/demo.toml are explicit)
  --2d                   start in the 2D top-down view
  --paused               start paused (now the default: app starts stopped)
  --select <id>          preselect entity id
  --select=<id>          same, inline form
  --data                 open the Data workspace (organize collected runs/datasets)
  --data-dir <path>      runs/datasets data root for Data mode (default: data/demo if it
                         has runs/ or datasets/, else current dir)
  --data-dir=<path>      same, inline form
  --fullscreen           start in viewport-only Scene Editor fullscreen (F11/Esc toggles)
  --game                 start in Game sub-mode (default scenes/game_demo.toml + sidecar;
                         no default scenario is injected so the app picks the game scene)
  --play <scenario.toml> clean play window (WASD/Space, R restart, Esc close)
  --perf                 log rolling perf summary to stderr every ~2 s (default silent)
  -h, --help             show this help

Other flags are passed through to the app unchanged.
EOF
}

case "${1:-}" in
    -h | --help)
        usage
        exit 0
        ;;
esac

if [[ "${ENGINE_DEBUG:-0}" == "1" ]]; then
    bin="$ROOT/target/debug/demo"
    if [[ ! -x "$bin" ]]; then
        echo "not built yet: run scripts/build.sh --debug first (missing $bin)" >&2
        exit 1
    fi
else
    bin="$ROOT/target/release/demo"
    if [[ ! -x "$bin" ]]; then
        echo "not built yet: run scripts/build.sh first (missing $bin)" >&2
        exit 1
    fi
fi

exec "$bin" "$@"
