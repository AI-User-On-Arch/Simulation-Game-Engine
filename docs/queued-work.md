# Queued work

Agreed implementation items queued **now / next** — in progress or scheduled, **not yet
implemented**. Postponed / not-useful-now items live in `docs/delayed-work.md`. Current
implementation is described in `README.md`, `ARCHITECTURE.md`, and the other `docs/` guides.
Every unchecked item is queued/planned and not implemented. Work is deleted from this list
as soon as it lands/is done; the Docs worker periodically audits after several
items/batches and prunes completed items so only the remaining/active queue stays. If a
worker is already working on a similar/same task or area, related new work (especially
bugs or implementations needed now) goes directly to that worker — not into this queue;
changes needed for a worker's current work go there too. Unrelated new feature
ideas/refinements go here and are dispatched when a worker is free/finishes its current
slice.

**Pause does not mean Stop (worker lifecycle).** Pause stops active worker work and private
test jobs and cleans up (`sway-test`, play windows, auto-build watcher) while keeping worker
sessions alive/warm; keep `harness_keepalive` running — never pause/stop/prune/delete it or
workers unless the user explicitly says Stop/end. On Start/Resume after a pause, continue
the same worker sessions (no prune/recreate unless the user explicitly says stop or a
session is truly gone).

## D — core / scenario / physics / game / headless / scripts

- [ ] **Testing overhaul (D): mechanics conformance suite** — per-asset/mechanic headless behavior probes with real-physics assertions (collider/visual world bounds match, rooms sealed, door closed-block/E-open/90°/away, bridge deck+rails, elevator/moving platform/conveyor, seesaw tilt, mud slowdown, grab/carry all shapes, stairs/ramp); failing regression test first for reported bugs. Layering/matrix: `docs/testing/README.md`.
- [ ] **Testing overhaul (D): Simulation test bench core helpers** — deterministic test tools for Simulation (no game controls): apply impulse/set velocity/speed/size, teleport (resetting velocity), spawn/remove/reset, step N for manual/AI and automated probes; headless hooks as useful.
- [ ] Directional push (conveyor/current/wind) composes additively with walk/run input
  (idle carried, with-push faster, against-push slowed, sprint resists/advances slowly,
  max-speed cap, deterministic).
- [ ] Teleport/debug helper for play-window `[[locations]]` teleports (resets velocity).

## B — engine-app / render

- [ ] **Door open visual (known bug, do not claim fixed):** open door still renders closed; metadata is `open_angle_deg: 90` / `open_dir: "-Z"` and collision opens/passes; fix visual rotation (no double-rotate) + evidence.
- [ ] **Data UI redesign: Storage visual redesign + Analysis polish (near-future; do NOT start until B finishes its current bug/gizmo/lag queue)** — reference `.opencode/artifacts/data-ui-review.md` and `docs/testing/`. **Storage** is too text-heavy/undifferentiated: restructure for visual scanning — clear navigation vs stats vs content hierarchy, compact KPI cards (counts), grouped left nav/smart views with counts/dots, collapsible facets/needed, runs/datasets as clean rows/table columns with short primary title + muted metadata chips (not paragraph lines), type/source/outcome badges/dots using Look B palette (yellow only top-level/primary; orange/warm-red/purple/neutral accents), consistent spacing/cards; detail-on-open or right detail panel; reduce wording, keep all functionality/search/export. **Analysis polish**: consistent card headers, clearer plot/export cards/empty states, legend/tooltip consistency; preserve read-only/zero-copy.
- [ ] **Testing overhaul (B): `--ui-script` input harness** — scripted pointer/keyboard events through the real app path (Scene Editor + play window) with screenshots/assertions; complements `--auto-inputs`/`--input-fifo`.
- [ ] **Testing overhaul (B): visual/collider bounds conformance test for all `game_demo`/`assets_playground` entities** — assert visual world bounds == physical collider AABB (inverse-rotate before fitting rotated visuals; room/wall check) for every entity.
- [ ] Debug window dedicated tests/verification + play-window location teleport UI once
  the core helper exists.
- [ ] App/playtest updated pins/tests for the enlarged layout/hashes.
- [ ] Rerun/review full-world Game screenshot after the layout lands.
- [ ] Recheck the user's specific reported wall collision if the location is given.
- [ ] Verify object snapping etc. once the layout is stable.
- [ ] Queued scene-making: transform gizmo + align/distribute.
- [ ] Queued scene-making: collider/trigger overlays + link picker.
- [ ] Queued scene-making: world settings (X/Z extents/floor/ceiling/gravity/lighting) +
  spawn/objective markers.
- [ ] Queued scene-making: wall/room drawing tool + prefab/template library.
- [ ] Queued scene-making: asset palette thumbnails/search.

## Docs

- [ ] **Testing overhaul (Docs-Testing): periodic UI audit/coverage** — periodic scripted/screenshot UI audit across Scene Editor/play window/Data mode + Simulation test-bench gaps; keep `docs/testing/README.md` matrix, `docs/testing/reports/` and screenshot index current; report findings.
- [ ] Prune this queue periodically after completed batches.

Deferred/postponed items (incl. fluid/gas unless started) stay in `docs/delayed-work.md`.
