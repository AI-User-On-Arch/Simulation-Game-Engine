#!/usr/bin/env bash
# Safe headless baseline verification (no GUI, no desktop windows).
# Run from anywhere; checks:
#   1. cargo test --workspace --no-fail-fast
#   2. headless check + headless run --steps 120 for every scenario (not *.game.toml)
#   3. headless assets . --verify
#   4. headless verify data/demo --all (skipped if data/demo is absent)
# Exit 0 only when every executed check passes; prints a PASS/FAIL/SKIP summary.
set -uo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TMP="$(mktemp -d /tmp/opencode/verify-all.XXXXXX)"
trap 'rm -rf "$TMP"' EXIT

PASS=0
FAIL=0
SKIP=0
HEADLESS="${HEADLESS:-$ROOT/target/debug/headless}"

section() {
    printf '\n== %s ==\n' "$1"
}

if [[ ! -x "$HEADLESS" ]]; then
    echo "[build] headless binary missing; running cargo build -q -p headless"
    if ! cargo build -q -p headless; then
        echo "[FAIL] cargo build -q -p headless"
        echo "verify-all: FAIL"
        exit 1
    fi
fi

# 1. Workspace tests ---------------------------------------------------------
section "1. cargo test --workspace --no-fail-fast"
TEST_LOG="$TMP/cargo-test.log"
if cargo test --workspace --no-fail-fast >"$TEST_LOG" 2>&1; then
    read -r PASSED FAILED IGNORED TARGETS < <(awk '
        /^test result: / {
            targets++
            for (i = 1; i <= NF; i++) {
                if ($i == "passed;") passed += $(i - 1)
                if ($i == "failed;") failed += $(i - 1)
                if ($i == "ignored;") ignored += $(i - 1)
            }
        }
        END { printf "%d %d %d %d\n", passed, failed, ignored, targets }
    ' "$TEST_LOG")
    if [[ "$FAILED" -ne 0 ]]; then
        echo "[FAIL] cargo test: $PASSED passed, $FAILED failed, $IGNORED ignored across $TARGETS targets"
        tail -n 25 "$TEST_LOG"
        FAIL=$((FAIL + 1))
    else
        echo "[PASS] cargo test: $PASSED passed, $FAILED failed, $IGNORED ignored across $TARGETS targets"
        PASS=$((PASS + 1))
    fi
else
    rc=$?
    read -r PASSED FAILED IGNORED TARGETS < <(awk '
        /^test result: / {
            targets++
            for (i = 1; i <= NF; i++) {
                if ($i == "passed;") passed += $(i - 1)
                if ($i == "failed;") failed += $(i - 1)
                if ($i == "ignored;") ignored += $(i - 1)
            }
        }
        END { printf "%d %d %d %d\n", passed, failed, ignored, targets }
    ' "$TEST_LOG")
    echo "[FAIL] cargo test --workspace --no-fail-fast (exit $rc): $PASSED passed, $FAILED failed, $IGNORED ignored across $TARGETS targets"
    tail -n 25 "$TEST_LOG"
    FAIL=$((FAIL + 1))
fi

# 2. Every scenario: check + deterministic run --steps 120 ------------------
section "2. scenarios: check + run --steps 120"
shopt -s nullglob
SCENARIOS=()
for f in scenarios/*.toml; do
    [[ "$f" == *.game.toml ]] && continue
    SCENARIOS+=("$f")
done
for sc in "${SCENARIOS[@]}"; do
    if check_out="$("$HEADLESS" check "$sc" 2>&1)"; then
        echo "[PASS] check $sc — ${check_out}"
        PASS=$((PASS + 1))
    else
        echo "[FAIL] check $sc"
        printf '%s\n' "$check_out" | tail -n 8
        FAIL=$((FAIL + 1))
        continue
    fi

    RUN_LOG="$TMP/run.log"
    if "$HEADLESS" run "$sc" --steps 120 >"$RUN_LOG" 2>&1; then
        json_line="$(grep -m1 '"initial_state_hash"' "$RUN_LOG" | tail -n 1)"
        summary="$(printf '%s\n' "$json_line" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
    print("%s -> %s (asserts checked=%s failed=%s)" % (
        d.get("initial_state_hash", "?"),
        d.get("final_state_hash", "?"),
        d.get("asserts_checked", "?"),
        d.get("asserts_failed", "?"),
    ))
except Exception as e:
    print("(unparsed run output: %s)" % e)
')"
        echo "[PASS] run $sc --steps 120 — $summary"
        PASS=$((PASS + 1))
    else
        echo "[FAIL] run $sc --steps 120"
        tail -n 12 "$RUN_LOG"
        FAIL=$((FAIL + 1))
    fi
done

# 3. Assets / scenario reference verification --------------------------------
section "3. headless assets . --verify"
ASSETS_JSON="$TMP/assets.json"
if "$HEADLESS" assets . --verify --json >"$ASSETS_JSON" 2>"$TMP/assets.err"; then
    summary="$(python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
print("ok=%s assets=%s scenarios=%s refs=%s unused=%s problems=%s" % (
    d.get("ok"),
    d.get("asset_count"),
    len(d.get("scenarios_scanned", [])),
    d.get("asset_references"),
    len(d.get("unused_assets", [])),
    len(d.get("problems", [])),
))
' "$ASSETS_JSON")"
    echo "[PASS] assets . --verify — $summary"
    if [[ "$summary" == ok=True* ]]; then
        PASS=$((PASS + 1))
    else
        echo "[FAIL] assets . --verify reported ok != true"
        FAIL=$((FAIL + 1))
    fi
else
    echo "[FAIL] assets . --verify"
    tail -n 10 "$TMP/assets.err"
    FAIL=$((FAIL + 1))
fi

# 4. Generated demo store integrity (optional directory) ---------------------
section "4. headless verify data/demo --all"
if [[ -d data/demo ]]; then
    VERIFY_LOG="$TMP/verify-demo.log"
    if "$HEADLESS" verify data/demo --all >"$VERIFY_LOG" 2>&1; then
        store_line="$(grep '^store:' "$VERIFY_LOG" | tail -n 1)"
        echo "[PASS] verify data/demo --all — ${store_line:-passed}"
        PASS=$((PASS + 1))
    else
        echo "[FAIL] verify data/demo --all"
        tail -n 15 "$VERIFY_LOG"
        FAIL=$((FAIL + 1))
    fi
else
    echo "[SKIP] verify data/demo --all — data/demo not present"
    SKIP=$((SKIP + 1))
fi

# Summary --------------------------------------------------------------------
section "SUMMARY"
echo "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
if [[ "$FAIL" -eq 0 ]]; then
    echo "verify-all: PASS"
    exit 0
else
    echo "verify-all: FAIL"
    exit 1
fi
