#!/usr/bin/env bash
# Background auto-builder: polls a fast source fingerprint and runs scripts/build.sh
# when engine sources change. Never launches the GUI.
# Usage: scripts/auto-build.sh [--interval S] [--debug] [--idle-exit MINS] [--once] [-h|--help]
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

LOG_FILE="/tmp/opencode/engine-autobuild.log"
LOCK_FILE="/tmp/opencode/engine-autobuild.lock"
STATE_FILE="/tmp/opencode/engine-autobuild.state"
BUILD_LOG="/tmp/opencode/engine-autobuild.last.log"

usage() {
    cat <<'EOF'
usage: scripts/auto-build.sh [--interval S] [--debug] [--idle-exit MINS] [--once] [-h|--help]

Background watcher: every S seconds (default 60) computes a fast fingerprint of
engine sources (`find` path+mtime+size over crates apps scenarios scripts assets
Cargo.toml Cargo.lock); when it changed since the last check/build it runs
`scripts/build.sh` (release demo by default; --debug for the debug demo). It never
launches the GUI.

  --interval S       poll interval in seconds (default 60; positive integer)
  --debug            build/check target/debug/demo (scripts/build.sh --debug)
  --idle-exit MINS   exit after nothing changed for MINS minutes (default 0 = never)
  --once             run one check (and build if changed), then exit
  -h, --help         show this help

Logs:   /tmp/opencode/engine-autobuild.log  (timestamped start/ok/fail/skip lines)
        /tmp/opencode/engine-autobuild.last.log (tail of the last failed build)
Lock:   /tmp/opencode/engine-autobuild.lock (flock; no overlapping watcher runs)
State:  /tmp/opencode/engine-autobuild.state (last fingerprint/profile/change time)

Run detached while working:
  nohup scripts/auto-build.sh >/dev/null 2>&1 &
Stop:
  pkill -f scripts/auto-build.sh     # or kill <PID> (SIGTERM/SIGINT handled cleanly)
EOF
}

log() {
    local stamp
    stamp="$(date '+%Y-%m-%d %H:%M:%S')"
    printf '[%s] %s\n' "$stamp" "$*" >> "$LOG_FILE"
}

interval=60
idle_mins=0
once=0
debug=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        -h | --help)
            usage
            exit 0
            ;;
        --interval)
            [[ $# -ge 2 ]] || { echo "auto-build.sh: --interval requires seconds" >&2; exit 2; }
            interval="$2"
            shift 2
            ;;
        --idle-exit)
            [[ $# -ge 2 ]] || { echo "auto-build.sh: --idle-exit requires minutes" >&2; exit 2; }
            idle_mins="$2"
            shift 2
            ;;
        --once)
            once=1
            shift
            ;;
        --debug)
            debug=1
            shift
            ;;
        *)
            echo "auto-build.sh: unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

[[ "$interval" =~ ^[1-9][0-9]*$ ]] || { echo "auto-build.sh: --interval must be a positive integer" >&2; exit 2; }
[[ "$idle_mins" =~ ^[0-9]+$ ]] || { echo "auto-build.sh: --idle-exit must be a non-negative integer" >&2; exit 2; }

if [[ $debug -eq 1 ]]; then
    profile="debug"
    build_label="debug"
    binary="target/debug/demo"
else
    profile="release"
    build_label="release"
    binary="target/release/demo"
fi

mkdir -p "$(dirname "$LOG_FILE")"

fingerprint() {
    {
        find crates apps scenarios scripts assets Cargo.toml Cargo.lock \
            -type f -printf '%p %T@ %s\n' 2>/dev/null || true
    } | LC_ALL=C sort | sha256sum | awk '{print $1}'
}

RUNNING=1
SLEEP_PID=""

on_signal() {
    RUNNING=0
    log "stop requested (signal); exiting"
    if [[ -n "$SLEEP_PID" ]]; then
        kill "$SLEEP_PID" 2>/dev/null || true
    fi
}
trap on_signal INT TERM

# Wait briefly for a foreign cargo build to release its target-dir lock.
cargo_lock_free() {
    local lock="$ROOT/target/$profile/.cargo-lock"
    local tries=0
    while [[ -e "$lock" ]] && ! flock -n "$lock" true 2>/dev/null; do
        tries=$((tries + 1))
        if [[ $tries -ge 5 ]]; then
            return 1
        fi
        sleep 1
    done
    return 0
}

save_state() {
    printf 'prev_profile=%q\nprev_fp=%q\nlast_change=%q\n' "$prev_profile" "$prev_fp" "$last_change" > "$STATE_FILE"
}

exec 9>"$LOCK_FILE"
if ! flock -n 9; then
    log "skip: another auto-build watcher holds $LOCK_FILE"
    exit 0
fi
flock -u 9 2>/dev/null || true

prev_profile=""
prev_fp=""
last_change=0
if [[ -f "$STATE_FILE" ]]; then
    # shellcheck disable=SC1090
    source "$STATE_FILE" 2>/dev/null || true
fi

current_fp="$(fingerprint)"
now="$(date +%s)"
if [[ -z "$prev_fp" ]]; then
    prev_profile="$profile"
    prev_fp="$current_fp"
    last_change="$now"
    if [[ -x "$ROOT/$binary" ]]; then
        save_state
        log "baseline recorded ($profile, $current_fp); no build"
    else
        # Force the first check to build a missing binary.
        prev_fp="__force_build__"
        save_state
        log "baseline recorded ($profile, $current_fp); binary missing -> build on first check"
    fi
fi

run_check() {
    local current_fp now changed
    current_fp="$(fingerprint)"
    now="$(date +%s)"
    changed=0
    if [[ "$current_fp" != "$prev_fp" || "$profile" != "$prev_profile" ]]; then
        changed=1
    elif [[ ! -x "$ROOT/$binary" ]]; then
        changed=1
    fi

    if [[ $changed -eq 0 ]]; then
        if [[ "$idle_mins" -gt 0 ]] && [[ $((now - last_change)) -ge $((idle_mins * 60)) ]]; then
            log "no source change for $((now - last_change))s (idle-exit ${idle_mins}m) -> exiting"
            RUNNING=0
        fi
        return 0
    fi

    if ! cargo_lock_free; then
        log "skip: cargo target lock busy ($profile); will retry next tick (fp=$current_fp)"
        return 0
    fi

    log "build start ($build_label, fp=$current_fp)"
    local start_epoch rc=0
    start_epoch="$(date +%s)"
    if [[ $debug -eq 1 ]]; then
        "$ROOT/scripts/build.sh" --debug > "$BUILD_LOG" 2>&1 || rc=$?
    else
        "$ROOT/scripts/build.sh" > "$BUILD_LOG" 2>&1 || rc=$?
    fi
    local elapsed=$(( $(date +%s) - start_epoch ))
    prev_profile="$profile"
    prev_fp="$current_fp"
    last_change="$now"
    save_state
    if [[ $rc -eq 0 ]]; then
        log "build ok ($build_label, ${elapsed}s, binary=$binary)"
    else
        log "build fail ($build_label, exit=$rc, ${elapsed}s); error tail:"
        tail -n 15 "$BUILD_LOG" | while IFS= read -r line; do
            log "  $line"
        done
    fi
    return "$rc"
}

if [[ $once -eq 1 ]]; then
    if ! flock -n 9; then
        log "skip: another auto-build watcher holds $LOCK_FILE"
        exit 0
    fi
    run_check
    rc=$?
    flock -u 9 2>/dev/null || true
    exit "$rc"
fi

log "watcher started (interval=${interval}s, profile=$build_label, idle_exit=${idle_mins}m, pid=$$)"
while [[ $RUNNING -eq 1 ]]; do
    if ! flock -n 9; then
        log "skip: another auto-build watcher holds $LOCK_FILE"
    else
        if [[ -f "$STATE_FILE" ]]; then
            # shellcheck disable=SC1090
            source "$STATE_FILE" 2>/dev/null || true
        fi
        run_check || true
        flock -u 9 2>/dev/null || true
    fi
    [[ $RUNNING -eq 1 ]] || break
    SLEEP_PID=""
    sleep "$interval" &
    SLEEP_PID=$!
    wait "$SLEEP_PID" || true
    SLEEP_PID=""
done

log "watcher exited"
exit 0
