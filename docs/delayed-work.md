# Delayed work

Delayed work: things that are not useful to do right now, or are hard to design/decide
before other pieces are done — intentionally postponed and **not implemented yet**. Each
item is marked planned/deferred; current implementation is described in `README.md`,
`ARCHITECTURE.md`, and the other `docs/` guides. For items actively queued/next (in
progress or scheduled, also not yet implemented) see `docs/queued-work.md`.

## UI / Scene Editor

- **Optional extra openable windows — planned — not implemented.** Extra windows that can optionally be opened alongside the editor (beyond the existing Play window).
- **Left/bottom Scene panel evolution — planned — not implemented.** Future evolution of the left `OBJECTS` panel and the bottom panel (no specific design finalized).
- **On-demand / hidden help system — planned — not implemented.** Explanations live in docs for now; an on-demand hidden help/explain system in the editor is not built.
- **AI-assisted iterative scene generation — planned — not implemented.** Guiding principle: the engine should work **mostly with AI** — the user describes in natural language what should be inside a space/scene and the AI generates/iterates content, simulations, and scene work through the engine's tools/scenario/headless/preview/validation — while the human has **some tools** to intervene (correct the iteration process, fix parts, add/remove things here and there) during/after iteration and have the AI continue refining, rather than doing everything manually.
- **Scene Editor spawn-rule editor — parked — not implemented.** The bottom `Not in development yet` section shows a parked placeholder (`+ Add spawn rule`, per-rule kind/count/region/distribution/overrides); it is not active and depends on the spawn-rules redesign below.

## Data / Analysis

- **AI-native data research/usability — planned — not implemented.** Extend the headless/API layer so AI can immediately query/filter/search runs, datasets, versions, splits/slices/tags/scenarios, retrieve/export selected records, stats and plots, and compose analyses programmatically via structured query/response contracts (scriptable retrieval of exactly the needed data). Starting point: existing headless CLI (`runs`, `dataset`, `stats`, `record`, `verify`, `sweep`; `docs/data-collection.md`). Manual Storage/Analysis UI must work first (current priority).
- **Trajectory preview — planned — not implemented.**
- **Slice editor — planned — not implemented.**
- **Run label editing — planned — not implemented.**
- **Run comparison — planned — not implemented.**
- **Extra visualizations / plots — planned — not implemented.** Beyond the implemented plot kinds.
- **Redesign the generated Analysis `Entities over time` plot — planned — not implemented.** It currently mostly repeats constant entity counts and communicates little useful information; rethink what it should show (e.g. meaningful count changes/spawn-despawn, moving vs resting vs carried, per-type counts, or a clearly defined metric/legend) so it tells the viewer something actionable. Clarifying/renaming the plot is also open; keep current behavior until implemented.
- **GUI sweep trigger — planned — not implemented.** Sweeps run through CLI `headless sweep` only.
- **Extended capture — planned — not implemented.** Rewards, `done` flags, more event kinds, parameters, frames; interactive human-demo capture / interactive recording.
- **Configurable sampling — planned — not implemented.** Every-N-steps sampling exists; event-triggered sampling and slices are not built.
- **More run/session sources — planned — not implemented.** Randomized variants and RL rollouts.
- **Dataset cleanup — planned — not implemented.** Dedupe and richer coverage statistics/labels (all 5 dataset kinds over state-only records exist today).
- **Parquet/Arrow export — planned — not implemented.**
- **Ingest training results into Storage — delayed — not implemented.** Later, bring metrics/evaluations from external training runs into Storage alongside simulation/game data so Analysis can relate training outcomes to the datasets; training still happens outside the engine (the engine never trains).
- **Refresh `data/demo` after scenario changes — deferred — not implemented.** The demo store is generated from current scenarios; regenerate it when scenarios change.
- **Simulation-dependent example stats — deferred — not implemented.** E.g. collision counts wait until an example simulation exists.

## Engine / Physics / Game

- **Spawn-rules redesign (`[[spawn]]` bulk-generation) — deferred — not implemented.** Current model (`kind`, `count`, `region`, `distribution`, `overrides` from seed) works for now; the user dislikes it and the redesign is deferred to a late build phase (approach undecided). Current format stays valid and must not change until then.
- **Realistic carry/throw physics — planned — not implemented.** Current carry/place (`E`) and throw (`5`) are kinematic positions/velocities with no physics impulses.
- **Stairs collider refinement — planned — not implemented.** Per-step stairs collision is already built via `collider_boxes` (generated from the `stairs` asset `collider_steps`); sloped or otherwise smoother stair colliders are not built.
- **More behaviors / kinds — planned — not implemented.** Forces, links, domain entities.
- **Dynamic balls — planned — not implemented.** Sphere assets/kinds with sizes and materials, plus rolling/bouncing/collision tests.
- **Elevated bridge access/fall-off — planned — not implemented.** `bridge_high` deck (1.2 m top) with rails + under-deck block exists; stairs/ramp access and fall-off tests are not built.
- **Rotating platforms — planned — not implemented.** Kinematic rotation carrying riders/obstacles; needs oriented/rotating collision support.
- **Sliding doors — planned — not implemented.** Schema has `open = "slide"`; a sliding-door asset and scenario use are not built.
- **Lever/switch toggles — planned — not implemented.**
- **Spring / bounce pads — planned — not implemented.**
- **Key / locked doors — planned — not implemented.**
- **Breakable crates/walls — planned — not implemented.**
- **Hazards / spikes / moving obstacles — planned — not implemented.**
- **Spawners / launchers / projectile emitters — planned — not implemented.**
- **Collectibles / targets / checkpoints — planned — not implemented.**
- **General dynamic-body pivot/hinge constraints (beyond static seesaw planks) — planned — not implemented.**
- **Material pads (ice, rough, bouncy) — planned — not implemented.**
- **Wind zones/forces — planned — not implemented.** Wind is moving gas/flow: a directional force zone (not the only gas; see Gas).
- **Water — planned — not implemented.** First pass: still or nearly still water bodies only (pools/lakes/containers, fixed surface, no flow/waves yet) with buoyancy/drag/submerged detection and basic wade/swim/float/sink. Moving water, currents, waves, spray and full fluid dynamics are deferred to a later phase (SPH/grid).
- **Gas — planned — not implemented.** Planned gas volume types with behaviour/properties: light/rising gas (buoyancy, lifts), dense/heavy gas (sinks, higher drag), fog/smoke (visual/particles, transient sources), steam (vents/transient), toxic/hazard gas (events/damage later), flammable gas (with future fire/explosion). Per-type density/drag/buoyancy/hazard fields; static gas pockets may not move. Diffusion/pressure/advection later.
- **Environment objects — planned — not implemented.** Trees (trunk + canopy; visual/collision obstacles first, sizes/variants; wind sway/flammable/breakable/wood later), rocks/boulders, bushes/grass (visual), fences/hedges, signs. Deterministic Blender assets, used in built scenes.
- **`sim-food` `Scenario` `run` reports + hash regression checks — planned — not implemented.**

## Assets

- **Asset palette browser with thumbnails + search — planned — not implemented.** A later alternative to the `Assets folder` path for large asset libraries (~500 assets): per-asset list with actual image thumbnails and search. Current Scene Editor palette has only `IN SCENE` (search + click/drag spawn) and the large `Assets folder` open-path button, with no per-asset add list.

## Tooling / Integrations

- **Python bridge — planned — not implemented.** `pyo3` + `maturin` over `engine-env`.
- **Profiling scene + evidence-based raw-Vulkan decision — planned — not implemented.** A direct Vulkan swap is a contained future option only if profiling justifies it; wgpu types stay inside `engine-render`.
- **Extra render backends — planned — not implemented.** Only on concrete need.
