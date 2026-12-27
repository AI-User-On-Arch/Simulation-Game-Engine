# Project rules — Graphical_Simulation (AI-first Rust simulation engine)

- **Never open a GUI window on the user's desktop during automated verification.** The
  windowed app pops up on the user's screen; workers/automated checks must normally
  verify with `cargo build`, `cargo test`, and headless/CLI commands
  (`scripts/check.sh ...`, `headless schema|check|run|record|runs|dataset|stats|sweep`).
  Private GUI verification IS allowed via `sway-test` (throwaway invisible sway session,
  never touches KDE): `sway-test start --size 1280x800` -> `sway-test run -b
  ./target/debug/demo <args>` -> wait ~3s -> `sway-test shot <out.png>` -> `sway-test msg
  kill` between states -> ALWAYS `sway-test stop` (verify `sway-test status`).
  `.opencode/checks.json` wraps these captures via `scripts/shot.sh <state>` (checks
  `scene3d`, `scene2d`, `data`, `fullscreen`). Only the
  user opens the app on the real desktop, via `./run.sh` (project root; also the Work
  Board RUN button). `./run.sh` never compiles: build first with `scripts/build.sh`
  (`--debug` -> `target/debug/demo`, `--workspace`); missing binary exits 1 with
  `not built yet: run scripts/build.sh first`.
- **Docs stay current.** `ARCHITECTURE.md` is the architecture source of truth and
  `docs/` holds the guides (`ai-authoring.md`, `editor-guide.md`, `data-collection.md`,
  `benchmarks.md`). Update them when code, formats, commands, or status change, and keep
  implemented vs planned clearly separated (mark planned items as not built).
- **UI design constraints are locked** (canonical list: `ARCHITECTURE.md` §7 "UI design
  constraints (locked)"). Scene Editor four-panel layout + fullscreen toggle, Data mode
  (no viewport, no collection UI; organization/analysis only), dark warm Look B theme
  (yellow `#FFC233` with dark `#1C1A17` INK text; orange `#FF8A3D` and warm red `#EF5B5B` are ordinary accents alongside it; pure red `#FF0000` ONLY for errors/failures; warm neutrals elsewhere), and no explanatory prose in normal UI
  (explanations live in docs; on-demand help is planned). Do not change layout or theme
  unless the user explicitly asks.
- **AI-facing interface is machine-readable:** headless CLI (`schema`/`check`/`run`/
  `record`/`runs`/`dataset`/`stats`/`sweep`), scenario/run/dataset/experiment manifests, and
  `EngineEnv::description()`. GUI panels (including the bottom info strip) are
  human-facing only; the AI does not depend on them.
- **No domain logic in `engine-core`.** It is a generic, deterministic, headless core
  (fixed timestep, seeded RNG, scenario TOML). Domain crates (e.g. `sim-food`) sit on
  top; rendering/window code stays in `engine-render`/`engine-app`. Data collection is
  engine/headless code, never a GUI feature.
- **Scenario file is the single source of truth**; prefer config/data changes over new
  code, and keep simulation reproducible (same scenario + seed => same state hash).

## Blender / asset jobs (user rule)

- Before dispatching any Blender/asset job, define its **scope**: exact asset list,
  tri/part budget, animation frames/keyframes, export formats (`json`/`glb`/`blend`),
  dimensions/pivot/orientation, and target paths.
- Define a **step budget** up front (max tool runs/iterations); token usage is
  measured/reported ONLY when the user explicitly asks — workers must not query the
  session DB or report tokens otherwise.
- Always use **scripted headless Blender**: `blender -b --python scripts/blender_assets.py`;
  extend the script deterministically instead of ad-hoc exploration/GUI work.
- Keep preview checks minimal (manifest hashes, bounds, tri/keyframe counts); no
  open-ended render iteration.
- Stop and ask if scope grows beyond the stated list rather than iterating.
- Assets are documented in `assets/README.md`, `ARCHITECTURE.md` §4/§9, and
  `docs/ai-authoring.md` ("3D assets").

## Worker workflow

- **Worker anchors + temp specialists (user rule).** Keep two warm anchor workers:
  **B** (app/render) and **D** (core/physics/game) — they keep their session context.
  Bounded isolated jobs (docs batches, Blender single objects, audits) run in a fresh
  temp specialist session with a tight scope, explicit budget (tool runs/iterations; no
  token measurement unless the user explicitly asks), and report back — but only when
  the user explicitly said to spawn that session; otherwise reuse an existing idle
  worker. **NEVER spawn a new worker/temp session, and NEVER delete or archive any
  worker/temp session, unless the user explicitly says to do that.** A worker being
  unreachable or the cap being full is not permission: stop and ask; never infer
  permission from a task needing that role. Each dedicated worker stays on its own
  area: Blender worker only Blender/assets jobs (never use it for deletes, cleanup,
  docs or other work); the Docs worker only does docs jobs (never code, assets, cleanup, deletes or other work); B app/render; D core/physics/game.
  Workers compact (64k window / keep 6000 / buffer 8000; the 1M orchestrator never
  compacts), so temp specialists stay alive after reporting and are reusable for
  follow-ups; cap at 4 live workers and reuse idle ones. Prefer this over growing
  anchor context for one-off jobs. Token usage is measured/reported ONLY when the
  user explicitly asks; workers must not query the session DB or report tokens
  otherwise.
- **Mid-work requests: related/needed work goes direct, unrelated ideas queue.** If a
  worker is already working on a similar/same task or area, send related new work
  (especially bugs or implementations needed now) directly to that worker — do not sit
  on it in the queue; likewise send changes needed for a worker's current work (e.g.
  affects the same schema/tests/pins) directly. Unrelated new feature ideas/refinements
  go to `docs/queued-work.md` and are dispatched when a worker is free/finishes its
  current slice. Keep queued items pruned when done.
- **Verification scope (user rule):** every change gets unit tests + build. For any game/mechanics/UI change, ALWAYS actually run the real play window and LOOK at it before claiming fixed: prefer real key injection (`wtype`) in a private `sway-test` session; when input injection is unavailable (sway seat `caps=0`), use the play window's `--auto-inputs <jsonl>` timeline (drives the real `InputLatch`/`GameSession`/render loop per fixed step) and capture + READ screenshots at key moments (run, jump apex/land, carry/carry_run, throw, stairs_up/down, ramp, controls overlay); headless `GameSession` probes/unit tests alone are NOT a playtest; report what was visibly observed vs unit-tested.
- **Testing regression rule:** every user-reported bug becomes a failing automated regression test first (headless behavior probe or `--ui-script` UI script); no fix is claimed without test + visible evidence. Layers, matrix, Simulation test-bench needs and evidence conventions: `docs/testing/README.md`; safe baseline `./scripts/verify-all.sh`.
- **Room/wall check:** a room = four continuous walls meeting at corners (top/bottom `-`, sides rotated 90° render `|`, zero gaps; closed door fills its opening; closed room blocks a body inside); physics ignores `rotation`, so visual world bounds must equal the physical collider AABB (inverse-rotate collider bounds before fitting rotated visual — never double-rotate). Verify with a fresh Game-sub-mode screenshot + physical enclosure probe; refs `docs/testing/game/screenshots/room-wrong-example.png` vs `room-correct-example.png` (Game evidence in `docs/testing/game/`, Simulation evidence in `docs/testing/simulations/`) (`docs/editor-guide.md` "Room/wall verification", `docs/testing/README.md`).
- For a single object/asset/prop addition only verify that object (load/render/its own test) — no full-game playtest. Never claim anything fixed without evidence matching this scope.
- Docs passes stay rare and tight: never read whole doc files; use `grep -n` + a narrow read
  (<=~120 lines) around the given anchor.
- Apply all changes in ONE scripted multi-replace tool call (python/sed); one grep
  verification; report <=4 lines.
- Aim for <=4-5 model calls and a few thousand read tokens per docs batch (orchestrator
  supplies exact files/anchors/values).
- When touching a doc, trim verbose/duplicated text to shrink total docs size over time.
- After substantial docs accumulation or compaction (rare, not every change), do a FULL
  accuracy check of docs against code/tests/scenarios in an anchor (D or B): verify demo
  entity counts/hashes, CLI flags, API/helper names, file paths and rules; list findings as
  `file:line — inaccuracy — evidence` (e.g. from `headless run`/grep), then apply all
  corrections in one pass (temp sessions stay alive and reusable).
- Keep working continuously: the default is that every worker is on its next agreed
  implementation slice; idle only when (a) many large changes were just made and the user
  needs to review them first, or (b) the next implementation has not been discussed or
  decided yet.
- **Empty worker reply rule.** If a worker returns no response / "Response remained empty
  after two continuations", assume it hit its output token limit while planning (not a dead
  session): do not retry the same large prompt — ask it briefly and split the task into
  small single-step prompts (especially D: one file/step per run).
- Optional background auto-builder while workers edit: `nohup scripts/auto-build.sh
  >/dev/null 2>&1 &` (every 60s; `--interval S`, `--debug`, `--idle-exit MINS`,
  `--once`; never launches the GUI). It rebuilds via `scripts/build.sh` when sources
  change, logs to `/tmp/opencode/engine-autobuild.log`, skips if cargo is locked, and
  exits cleanly on SIGINT/SIGTERM; stop with `pkill -f scripts/auto-build.sh`.
- **Pause/stop rule (user rule).** **Pause does not mean Stop.** On pause: stop active
  worker work and private test jobs — `pkill -f scripts/auto-build.sh`, stop `sway-test`
  sessions, close spawned play windows — and leave the tree compiling/clean (no
  half-applied edits; report failing checks), but keep worker sessions/context alive and
  warm; keep `harness_keepalive` running — never pause/stop/prune/delete it or workers unless
  the user explicitly says Stop/end.
- **Start/resume rule (user rule).** On start/resume, check state first: after a pause
  just continue the same worker sessions (no prune/recreate unless the user explicitly
  said stop or a session is truly gone). Restart the
  auto-build watcher (`nohup ./scripts/auto-build.sh >/dev/null 2>&1 &`, record the PID
  from the log), ensure `target/release/demo` is fresh (run `scripts/build.sh` or let the
  watcher tick rebuild; verify log/mtime), and confirm each worker is on its assigned
  task.
- As soon as a worker reports, hand it the next agreed slice from the roadmap.
- Every landed feature gets documented promptly (keep `ARCHITECTURE.md` and `docs/`
  current); record deferred/open items explicitly instead of guessing.
