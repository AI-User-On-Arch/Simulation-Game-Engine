# Graphical_Simulation — AI-first simulation & game engine

Graphical_Simulation is a deterministic, data-driven Rust simulation/game engine for Linux.
A plain-text TOML **scenario file is the single source of truth**; the core is headless,
fixed-timestep and reproducible.

**AI-first:** AI authors and iterates scenarios, data, assets and tests through headless,
machine-readable tools (the `headless` CLI, TOML manifests, `scripts/verify-all.sh`). The
windowed app is the human-facing layer for visual review, override and correction: **Scene
Editor**, **Game** play window and **Data** mode (Storage/Analysis).

## Features

- **Scenarios & physics**: deterministic TOML scenarios (kinds, entities, groups, spawn rules,
  asserts, `extends`), AABB/sphere/capsule collision, ramps, stairs, doors, elevators,
  conveyors, seesaws, mud pads, bridges, triggers and game controls.
- **3D assets**: 42 procedurally generated low-poly assets with JSON/GLB manifests and clip
  animations, loaded by the wgpu renderer.
- **Windowed app**: Scene Editor (`Edit`/`View`, picking, snapping, transforms, undo/redo,
  Save/Save As, validation, Debug window), `Simulation`/`Game` modes, play window with
  Shift run, jump, carry/throw and controls overlay (`F1`).
- **Data Storage/Analysis**: collect runs, curate versioned datasets, run experiments/sweeps,
  verify stores, export JSONL/CSV, write zero-copy `Export for Analysis` reference marks and
  inspect read-only plots; `data/demo` is a generated demo store.
- **Testing**: workspace tests, headless behavior probes, game input harness
  (`--auto-inputs`/`--input-fifo`), private `sway-test` screenshot checks and the safe baseline
  `./scripts/verify-all.sh` (reports in `docs/testing/reports/`).

## Requirements

- Linux with a Vulkan-capable GPU/driver (wgpu/Vulkan via winit + egui/eframe)
- Rust stable toolchain (Cargo workspace)
- Optional: headless Blender only to regenerate assets (`scripts/blender_*.py`)

## Quick start

```bash
./scripts/build.sh                 # compile release app -> target/release/demo
./run.sh                           # Scene Editor, default Simulation assets_playground.toml
./run.sh --game                    # Game sub-mode: game_demo.toml + sidecar
./run.sh --play scenarios/game_demo.toml   # clean play window directly
./run.sh --data --data-dir data/demo       # Data mode (generated demo store)
./run.sh scenarios/physics_demo.toml       # explicit 32x32 physics arena
./scripts/verify-all.sh            # headless baseline: tests, scenarios, assets, data/demo
```

`./run.sh` never compiles; only the user launches the GUI on the desktop. Headless commands:
`headless schema|check|run|record|runs|dataset|stats|verify|sweep|play` (see
`docs/ai-authoring.md` and `docs/data-collection.md`).

## Repository layout

| Path | Purpose |
|---|---|
| `crates/` | Workspace crates: core, data, sweep, game, env, render, app, `sim-food` |
| `apps/` | `headless` CLI and `demo` windowed app |
| `scenarios/` | TOML scenarios and `.game.toml` sidecars |
| `assets/` | Generated `sim-asset-v1` JSON/GLB assets and `manifest.json` |
| `data/demo/` | Generated demo store (runs, experiments, datasets, Analysis marks) |
| `scripts/` | Build, watcher, screenshot, Blender asset and data/verify scripts |
| `docs/` | Guides, testing evidence/reports and project rules |

## Documentation

- [`docs/project-reference.md`](docs/project-reference.md) — full moved project reference
- [`ARCHITECTURE.md`](ARCHITECTURE.md) — architecture, scenario format, core simulation, UI rules
- [`AGENTS.md`](AGENTS.md) — project rules and worker workflow
- [`docs/ai-authoring.md`](docs/ai-authoring.md) — scenario schema, physics, controls, CLI
- [`docs/editor-guide.md`](docs/editor-guide.md) — Scene Editor, Data mode, play window, visual checks
- [`docs/data-collection.md`](docs/data-collection.md) — collection, sweeps, datasets, stats
- [`docs/testing/README.md`](docs/testing/README.md) — test layers, matrix, evidence and baselines
- [`docs/queued-work.md`](docs/queued-work.md) / [`docs/delayed-work.md`](docs/delayed-work.md) — planned/deferred work
- [`assets/README.md`](assets/README.md) — asset pipeline, manifest files and conventions
