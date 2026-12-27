# Testing & verification

Automation exists so basic bugs are caught before a human finds them and so later systems
(fluids/gas/dozens of assets/mechanics) can be verified without manual testing. **Rule:** every
user-reported bug becomes a failing automated regression test first — a headless behavior probe
or a scripted UI/input test — and no fix is claimed without the test passing plus visible evidence
(fresh screenshot/report) when the issue is visible. Test evidence (screenshots, reports) lives in
`docs/testing/game/` and `docs/testing/simulations/` (shared reports in `docs/testing/reports/`).

**The engine is AI-first:** AI authors, runs and iterates tests through headless/scripted
machine-readable interfaces (`verify-all.sh`, headless CLI, `--auto-inputs`/`--input-fifo`, planned
`--ui-script`); GUI/screenshot review is human-facing for visual override, correction and manual
intervention, not the primary verification path.

## Test layers

1. **Headless behavioral conformance probes (per asset/mechanic) — partial, expanding (D).**
   Unit/integration tests (`cargo test --workspace`) + `headless run`/`play` assertions + an
   expanding conformance suite. Probes assert *real behavior*, not just that a scenario loads:
   collider and visual world bounds match; rooms are sealed; doors block when closed, pass with
   `E`, swing 90° away from the player; bridges have deck height + side rails; elevator/moving
   platform/conveyor motion; seesaw weight tilt; mud slowdown; grab/carry for all shapes;
   stairs/ramp; etc. Landed probes: core physics/collider/ramp/stairs/elevator/conveyor/
   door/carry unit tests, `game_demo` sealed-room/doors/moving-platform/bridge/seesaw/mud
   and generic grab/carry (`max_carry_size`, `E` priority) tests; per-asset
   collider==visual bounds suite still queued in `docs/queued-work.md` (D). Every new
   mechanic/asset ships with its probe.
2. **Scripted UI input harness (`--ui-script`) — planned, not implemented yet (B).** Pointer and
   keyboard events fed through the real app path (Scene Editor + play window) with screenshots at
   checkpoints, so UI flows are deterministic instead of human-clicked. Until built, private
   `sway-test` key/mouse injection, `ENGINE_DEBUG_*` startup hooks, and `scripts/shot.sh` are the
   available pieces; see `docs/editor-guide.md`.
3. **Game input harness — implemented.** `--auto-inputs <jsonl>` (fixed-step input timeline) and
   `--input-fifo <path>` drive the real `InputLatch`/`GameSession`/render loop of `--play`; details
   and key names in `docs/editor-guide.md` ("Play-window test inputs"). Use these for scripted game
   playtests and capture/read screenshots at key moments; headless probes alone are not a visual
   playtest.
4. **Fresh screenshot review — required for visual/UI changes.** Never trust cached or
   `--select`ed views: capture a fresh Game-sub-mode/Simulation screenshot in a private
   invisible `sway-test` session (`scripts/shot.sh <scene3d|scene2d|data|fullscreen>`, or
   `sway-test run -b ./target/debug/demo ...`), then inspect it. Room/wall check: continuous walls
   at all four corners, top/bottom horizontal, rotated sides vertical, zero gaps; doorway filled by
   its closed door; visual world bounds equal the physical collider AABB (inverse-rotate collider
   bounds before fitting a rotated visual — never double-rotate). Reference pairs:
   `docs/testing/game/screenshots/room-wrong-example.png` vs `room-correct-example.png`; details in
   `docs/editor-guide.md` "Room/wall verification". Never open a GUI on the user's desktop.

## Regression & reporting rules

- Reproduce a reported bug; add a failing automated test (behavior probe for physics/mechanics,
  `--ui-script`/`--auto-inputs` for input/UI, headless CLI test for data/format) and confirm it
  fails for the right reason before fixing. No fix is claimed without test + visible evidence.
- Record evidence: command, date/state (entity count/state hash), exact numbers, PASS/FAIL, and
  screenshot path. Wrong/broken captures are kept only as intentionally labelled `wrong` examples.
- When a human finds a bug the automation missed, add the missing probe/UI script and row/status
  update to the matrix here.

## Automation matrix / asset coverage

Current counts: **42 assets / 239 parts / 6184 tris / 17730 verts**; **8 scenarios / 96 asset
refs / 0 unused / 0 problems**; `game_demo` **125 entities / 12 asserts**; `assets_playground`
**41 entities / 5 asserts**; `data/demo` store **40/40** verified.

| Area / assets | Behavior / headless probe | Scripted UI/input | Visual evidence | Status / owner |
|---|---|---|---|---|
| Core physics, colliders, contacts, ramp, stairs, mechanics (elevator, conveyor, door trigger, seesaw, mud) | Unit tests + scenario asserts; more per-asset probes expanding | `--ui-script` planned | fresh game screenshot when visual | Partial — expanding (D) |
| Rooms/walls/doors (`wall_tall_1m`, `room_door`, `physics_door`, `mechanics_door`, `door`) | Sealed-room/door tests landed (`game_demo` room/doors, closed-block, E-open/interact; open-door visual known broken) | `--ui-script` planned | room-wrong vs room-correct refs; fresh Game-sub-mode shot mandatory | Partial — D+B (door open visual open) |
| Bridges, moving/elevator platforms, conveyor, seesaw, mud pads | Tests landed: elevator/conveyor/ramp, bridge deck+rails + high-bridge underpass, moving platform X, seesaw weight tilt, mud slowdown | `--ui-script` planned | fresh game screenshot | Tests landed — D |
| Grab/carry/throw all shapes, `E` priority | Generic non-cube carry + `max_carry_size` eligibility + `E` priority (place→grab→door) tests landed | `--auto-inputs`/`--input-fifo` available | play-window shots | Tests landed — D |
| All 42 assets; `game_demo` + `assets_playground` entities | manifest/file verifies + renderer part/tri pins; collider==visual world bounds for every entity queued | `--ui-script` planned | curated screenshots in `screenshots/` | Partial — B |
| Game controls/Shift/carry/objective | headless `play` + game tests | `--auto-inputs`, `--input-fifo` implemented; `--ui-script` planned | play-window shots | Mostly implemented; UI script B |
| Scene Editor (select/drag/marquee/snap/undo/Save As/validation/Debug) | engine-app unit tests; `ENGINE_DEBUG_*` hooks | `sway-test` now; `--ui-script` planned | fresh Scene Editor screenshots | Partial — B |
| Data mode / Storage+Analysis | headless record/runs/dataset/stats/verify/analysis tests | n/a (headless) | Data screenshots via `shot.sh data` | Existing |
| Simulation test bench (impulse/teleport/spawn/reset) | **required, not built** — D core helpers + headless hooks | **required** — B Debug window/test controls | fresh Simulation screenshots | Planned (queued) |

**Simulation test bench requirement:** Simulation has no game controls, so it is not manually
testable today. Needed: deterministic Debug/test tools (core helpers + Debug window/CLI) to apply
impulses, set velocity/speed/size, teleport to `[[locations]]`/coordinates (resetting velocity),
spawn/remove/reset entities, and step N fixed steps in Simulation — for both human/AI probing and
automated probes. Current Debug window stage 1 only focuses the camera/reads info. Queued as
D (core helpers) + B (Debug/test UI).

## `scripts/verify-all.sh` — safe baseline

Run from the repo root (never opens a GUI):

```text
./scripts/verify-all.sh
```

Order: 1) `cargo test --workspace --no-fail-fast`; 2) `headless check` + `headless run --steps 120`
for every `scenarios/*.toml` except `*.game.toml`; 3) `headless assets . --verify --json`;
4) `headless verify data/demo --all` if `data/demo` exists (otherwise `[SKIP]`). It prints per-item
PASS/FAIL/SKIP lines and a summary, and exits nonzero if any executed check fails. Latest
baseline (2026-12-27): `PASS=19 FAIL=0 SKIP=0` — scenarios 8/8 run, assets verify ok (42/8/96),
`data/demo` 40/40; `cargo test --workspace` 456 passed / 0 failed across 26 targets. Details:
[`reports/2026-12-27-verify-all.md`](reports/2026-12-27-verify-all.md). Earlier 13:49 snapshot
(5 transient pin failures while Rust was mid-edit) is kept as historical
[`reports/verify-all-baseline.md`](reports/verify-all-baseline.md).

## Evidence: per-mode directories

Test evidence is split by sub-mode; working captures stay in `.opencode/artifacts/` untouched.

- `docs/testing/game/` — Game sub-mode evidence (`game_demo`/play window): `screenshots/`,
  `reports/`, short guide `game/README.md`.
- `docs/testing/simulations/` — Simulation sub-mode evidence (`assets_playground`, physics,
  mechanics, stairs, demo): `screenshots/`, `reports/`, short guide `simulations/README.md`.
- `docs/testing/reports/` — cross-mode baseline reports (`2026-12-27-verify-all.md` latest; `verify-all-baseline.md` historical).
- Each mode's `screenshots/` holds only curated, current/correct shots copied from
  `.opencode/artifacts/`; naming `<feature>-<state>.png`. Regression references use
  `<feature>-wrong-example.png` vs `<feature>-correct-example.png` and always keep the labelled
  intentional-wrong pair. Mode-specific reports go in that mode's `reports/` as
  `YYYY-MM-DD-<area>.md` with command(s), date, scenario/state hash, exact counts, PASS/FAIL and
  screenshot links; do not overwrite historical reports.
- Adding evidence: capture fresh shot in private `sway-test`, save working file under
  `.opencode/artifacts/`, copy the curated current/correct one into `game/screenshots/` or
  `simulations/screenshots/`, then update that mode's README/index below.

### Game screenshots (`game/screenshots/`)

| File | Shows | Source / state |
|---|---|---|
| `room-wrong-example.png` | **Intentional wrong** room: gapped/misplaced walls (pre-fix) | from `game-32x32-room-ne.png` |
| `room-correct-example.png` | Correct sealed room, four continuous walls | from `game-32x32-room-nw.png` (125 entities) |
| `game-32x32-room-nw.png` | Current NW room in Game sub-mode | `.opencode/artifacts/game-32x32-room-nw.png` |
| `game-32x32-world.png` | 32×32 Game world overview | `.opencode/artifacts/game-32x32-world.png` |
| `debug-window-game.png` | Debug window stage 1 (Locations/Info/Camera) in Game sub-mode | `.opencode/artifacts/debug-window-game.png` (125 entities; current `game_demo` hash `2c5201b4deb745b6`; capture predates latest edits at `625f5aa247e95a38` — recapture pending) |
| `door-room-closed.png` | Room doorway with door closed (fills opening) | `.opencode/artifacts/door-room-closed.png` (tick 108) |
| `door-room-open-away.png` | After `E` toggles `room_door` open (collision passable); **known issue: open-door visual still renders closed** (metadata 90° `open_dir = "-Z"`; do not claim fixed) | `.opencode/artifacts/door-room-open-away.png` (tick 90) |

### Simulation screenshots (`simulations/screenshots/`)

| File | Shows | Source / state |
|---|---|---|
| `default-simulation-assets-playground.png` | Default Simulation workspace (`./run.sh` no-arg) with `assets_playground.toml` | `.opencode/artifacts/default-simulation-assets-playground.png` |

No standalone current Shift/elevator/picking verification screenshot existed in `.opencode/artifacts/`
at this baseline; capture and add one under the matching mode when those flows are next verified.
