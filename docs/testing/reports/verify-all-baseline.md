# `verify-all` baseline report

- Date: 2026-12-27 13:49 UTC (snapshot; another worker was editing Rust/scenario files concurrently — see Notes)
- Command: `./scripts/verify-all.sh`
- Host state: headless binary present (`target/debug/headless`), no GUI opened
- Result: **`verify-all: FAIL`** — `PASS=18 FAIL=1 SKIP=0` (script exits nonzero on the `cargo test` failure; scenarios, assets and data store pass)
- Log: `/tmp/opencode/verify-all-baseline.log` (transient); full summary copied below

## Summary

```text
[FAIL] cargo test --workspace --no-fail-fast (exit 101): 450 passed, 5 failed, 0 ignored across 26 targets
error: 2 targets failed:
    `-p engine-game --test game_tests`
    `-p headless --test cli`
[PASS] scenarios: 8/8 checked, 8/8 run --steps 120 (all asserts passed)
[PASS] assets . --verify — ok=True assets=42 scenarios=8 refs=96 unused=0 problems=0
[PASS] verify data/demo --all — store: ok=40 failed=0  (runs: 17 ok / 0 failed, datasets: 23 ok / 0 failed)
PASS=18 FAIL=1 SKIP=0
verify-all: FAIL
```

## 1. `cargo test --workspace --no-fail-fast`

`450 passed, 5 failed, 0 ignored across 26 targets`.

Failing tests (5):

- `engine-game` `game_tests` (20 passed / 3 failed):
  - `game_demo_play_hash_pinned_idle_and_400_step_right_forward` — `game_tests.rs:1758`, left `17072050918409835076`, right `17547722072994607906`
  - `session_rising_edge_jump_no_input_and_deterministic_trajectory` — `game_tests.rs:210`, left `"ecec1bdbd3331244"`, right `"f3860840ea1ff322"`
  - `objective_no_limit_stays_running_and_explicit_limit_loses_and_play_wins` — `game_tests.rs:552`, left `4923742067116909112`, right `14445698731592567774`
- `headless` `cli` (37 passed / 2 failed):
  - `overview_event_action_totals_cli` — `cli.rs:3332`
  - `play_reports_objective_status_and_require_win` — `cli.rs:1342`, left `String("169562414f1784ab")`, right `"8fdf01858c31776d"`

## 2. Scenarios: `headless check` + `headless run --steps 120`

| Scenario | Entities | Initial hash | Final hash | Asserts checked / failed |
|---|---:|---|---|---|
| `scenarios/assets_playground.toml` | 41 | `6725f436f394183b` | `3d3bf544b4573c2d` | 5 / 0 |
| `scenarios/demo.toml` | 256 | `178dbe2b6f8fe4c0` | `a228625269c936dd` | 0 / 0 |
| `scenarios/game_demo.toml` | 125 | `2c5201b4deb745b6` | `ecec1bdbd3331244` | 12 / 0 |
| `scenarios/mechanics_demo.toml` | 11 | `79877f10e18197ef` | `f3ac942f92188e17` | 6 / 0 |
| `scenarios/physics.toml` | 56 | `2e20086e99a4a8d7` | `e432385d1477aad4` | 6 / 0 |
| `scenarios/physics_collisions.toml` | 5 | `5abc8129d182d597` | `84efe7a606b91d8e` | 9 / 0 |
| `scenarios/physics_demo.toml` | 21 | `d6f0a92d0850dce4` | `83bbc8ee9a059cc5` | 10 / 0 |
| `scenarios/stairs_test.toml` | 4 | `0d376be0154f9e9b` | `c28023614f907712` | 7 / 0 |

`*.game.toml` sidecars are skipped by the runner; all 8 scenario files present were checked.

## 3. `headless assets . --verify --json`

`ok=True assets=42 scenarios=8 refs=96 unused=0 problems=0`.

## 4. `headless verify data/demo --all`

`store: ok=40 failed=0 (runs: 17 ok / 0 failed, datasets: 23 ok / 0 failed)`.

## Notes

- At snapshot time `crates/engine-core/src/sim.rs`, `scenario.rs`, `crates/engine-game/tests/game_tests.rs`, `crates/engine-core/tests/scenario_tests.rs` and `scenarios/game_demo.toml` had mtimes 13:43–13:48 UTC (concurrent Rust edits by another worker), which explains the changed `game_demo.toml` hashes vs the earlier docs snapshot and the 5 hash-pin failures. This docs/scripts task did not touch Rust, scenarios or assets; re-run `./scripts/verify-all.sh` once concurrent Rust edits settle and record a fresh report (do not overwrite this one).
- No optional directory was missing, so `SKIP=0`.
