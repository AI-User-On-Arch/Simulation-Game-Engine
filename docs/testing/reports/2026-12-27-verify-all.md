# `verify-all` baseline — 2026-12-27 PASS

- Date: 2026-12-27 (rerun after concurrent Rust/scenario edits settled)
- Command: `./scripts/verify-all.sh`
- Host state: headless binary present (`target/debug/headless`), no GUI opened
- Result: **`verify-all: PASS`** — `PASS=19 FAIL=0 SKIP=0`
- Historical 13:49 FAIL snapshot kept separately in [`verify-all-baseline.md`](verify-all-baseline.md)

## Summary

```text
[PASS] cargo test: 456 passed, 0 failed, 0 ignored across 26 targets
[PASS] scenarios: 8/8 checked, 8/8 run --steps 120 (all asserts passed)
[PASS] assets . --verify — ok=True assets=42 scenarios=8 refs=96 unused=0 problems=0
[PASS] verify data/demo --all — store: ok=40 failed=0  (runs: 17 ok / 0 failed, datasets: 23 ok / 0 failed)
PASS=19 FAIL=0 SKIP=0
verify-all: PASS
```

## 1. `cargo test --workspace --no-fail-fast`

`456 passed, 0 failed, 0 ignored across 26 targets`.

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

## Related game-fixture checks (2026-12-27)

- `headless play` objective fixture (`--steps 240`, right+forward input): wins tick 116, win-tick hash `4454a552ac26a238`, `--steps 240` final `169562414f1784ab`, post-win `--steps 260` final `3fa5600e497040df`.
- `game_demo` 400-step right+forward play: final hash `30695ec2250077d7` (no objective, stays `Running`).
