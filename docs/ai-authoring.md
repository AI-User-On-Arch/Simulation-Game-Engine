# AI authoring guide — scenarios as TOML

The scenario file is the single source of truth: code holds behavior, the file holds the
scene. UI controls/editor: `docs/editor-guide.md`; data system: `docs/data-collection.md`;
assets: `assets/README.md`.

**The engine is AI-first:** AI authors, edits and iterates scenarios, data, assets and tests
through the headless/machine-readable CLI and manifests. The GUI/visual tools are human-facing
for review, visual override, correction and manual intervention — not the primary authoring path.

## 1. Get the schema first

```text
scripts/check.sh schema                  # or: cargo run -q -p headless -- schema
```

Prints `engine_core::scenario::schema()` — generated from the real built-in kinds, params and limits, so it cannot drift from code; treat it as truth (unknown keys rejected). All top-level keys optional, defaults: `extends` (path, relative to extending file, depth <= 16, cycles rejected); `seed` u64 42; `fixed_dt` f32 (0,1] 1/60; `half_extent` f32 (0,100] 1.0 (walls at ±half_extent); `gravity` [f32;3] each ±100, [0,-9.81,0] (units/s²); `damping` 0..=10 default 0 (`v *= 1/(1+damping*dt)`); `restitution` 0..=1 default 0.8; `friction` 0..=1 default 0 (frictionless); `substeps` u32 1..=16 default 1. Limits: total entities (explicit + spawned) <= 16384; spawn `count` 1..=16384. `gravity`/`damping`/`restitution`/`friction`/`substeps` apply only to `physics`/`static` kinds. Tables/arrays: `[kinds.<name>]`, `[[entities]]`, `[[groups]]`, `[[locations]]`, `[[spawn]]`, `[[asserts]]`.

## 2. TOML structure

### Kinds and parameters

```toml
[kinds.<name>]
behavior = "bounce" | "physics" | "static"   # required for new kinds
shape = "sphere" | "box" | "cube" | "octahedron" | "cylinder" | "cone" | "capsule" | "torus" | "icosahedron" | "dodecahedron" | "pyramid"   # optional
asset = "<name>"                             # optional visual-only metadata (see 3D assets)
params = { size = { type = "f32", default = 0.05, min = 0.01, max = 0.2, unit = "world units" } }
# table form: [kinds.<name>.params.<p>] with type/default/min/max[/unit]
```

Built-ins (always available): `particle` (`bounce`; `size` 0.005..=0.25 default 0.045; `speed` 0..=10 default 0.6); `ball` (`physics`; same ranges, size default 0.05); `obstacle` (`static`; size 0.005..=1.0 default 0.15). `[kinds.<name>]` entries add kinds or override built-in param defs. Physics kinds may declare optional params `friction` (0..=1), `restitution` (0..=1), `damping` (0..=10); static kinds `friction`, `restitution`.

- `[kinds.particle]` merges per param into the built-in; a new kind must declare every param it uses (`size`, `speed`): undeclared params use runtime fallbacks (`size = 0.05`, `speed = 0.6`) but cannot be set in `params`/`overrides` and are not range-validated; declared ones must be within `min..=max`, un-overridden ones use `default`.
- `shape`: selects collider + visual for `physics`/`static`: `box`/`cube` = AABB half-extent `size` collider (box mesh); all other shapes get sphere colliders and differ only visually (visual-only). Box/cube vs non-box changes physics/hashes; same-class and bounce-only shapes are hash-neutral; `bounce` ignores shape. `effective_shape()` fallback: bounce→cube, physics→icosahedron, static→box. Invalid fails at `kinds.<name>.shape`; inherited via `extends`; save round-trips; `schema` lists it (its generated comment calls shape visual-only, which holds only for non-box shapes).
- `asset`: visual-only, hash-neutral, ignored by physics/colliders; names from `assets/manifest.json` (see 3D assets; `schema` lists them). Lowercase letters/digits/`_ - / .` only, non-empty, no whitespace/`.`/`..` segments; error at `kinds.<name>.asset`; inherited via `extends`; `effective_asset()`.
### Explicit entities (`[[entities]]`)

`kind` (must exist), `position` [f32;3] each coord within `±(half_extent - size)` (effective size), optional `velocity` (omitted = deterministic random direction at kind `speed`), optional `rotation = [rx,ry,rz]` (visual Euler degrees, default `[0,0,0]`, each `-360..=360`; error field `entities.<i>.rotation[<axis>]`; ignored by physics/colliders/AABB; excluded from `state_hash`; omitted from saved TOML when zero), optional `params`, optional `collider_boxes` (static kinds only): list of `{ center = [x,y,z], half_extents = [hx,hy,hz] }` AABBs (center relative to entity position; positive finite half-extents; max 64; empty/omitted = base collider). Boxes replace the base collider as an ordered union (swept + discrete passes), one `StaticObstacle` per `(id, part)`; the field is not in `state_hash` itself but changes collisions/hashes when used. Errors at `entities.<i>.collider_boxes[...]`. Optional `collider_ramp` (static kinds only; error `entities.<i>.collider_ramp`): `{ axis = "x"|"-x"|"z"|"-z" (uphill dir), width, length, height }`, all positive finite; inherited via `extends`, listed in `schema`, save round-trips. Optional static mechanics fields (errors `entities.<i>.<field>`; schema/extends/roundtrip): `collider_arc` (`{ radius, thickness, height, start_angle, arc_deg }`: vertical shell centered at entity x/z, base `position.y - size`, angles deg from +X toward +Z), `conveyor` (`{ dir = "+z"|"-z"|"+x"|"-x", speed > 0 }`: top surface carries resting bodies), `trigger_door` (door entity index/name or `door:<index|name>`; pressed while a dynamic body rests on its top), `door` (`{ open = "swing"|"slide", interact = false }`: collision disabled while open, `Simulation::door_progress`; `interact = true` toggles open/closed via interact key/`Simulation::toggle_interact_door`), `elevator` (`{ axis = "x"|"y"|"z", range > 0, speed > 0, mode = "pingpong"|"loop", phase 0..=1 }`: kinematic platform, riders carried). Static entities: velocity omitted or `[0,0,0]` (error otherwise). Optional entity metadata: `name` (Option, trimmed <=64 chars, no control chars) and `tags` (unique <=16, each <=32 chars); hash-neutral; API `Scenario::set_entity_name`/`set_entity_tags`; edited in Configs.

### Entity groups (`[[groups]]`)

`{ name, entities[] }`: unique non-empty `name`; non-empty unique in-range explicit entity indices; at most one group per entity. Appends across `extends` (duplicate names rejected). Schema/extends/hash-neutral, ignored by simulation; field-path validated. Core helpers (`groups()`, `group_of_entity()`, `add_group()`, `remove_group()`, `rename_group()`, `ungroup()`) keep indices consistent on removal; `duplicate_group` is in `engine-app`. Editor outliner/group ops (`Ctrl+G`, `Ctrl+C`/`Ctrl+V`, `Shift+D`, `G`/`R`/`S`, `EntityEdit::Group`): `docs/editor-guide.md`.

### Named locations (`[[locations]]`)

Optional metadata `{ name, position, yaw? }`: unique non-empty trimmed `name` (1..=64 chars, no control chars); world `position` [x,y,z] each coord within `±half_extent`; optional finite `yaw` degrees (default 0); at most 1024. Ignored by simulation/physics/state hashes; appended on `extends` (duplicate names invalid); `Scenario::locations()`. Shown in the Scene Editor Debug window (`Go` focuses the camera; play-window teleport helper not built).

### Bulk spawn rules (`[[spawn]]`)

`kind`, `count` 1..=16384, `region`: box `{ type = "box", min = [x,y,z], max = [x,y,z] }` (inside ±half_extent, `min <= max`) or plane `{ type = "plane", axis = "x"|"y"|"z", at = f32, u = [lo,hi], v = [lo,hi] }` (`axis` fixed at `at`; `u` spans first remaining axis, `v` second, x→y→z order). `distribution`: `"uniform"` (default, scenario RNG) or `"grid"` (even lattice `ceil(count^(1/d))` per axis, first `count` cells x-major). Spawned entities get deterministic random directions at sampled `speed`. `overrides`: per param, literal f32 or `{ min = f32, max = f32 }` in range. Total explicit + spawned `<= 16384`; `scenarios/demo.toml` = 1 explicit + uniform box spawn 255 = 256. **Deferred redesign:** format stays valid; redesign delayed to a late build phase (see `docs/delayed-work.md`).
### Variants with `extends`

`extends = "base.toml"` inherits a base scenario (listed in `schema`).
- **Resolution**: relative paths resolve from the child file's own directory (each hop from its own file); absolute as-is; `Scenario::load(path)`/`check`/`run` resolve chains.
- **Errors**: missing base (`cannot read scenario file: ...`), cycles (`extends cycle detected: <path> -> ...`), depth > 16 (`extends depth limit (16) exceeded`), empty (`extends: extends must be a non-empty file path`); pathless `Scenario::from_toml_str` rejects (`cannot be resolved without a base directory`) — use `from_toml_str_with_base(source, base_dir)` or `load`.
- **Merge**: scalars `seed`, `fixed_dt`, `half_extent`, `gravity`, `damping`, `restitution`, `friction`, `substeps` inherit unless set in child (omitted ≠ default: any value incl. default allowed); `entities`, `spawn`, `asserts`, `groups`, `locations` append base then child; `kinds` merge per kind/param (override matching, add new).
- **Save keeps `extends`**: serializes back to child delta (`extends` + overridden scalars/kinds + appended entries) while merged lists start with base lists/kinds (append-only edits); removed/replaced inherited entries make `save`/`to_toml_string` write a full standalone snapshot and drop `extends` so reload matches; `scenario.extends` stays `Some("base.toml")`.
- Example: `base.toml` (seed 42, 6 spawned particles in `[-0.5..0.5]^3`); `variant.toml` beside it (`extends = "base.toml"`, `seed = 99`, 1 explicit particle, assert step 60 `entity_count eq 7`) → `check` OK 7 entities; `run --steps 60`: initial `e61480926aab5a1d`, final `34e62b0908d9ac3b`, asserts 1/1; saving keeps `extends` + child additions only.
## Physics (`behavior = "physics"` / `behavior = "static"`)

Built-ins: `ball` (`physics`; `size` = sphere radius or AABB half-extent for box/cube, default 0.05, 0.005..=0.25; `speed`), `obstacle` (`static`; default `shape = "box"` => AABB half-extent `size`, other shapes sphere; size default 0.15, 0.005..=1.0). Optional kind params: physics `friction` (0..=1), `restitution` (0..=1), `damping` (0..=10); static `friction`, `restitution`. Physics fields (inherited via `extends`, in `schema`; defaults/ranges §1): scenario value is the fallback, entity `params` override kind `default`, pair restitution = average. Fields apply only to physics/static kinds (`bounce` ignores them); static entities are immovable (velocity omitted or `[0,0,0]`).

**Colliders**: `physics`/`static` bodies with `shape = "box"|"cube"` collide as AABBs (half-extent = `size` every axis); all other shapes keep sphere colliders. Dynamic box mass `~size³` (sphere `~size²`); dynamic bodies sweep against static colliders per substep (boxes: expanded-AABB slabs vs static boxes, sphere-vs-box sweeps vs static spheres; fast bodies stop at first contact, no tunnelling); dynamic pairs resolve discrete overlap as sphere-sphere, box-box or sphere-box. Static `collider_boxes` parts collide as extra ordered AABBs (details §2 Explicit entities). A static entity with `collider_ramp` replaces its base collider with a smooth heightfield slope surface (`h = progress*height` within the footprint along `axis`): supports spheres/capsules and AABB boxes (max footprint sampling, no vertical step faces), slope gravity and Coulomb friction `mu = sqrt(body*ramp friction)`, swept guard, deterministic; dynamic boxes can be pushed up/over the ramp. Mechanics stage 1: static `collider_arc` adds a vertical cylindrical-shell wall (`radius`/`thickness`/`height`, `start_angle`/`arc_deg`); static `conveyor` carries resting bodies along `dir` at `speed`; static `elevator` moves kinematically (`axis`/`range`/`speed`/`mode`/`phase`), riders carried; static `trigger_door` is pressed while a dynamic body rests on its top and opens the linked `door` (collision disabled while open; smooth `Simulation::door_progress`); interactive `door.interact = true` toggles via `Simulation::toggle_interact_door`/`interact_door_target`. Static seesaw pivot planks use kind params `seesaw_half_length`/`seesaw_half_width`/`seesaw_thickness`/`seesaw_pivot_height`/`seesaw_max_tilt_deg`/`seesaw_tilt_speed_deg` (defaults 1.0/0.25/0.08/0.225/15/90; clamped; player/crate weight tilts up to max, balanced settles level, walkable; `Simulation::seesaw_tilt(_deg)`/`seesaw_tilts`). Static kind param `mud_speed_factor` (default 0.4, 0.05..=1.0) slows dynamic bodies on a pad (`Simulation::mud_factor_at`, restored off pad). `bridge`/`bridge_high` use scenario `collider_boxes` (low deck + 0.15 m rails; high deck top 1.2 m + rails + under-deck block; high-bridge stairs/ramp access not built).

**Capsule bodies & jump**: optional `collider_height` (f32, non-box physics kinds) enables a vertical multi-sphere capsule body collider (radius = `size`, total height = `collider_height`, feet at `pos.y - size`); absent = sphere (players use `1.0`). Game `jump_impulse` demo value is `4.7` (~1.09 m apex); jump is grounded-only on the rising edge — air presses are ignored.

**Per fixed step**: `substeps` equal sub-intervals `h = dt/substeps`. Per substep: semi-implicit Euler (`v += gravity*h`; optional `v *= 1/(1+damping*h)`; `p += v*h`); sweep against static obstacles along the segment (stop at contact); box-wall response with body restitution/friction (reflection, clamp inside `±(half_extent - size)`, tangential `*= 1-friction`, swept walls); then dynamic-dynamic collisions in deterministic entity-id order via uniform-grid broad phase (cell `2*max radius`): equal-density spheres/boxes, static inverse mass 0; positional overlap correction, normal impulse with average restitution, Coulomb-clamped tangential friction `mu = sqrt(friction_a*friction_b)`. Bounce bodies never collide; static never moves.

**Events/snapshot**: per fixed step, deterministic contact events (informational, not in `state_hash`): `wall` (`a`, `speed`, `axis`, `side` ±1), `static_obstacle` (`a`, `b` obstacle, `speed`, `point`, `normal`), `dynamic_pair` (`a < b`, `speed` closing normal); cap `MAX_CONTACT_EVENTS_PER_STEP = 4096` per step, overflow in `events_dropped`; records carry events since the previous sample (empty at step 0). State (entities/params/tick) is hashed into `state_hash` (Determinism).

Example:

```toml
seed = 42
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.75
friction = 0.25
substeps = 4
[kinds.ball]
behavior = "physics"
params = { restitution = { type = "f32", default = 0.75, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.25, min = 0.0, max = 1.0 } }
[[entities]]
kind = "obstacle"                # static immovable collider (entity ids 0..=n)
position = [-0.6, 0.4, 0.0]
params = { size = 0.25 }
[[entities]]
kind = "ball"
position = [-0.8, 1.2, 0.0]
velocity = [0.8, 0.0, 0.0]
params = { size = 0.09, restitution = 0.95 }
```

Demo scenarios (canonical hashes, `--steps 120`):
- `physics_demo.toml` — seed 41, 32×32 arena (`half_extent = 16`, floor y = -16), 21 entities, asserts 10/10, `d6f0a92d0850dce4` -> `83bbc8ee9a059cc5`; kinds `ball`/`bouncy`/`dead`/`crate` (physics: icosahedron, dodecahedron, capsule, cube AABB; per-kind restitution/damping/friction), `bumper`/`obstacle` (static, box); 4 static colliders, 8 explicit dynamic (launch, 3-crate stack, projectile, wall-bound), 6 uniform ball + 3 crate spawns; asserts entity_count (2), mean_speed `0.05..=3.0`, min_speed `>= 0`, position.y (3), position.x (2), final hash.
- `assets_playground.toml` — default Simulation (pure, no sidecar), seed 41, 32×32 (`half_extent = 16`, floor y = -16), 41 entities binding 41 assets (all but `wall_tall_1m`), asserts 5/5, `6725f436f394183b` -> `3d3bf544b4573c2d`.
- `game_demo.toml` + `game_demo.game.toml` — free-roam game level; seed 41, 32×32 (`half_extent = 16`, floor y = -16), 125 entities (3 sealed 12×12 rooms: `wall_tall_1m` 1 m fillers + `room_door`/`physics_door`/`mechanics_door`; SE courtyard/garden), 9 `[[locations]]`, `moving_platform` X pingpong, `bridge_high`, `seesaw`, `pad_mud`, asserts 12/12, `2c5201b4deb745b6` -> `ecec1bdbd3331244`; sidecar continuous, no `[objective]`.
- `physics_collisions.toml` — seed 41, `half_extent = 5`, 5 entities, asserts 9/9, `5abc8129d182d597` -> `84efe7a606b91d8e`; zero gravity/damping/friction, restitution 0.98, `substeps = 4`; `ball` (size 0.1) + `obstacle` (static box, size 0.3 at `[2.5,0,0]`); 4 equal-mass balls; asserts bounds at ticks 30/120 and final hash.
- `physics.toml` — seed 42, 56 bodies (3 static obstacles + 2 explicit balls + 24 uniform + 27 grid), asserts 6/6, `2e20086e99a4a8d7` -> `e432385d1477aad4`.
- `stairs_test.toml` + `stairs_test.game.toml` — stairs climb test; seed 41, `half_extent = 4.5`, 4 entities (player physics capsule sphere radius 0.24, `stairs` static box at `[0,-3.9,0]` with 6 `collider_boxes`, 2 crates), asserts 7/7, `0d376be0154f9e9b` -> `c28023614f907712`; held forward wins at tick 121 (win-tick hash `6c5beecd13a9572e`).
- `mechanics_demo.toml` + `mechanics_demo.game.toml` — mechanics stage-1 free-roam level; seed 41, `half_extent = 6`, 11 entities, binds all 8 mechanics props (`wall`, `wall_tall`, `bridge`, `elevator_platform`, `button`, `door`, `wall_curved`, `conveyor`); `collider_ramp`, `collider_arc`, `conveyor`, `trigger_door` + `door`, `elevator`; `substeps = 4`; no `[objective]`.
## Assertions (`[[asserts]]`)

Optional declarative checks parsed/serialized/validated with the scenario (bad ones fail `check` with field paths):
- `step`: u64, default 0, max `1_000_000`; evaluation steps deterministically to it.
- `target`: `entity_count` | `mean_speed` | `max_speed` | `min_speed` | `entity` | `state_hash`; `op`: `eq` | `ne` | `lt` | `le` | `gt` | `ge` | `between`.
- Numeric targets (`entity_count`, `mean_speed`, `max_speed`, `min_speed`, and `entity` with `entity`+`field`): ops other than `between` require `value = <f32>` (exact f32 compare); `between` requires finite `min`/`max` (inclusive, `min <= max`) and forbids `value`.
- `target = "entity"`: `entity = <u32>` in range; `field` = `position.x/y/z`, `velocity.x/y/z`, `speed`, `size`, `param.size`, `param.speed`, `id` (`param.size`/`param.speed` read effective size/speed).
- `target = "state_hash"`: `hash = "<1..16 hex digits>"` (optional `0x`), `op` only `eq` or `ne`; numeric `value`/`min`/`max` rejected.
- Error examples: `asserts[0].entity: entity id 5 is out of range`, `asserts[1].hash: invalid state hash "zz"`. State-hash form: `target = "state_hash"`, `op = "eq"` (or `"ne"`), `hash = "9e1fa1b40746d408"` (demo, seed 41, 60 steps).

Example (`check` passes: 5 entities):

```toml
seed = 7
half_extent = 1.0
[[entities]]
kind = "particle"
position = [0.1, 0.1, 0.1]
velocity = [0.2, 0.0, 0.0]
[[spawn]]
kind = "particle"
count = 4
region = { type = "box", min = [-0.2, -0.2, -0.2], max = [0.2, 0.2, 0.2] }
[[asserts]]
step = 1
target = "entity"
entity = 0
field = "position.x"
op = "between"
min = 0.1
max = 0.2
```
(5 entities; `step = 0 target = "entity_count" op = "eq" value = 5` and `field = "param.size"` facts above; output `assert[i] PASS|FAIL step=S <target> <op> expected=... actual=...`, summary `asserts: P/T passed, F failed (evaluated to tick X, N step(s) run)`.)

API (`engine_core::Scenario`): `evaluate_asserts` (fresh sim, steps to each `step`), `evaluate_asserts_on(&mut Simulation)` (steps forward ascending; earlier than current tick = error), free `evaluate_asserts(&Scenario)`. `AssertReport { passed, checked, failed, steps_run, final_tick, final_state_hash, results }`; `AssertOutcome { index, step, target, op, passed, actual, expected }`; declaration order; `passed` iff `failed == 0` (true with none); deterministic; `final_state_hash` matches a fresh sim at `final_tick`.

Headless `run`: after `--steps`, evaluates assertions on a fresh deterministic build (assertion `step` may exceed `--steps`). JSON adds `asserts_checked`, `asserts_failed`, `asserts_passed` (bool), `asserts_skipped`; per assertion `assert[i] PASS|FAIL step=S <target> <op> expected=... actual=...`; summary `asserts: P/T passed, F failed (evaluated to tick X, N step(s) run)`; exit 1 if any failed (or evaluation error); `--no-asserts` skips; JSON `final_state_hash` is the `--steps` simulation, not assertion `final_tick`.
## 3. Validate, run, inspect

Run from workspace root; build first (`cargo build -p headless`). `scripts/check.sh <cmd> ...` wraps common commands (`check|run|schema|record|runs|dataset|test|build|bench|smoke`, default scenario `scenarios/demo.toml`, `run` default `--steps 60`).

```text
cargo run -q -p headless -- schema
cargo run -q -p headless -- check scenarios/demo.toml
cargo run -q -p headless -- run scenarios/demo.toml --steps 60
```

Actual demo output (`wall_ms` varies):
```text
$ ... check scenarios/demo.toml
OK scenarios/demo.toml: 256 entities                        # exit 0
$ ... run scenarios/demo.toml --steps 60
{"scenario":"scenarios/demo.toml","seed":41,"steps":60,"entities":256,"sim_tick":60,"initial_state_hash":"178dbe2b6f8fe4c0","final_state_hash":"9e1fa1b40746d408","final_state_hash_u64":11394003376858911752,"asserts_checked":0,"asserts_failed":0,"asserts_passed":true,"asserts_skipped":false,"wall_ms":10.986}
```

Validation: all semantic issues reported with exact field paths (e.g. `entities[0].position[0]: position coordinate 2 outside world box; expected within ±0 (half_extent 1 minus size 9)`, `entities[0].params.bogus: unknown parameter; expected one of: size, speed`, `spawn[0].kind: unknown kind 'nope'; expected one of: particle`); unknown keys/bad TOML report `INVALID <path>: invalid TOML ... TOML parse error ... unknown field ...`; missing file `INVALID <path>: cannot read scenario file: ...`; all exit 1.

Exit codes (headless): `0` OK (`schema`, valid `check`, successful `run`: asserts passed/none/skipped); `1` scenario missing/unparsable/invalid, `run` assertion failed or evaluation error, command-specific failures; `2` usage error (missing scenario arg, unknown arg, bad `--steps`, bad flags/filters).

## CLI reference (`apps/headless`)

Invoke as `cargo run -q -p headless -- <cmd>` or `target/{release,debug}/headless`; `scripts/check.sh <cmd> ...` wraps common commands; `--help` / `<cmd> --help` prints usage. Exit: 0 OK, 1 invalid/missing/failed/command failure, 2 usage error. Legacy `engine-env` batch runner flags (`--seed`, `--steps`, `--particles`, `--policy`, ...) retained.

```text
schema | check <scenario.toml> [--json]
run <scenario.toml> [--steps N] [--seed N] [--set path=value]... [--no-asserts]
record <scenario.toml> --out <dir> [--steps N] [--sample K] [--seed N] [--set path=value]... [--source kind] [--tag k=v]... [--notes text] [--run-id id] [--action-script <script.jsonl>] [--no-asserts]
runs <dir> [--experiment <id>] [--source k] [--type game|simulation] [--tag k=v]... [--scenario s] [--seed N] [--game-status won|lost|running] [--objective-only] [--min-ticks N] [--max-ticks N] [--json]
runs show <dir> <run_id> [--samples N] [--json]      # alias: runs <dir> --run <run_id>
experiments <store_dir>
dataset create <dir> --name <n> --kind <kind> <selectors>... [--tag k=v]... [--notes text]
dataset add-run <dir> --name <n> (<selectors> | --run <id>) [--split train|val|test] [--start N --end M]
dataset remove-run <dir> --name <n> --run <id> | split <dir> --name <n> --run <id> --split train|val|test
dataset slice <dir> --name <n> --run <id> [--start N] [--end M] | set <dir> --name <n> [--tag k=v]... [--notes t] [--description t]
dataset export <dir> --name <n> [--version N] [--split train|val|test] [--type game|simulation] <selectors> [--start-step N] [--end-step M] --out <file.jsonl|.csv>
dataset list <dir> | show <dir> --name <n> [--version N] [--json] | diff <dir> --name <n> --from <v1> --to <v2> [--json]
stats <dir> --all | --run <id> | --dataset <name> [--version N] | --experiment <id> [--timeseries]
verify <store> --run <id> [--replay [--action-script <file>] [--scenario <file>]] | --dataset <name> [--version N] | --all [--json]
assets <repo_or_assets_dir> [--verify] [--json] [--scenario <path>]...
play <scenario.toml> [--game <sidecar>] [--steps N] [--seed N] [--set path=value]... [--out <dir>] [--inputs <file.jsonl>] [--sample K] [--source kind] [--tag k=v]... [--notes text] [--require-win] [--no-asserts]
sweep <experiment.toml> --out <store_dir> [--json]
analysis export <store> --name <dataset>
analysis list <store>
```

`<selectors>` (repeatable, combinable, unioned/deduped; filters within the generic/game block ANDed): `--from-run <id>` (`--run <id>` for add-run, required with no filter), `--from-experiment <id>`, `--from-source kind`, `--from-type game|simulation`, `--from-tag k=v...`, `--from-scenario substr`, `--from-seed N`, `--from-game-status won|lost|running` (plus `--objective-only`, `--min-ticks N`, `--max-ticks N`).

- `check`: `--json` -> `{ok, path, entity_count, issues:[{path, message}]}`; exit 0/1/2.
- `run`/`record`/`play`: `--seed` overrides `scenario.seed`; `--set` (repeatable) overrides fields in memory before validation/build, applied before `--seed` (`--seed` wins for seed). `--set` paths: `seed`, `fixed_dt`, `half_extent`, `gravity`, `damping`, `restitution`, `friction`, `substeps`, `kinds.<kind>[.params].<param>[.default|min|max|unit|type]`, `kinds.<kind>.behavior`, `entities.<i>.(kind|position|rotation|velocity|params.<name>)`; values parsed as TOML (`0.02`, `[0.0,-9.81,0.0]`, `"text"`); invalid path/value `INVALID ...: --set ...` exit 1, missing value exit 2.
- `record`: defaults `--steps 60`, `--sample 1`, `--source manual`; sources `experiment`, `sweep`, `policy`, `human_demo`, `manual`, `other`; prints JSON (`run_id`, `dir`, `scenario`, `seed`, `steps`, `sample_every`, `samples`, `entity_count`, `final_state_hash`, `data_hash`, `wall_ms`).
- `runs`: filters ANDed (`--experiment` = manifest ids + runs tagged `experiment=<id>`; `--scenario` substring; `--type game|simulation` on manifest `run_type`; game filters on `manifest.game`; bad range/status exit 2); no match `no runs ...` exit 0. `runs show`: manifest + `run_stats` + first/last N records (default 3, deduped; `--json` `{manifest, stats, samples}`); unknown run exit 1. `experiments <store_dir>` lists `<root>/experiments/*/manifest.toml`.
- `dataset`: kinds `rl_transitions`, `demonstrations`, `supervised_pairs`, `evaluation`, `other`; empty match exit 1 (`DATASET FAILED: ...`); mutations write new versions (`v1`, `v2`, ...); `add-run` default split `train`; splits `train`/`val`/`test`; slice inclusive (`--start` only = open end; `start > end` error); `set` needs `--tag`/`--notes`/`--description`; unknown run/split/name exit 1, bad flags exit 2. `list`: `<name>  v1 v2 ...`; `show`: latest default (coverage/members/splits/stats); `diff` (`diff_datasets`): `identical (no changes)` or `differs` + details.
- `dataset export`: JSONL/CSV by `--out` extension (latest default); filters after member/slice selection (`--type game|simulation`); `--start-step`/`--end-step` inclusive (`start > end` exit 2); zero records exit 1 (`EXPORT FAILED: ...`); prints `... N lines (N records, R runs, bytes, hash)`; CSV = entity rows (header in `docs/data-collection.md`), JSONL full record.
- `stats`: one selector; `--all` = store totals incl. events/actions + games + `types` (`runs_by_type`), dataset stats include `run_types`; text + `json:` block; `--timeseries` adds `timeseries ... samples=N` + `TimeSeries`/`GroupTimeSeries`; errors exit 1.
- `verify`: `verify_run`/`verify_run_manifest`/`verify_dataset`/`replay_run` check manifest, data hash, record sequence, initial/final hashes, dataset slices; `--replay` (run only, optional `--action-script`/`--scenario`) rebuilds and checks final hash + `action_script_hash`; prints `verify ...: OK/FAILED` + JSON; `--all` per-item + `store: ok=N failed=M`, exclusive with other verify flags (exit 2).
- `assets`: lists manifest; `--verify` checks files/sha256 and scans scenarios for missing `asset` refs; prints `mode=verify scenarios_scanned=N asset_references=M problems=P ok=true/false`; `--json`; exit 0/1/2. Verified `assets=42 scenarios_scanned=8 asset_references=96 problems=0 ok=true` (no unused assets).
- `analysis`: `export` is a Storage action writing only a small reference mark under `<store>/analysis/<name>/vN/` pointing at dataset name+version (zero-copy, no record/coverage/stats copies; unmarking is also a Storage action); `list` lists reference marks; unknown dataset exit 1; Analysis resolves marks to Storage dataset versions and reads the stored files (`runs/*/data.jsonl` + manifest/slices) to compute coverage/stats/plots (real field ranges); missing referenced dataset => explicit warning/error; Analysis never structures/manages data (no export/unexport/`Remove`). Exact marker schema/flags followed from implementation.
- `play` / `sweep`: see Game controls / Experiments and sweeps.
## 4. Determinism rules

- Same scenario + same `seed` => identical `initial_state_hash`/`final_state_hash` for same `--steps`; `--seed` on `run`/`record`/`play` overrides `scenario.seed` without editing the file (manifest records effective seed). `wall_ms` is not state.
- Editing anything the RNG consumes (order/count of entities and spawn rules, a `uniform` region, any `overrides` range, `seed`) changes hashes. `grid` positions do not consume RNG, but spawned directions still do.
- Compare edits with fixed `--steps` and equal `final_state_hash`: intended scene change => hash changes; no-op re-save/comment/format change => same hash. Never rely on wall-clock time, hash-map or filesystem order (kinds/params `BTreeMap`, entities/spawn `Vec`).
- Canonical hashes: `demo.toml` (seed 41, 256 entities, 60 steps) initial `178dbe2b6f8fe4c0` -> final `9e1fa1b40746d408`; physics demos in Physics; variant in `extends`; `game_demo.toml` in Game controls.

## Recording data

Collection is engine/headless code (`headless record` / `engine-data`), never a GUI feature. Layout: `<root>/runs/<run_id>/manifest.toml` + `data.jsonl`; datasets `<root>/datasets/<name>/v<N>/manifest.toml` (tags, notes, splits, lineage, stats); exports to `--out`; `Export for Analysis`/`headless analysis export` writes only a small reference mark under `<root>/analysis/<name>/vN/` pointing at dataset name+version (zero-copy; `analysis list` lists marks; Analysis reads the referenced Storage dataset files). Generated demo stores carry `<root>/generated.toml` + `generated=yes` tags; `scripts/gen-storage.sh` wipes/rebuilds storage + marker, `scripts/gen-analysis.sh` only writes/re-marks `analysis/` references deterministically without wiping storage, `scripts/gen-data.sh` wraps both. Full schemas/analysis: `docs/data-collection.md`.

- **Record schema v3** (`engine-data/record/v3`): one JSONL line per sampled step: `schema`, `step`, `sim_tick`, `time`, `state_hash`, `mean_speed`, `max_speed`, `entity_count`, `entities[]` (`id`, `px`, `py`, `pz`, `vx`, `vy`, `vz`, `size`, `speed`), plus `events`, `events_dropped`, `actions`; sampling at step 0 then every `sample_every` (`--sample K`, default 1); v1/v2 still load.
- `events` = contact events since previous sample (kinds in Physics; empty at step 0); capped at `MAX_CONTACT_EVENTS_PER_STEP = 4096` per fixed step, overflow in `events_dropped`. `actions` = `ActionRecord` JSON tagged `kind`: `impulse {entity, delta}`, `set_velocity {entity, velocity}`, `set_velocity_component {entity, axis, value}`, `set_size {entity, size}`, `set_speed {entity, speed}`; accumulated over `sample_every` in application order (step-0 actions on step-0 record).
- `--action-script <file.jsonl>`: lines `{"step": N, "action": {...}}` (blank/`#` ignored); step = fixed step before which the action applies (0 = before initial snapshot; same-step entries in file order; core-validated); manifest adds `action_script_hash`; errors exit 1 (`RECORD FAILED: ...`): malformed line/axis (`action script line N: ...`), step > `--steps`, entity/range violations. Also accepted by `verify --replay` (not `play`).
- Manifest: `format_version`, `run_id`, `scenario_path`, `scenario_hash`, `seed`, `fixed_dt`, `engine_version`, `source`, `run_type` (`game`; omitted for simulation; `play` records `game`), `steps`, `sample_every`, `sample_count`, `entity_count`, initial/final hashes, optional `created_at`, `tags`, `notes`, `record_schema`, `data_file`, `data_hash`, `action_script_hash`, `[game]` `GameRunMeta { objective, status, ticks }`.
- `stats`/`runs show` report `events total=N (dynamic_pair=.. static_obstacle=.. wall=..), dropped=..` and `game: <status> ticks=N` (`(no objective)` if false); dataset/experiment stats report `games: won=W lost=L running=R win_rate=.. avg_ticks=..` (over `objective` runs).

### Experiments and sweeps (`engine-sweep`)

`Experiment` API (`from_toml_str`, `load`, `validate`, `expand_variants`, `run`), `run_experiment_file(exp_path, store_root) -> SweepSummary`. Experiment TOML: `id`, optional `name`, `base` scenario path (relative to experiment file), `steps` (default 60), `sample_every` (default 1), optional `tags`/`notes`, Cartesian `[sweep]` (`seed`, `fixed_dt`, `half_extent`, `[sweep.params]`; <= 1024 variants, axis order `seed -> fixed_dt -> half_extent -> params (sorted)`, names `sweep-0000`, ...) and named `[[variants]]` (`name`, optional `seed`/`fixed_dt`/`half_extent`, `params`) appended; duplicates or >1024 error. Variants recorded as `RunSource::Sweep` tagged `experiment=<id>`/`variant=<name>` (+ experiment tags); manifest `<store>/experiments/<id>/manifest.toml`; rerunning same id overwrites. `seed`/`fixed_dt`/`half_extent` replace base values; `params` sets fixed values on explicit entities and spawn rules whose kind declares it (unknown/out-of-range errors; paths `variants[0].params.size`, `sweep.fixed_dt[0]`); a `speed` override does not recompute an explicit entity's `velocity`. `headless sweep <experiment.toml> --out <store>` prints `experiment <id>  name=... status=completed  variants=N  manifest=<path>` + `variant[i] <name> seed=N run=... final=... samples=N status=completed` (`--json` summary); exit 0, invalid/missing base exit 1, usage 2. Integrations: `experiments`, `runs --experiment`, `dataset create --from-experiment`, `stats --experiment`. Full example: `docs/data-collection.md`.
## 3D assets (`assets/`, `sim-asset-v1`) — generated content; loader landed

Assets use natural/semantic colors freely (green foliage, gray stone/steel, blue water/ice, red targets, …); the Look B warm palette / no-blue-green / pure-red-only UI theme rules apply only to engine UI chrome, never to 3D assets or world materials.

`assets/` is generated, never hand-edited: regenerate with `blender -b --python scripts/blender_assets.py` (single objects: `scripts/blender_object.py`, `scripts/blender_stairs.py`; headless Blender 5.3); layout/schema `assets/README.md`. Manifest 42 assets / 239 part slots / 6184 tris / 17730 verts: `runner` (character, 1.0 m, 572 tris, 11 keyframes @24 fps + idle), `runner_v2` (character, 20 parts, 1100 tris; bounds 0.44×1.0×0.263; facing cues `visor`/`eyes`/`chest_emblem`/`back_plate`/`toe_L`/`toe_R`; top-level `animation` = loop clip `run` 20f @24 fps, 11 uniform keys every 2 frames, frame 20 == 0, athletic stride (thigh ±48°, swing knee 124°, arm swing ±44°, torso lean 13°); top-level clips `jump` 16f/17k non-loop, `stairs_up` 16f/9k loop, `stairs_down` 16f/9k loop (0.667 s @24 fps), `grab` 8f/9k non-loop, `carry` 12f/7k loop, `carry_run` 20f/11k loop; JSON 638352 B sha `df6011ed…`; `game_demo` player), `crate` (2 parts, 220 tris, 0.6³ m), `crate_rounded` (188 tris), `box_big` (44 tris, 1.2×0.8×1.0 m), `ramp_wedge` (32 tris, visual wedge; `game_demo` ramp uses `collider_ramp = { axis = "-z", width = 0.70, length = 0.509347, height = 0.254674 }`), `stairs` (8 parts, 88 tris, 1.2×1.2×1.8, ascent +Z, `collider_steps` 6 boxes; walkable via `collider_boxes`), plus 8 mechanics props bound in `scenarios/game_demo.toml` and `scenarios/mechanics_demo.toml` (collider hint AABB unless noted): `wall` (6 parts, 72 tris, 2.0×1.0×0.25), `wall_tall` (7 parts, 84 tris, 2.0×2.0×0.25), `bridge` (7 parts, 84 tris, 3.0×0.3×0.8; deck 0.15 thick at `walk_surface_y` 0.15, visual-only rails/posts), `elevator_platform` (10 parts, 120 tris, 1.2×1.15×1.2; `kind: "elevator"`, deck top y 0.12, edge trim 0.14, visual-only corner posts), `button` (2 parts, 24 tris, 0.4×0.11×0.4; base+`cap`, `press_axis: "y"`, `press_dir: "-Y"`, `press_travel: 0.04`), `door` (7 parts, 84 tris, 1.0×1.6×0.12; swing `hinge_axis: "y"`, `hinge_pivot: [-0.5, 0, 0]`, `open_angle_deg: 90`, `open_dir: "-Z"`), `wall_curved` (3 parts, 204 tris, 90° arc `radius` 1.0, `thickness` 0.25, `height` 1.0, bounds 1.25×1.0×1.25, 8 facets, collider arc/segmented), `conveyor` (7 parts, 112 tris, 0.9×0.28×2.0; `belt_dir: "+Z"`, `belt_speed: 1.5`, `belt_top_y: 0.27`), plus `wall_tall_1m` (7 parts, 84 tris, 1.0×2.0×0.25 m 1 m room-wall filler; `game_demo`) and 26 static props from `scripts/blender_props2.py` (`ball`, `ball_heavy`, `bridge_high`, `moving_platform`, `rotating_platform`, `door_slide`, `lever`, `spring_pad`, `key`, `target`, `checkpoint`, `spikes`, `seesaw`, `crate_breakable`, `launcher`, `wind_fan`, `vent`, `pad_ice`, `pad_mud`, `tree`, `tree_pine`, `rock`, `bush`, `fence`, `hedge`, `sign`); JSON/GLB byte-identical; `headless assets . --verify` scans 8 scenarios / 96 references with `problems=0` (no unused assets; 41 assets in `scenarios/assets_playground.toml`, `wall_tall_1m` in `scenarios/game_demo.toml`).

`[kinds.<name>] asset` rules in §2; loader `engine-render/src/assets.rs` reads `assets/manifest.json` (missing/invalid warn once + fall back to `shape` meshes), legacy fallbacks `player`→runner / `crate`→crate; character height `max(asset_height, 2*size)`, feet at `position.y - size`; props scale largest dimension to `2*size`; character state selection: jump press→`jump` immediately; real ledge fall→`jump`; grounded+moving inside a stairs footprint along the ascent dir→`stairs_up`, opposite→`stairs_down`, still→`idle` (jump/air precedence; ramp/ground→`run`; fallback `run` if stairs clips are absent); carrying+moving→`carry_run`, carrying still→`carry`; grounded moving→`run`, still→`idle` (0.25 s step-drop grace). 18/18 asset tests pass; verify: `headless assets . --verify` (42 assets, `scenarios_scanned=8`, `asset_references=96`, `problems=0`, `ok=true`; no unused assets).

## Game controls (`engine-game`)

Optional game-style input layer over `engine-core` public API only (no gameplay fields in `Scenario`/`Simulation`; controls metadata hash-neutral). Example: `scenarios/game_demo.toml` (asset-based 32×32 free-roam level, `half_extent = 16`, floor y = -16, 125 entities = 3 sealed 12×12 rooms (`wall_tall_1m` 1 m fillers + `room_door`/`physics_door`/`mechanics_door`) + SE courtyard/garden, 9 `[[locations]]`, 12 asserts, no `[objective]`; `runner_v2` player, `box_big` walls, `crate` stacks, `crate_rounded`, `ramp_wedge` with `collider_ramp`, `stairs`, plus all 8 mechanics props `wall`, `wall_tall`, `bridge`, `elevator_platform`, `button`, `door` (`gate`), `wall_curved`, `conveyor`, and `moving_platform` X pingpong) + sidecar `scenarios/game_demo.game.toml` (free-roam mechanics example: `scenarios/mechanics_demo.toml` + `scenarios/mechanics_demo.game.toml`):

```toml
[controls]
kind = "player"        # first entity of this kind; or target = 0 (exactly one)
move_impulse = 2.0     # positive, default 1.5
jump_impulse = 2.5     # positive, default 2.5
move_plane = "xz"      # "xz" (default; right=+X, forward=+Z) or "xy"
control_mode = "continuous"  # default; "impulse" = legacy edge impulses
run_key = "ShiftLeft"        # default; ShiftLeft/ShiftRight both match (any Shift binding matches both)
run_speed_multiplier = 1.8   # continuous speed = move_impulse * multiplier when run held (capped below MAX_ENTITY_SPEED)
[controls.keys]        # optional; defaults shown
left = "KeyA"
right = "KeyD"
forward = "KeyW"
back = "KeyS"
jump = "Space"
[objective]           # optional
type = "reach_zone"   # only type
center = [2.5, -7.76, 2.5]
radius = 0.5          # default 0.5; > 0
# max_steps = N       # optional >= 1; omitted = NO_MAX_STEPS
```

Other optional `[controls]` sidecar keys: `run_key = "ShiftLeft"` (both Shift keys match), `run_speed_multiplier = 1.8` (while held, continuous move speed = `move_impulse * run_speed_multiplier`, capped below `MAX_ENTITY_SPEED`), `grab_key = "KeyE"`, `throw_key = "5"`, `carry_reach = 0.9`, `carry_offset = 0.55`, `carry_height = 0.5`, `max_carry_size = 0.35` (max grabbable body size; static fixtures/players excluded), `interact_reach = 1.2`, `throw_speed = 6.0`, `throw_up = 1.5` (throw capped <= 9.5). `E` priority: while carrying place the body; else grab the nearest grabbable movable body (crate/ball/non-cube, size <= `max_carry_size`) within `carry_reach` + size; else toggle nearest interactive door (`door.interact = true`) within `interact_reach`. Carried bodies follow the player at `carry_offset`/`carry_height` with no gravity/static response (`attach_carried`/`set_carry_offset`/`release_carried`/`nearest_grabbable_excluding`, snapshot-safe); `E` again places; `5` launches with player velocity + `facing*throw_speed` + up `throw_up`.

- **API**: `GameConfig::{from_toml_str, load, to_toml_string, validate, resolve_target}`; `ControlsConfig` (`kind`/`target` exactly one; `ControlMode::Continuous` default or `Impulse`; `resolve_target` = first explicit entity of kind, else first spawn rule); `GameError { path, message }`; `GameInput { left, right, forward, back, jump, grab, throw, run }` (`run` held modifier; `grab`/`throw` edge flags; `with_grab_throw`, `with_run`); `GameSession` (`new`/`load`, `reset()`, `actions_for`, `apply_input`, `evaluate`, `advance` → `GameStep { actions, status, ticks }`; continuous input emits `SetVelocity` at `move_impulse` (× `run_speed_multiplier` while `run` held) along the move plane, diagonals normalized, perpendicular velocity kept, speed capped below `MAX_ENTITY_SPEED`; release emits a brake `SetVelocity` (move-plane velocity to zero, stops within ~1 step); jump = rising-edge `Impulse`; `apply_input` does no physics step and is a no-op after Won/Lost).
- **Objective**: `reach_zone` only; `GameStatus::{Running, Won, Lost}`: controlled entity center within `<= radius` of `center` → `Won`; else only with `max_steps` set and `ticks >= max_steps` → `Lost` (`Won` priority). `game_demo.game.toml` has **no `[objective]`** (free-roam, always `Running`); the test-only objective fixture `crates/engine-game/tests/fixtures/game_demo_objective.game.toml` uses center `[9.0,-15.76,-5.0]`, radius 0.5, no `max_steps` (right+forward wins at tick 116, win-tick hash `4454a552ac26a238`, `--steps 240` final `169562414f1784ab`, post-win `--steps 260` final `3fa5600e497040df`).
- **Play window**: `demo --play <scenario.toml>` (`--play=...`) opens separate 1100×720 window `Graphical_Simulation — game` (3D viewport, HUD + `move <keys> · jump <key> · <run_key> run · R restart · Esc close · F1 controls`, `F1` controls overlay incl. `Run` row, no editor panels); sidecar `[controls.keys]` + Shift run continuous input via `GameSession::advance` per fixed step (`run`/`carry_run` clips while moving); explicit scenario path with matching `<stem>.game.toml` sidecar opens Scene Editor in Game automatically; **starts running**; `R` restarts; `Esc`/close quits; drag orbits, wheel zooms. Editor Game `▶ Run` spawns `--play <scene>` (saved path, or temp `/tmp/opencode/play_scene_<pid>.toml` + `.game.toml` for unsaved edits); only `▶ Run`; re-press replaces child; finished children reaped, editor exit kills child.
- **`headless play`**: flags in CLI reference (default sidecar `<scenario>.game.toml`, source `policy`, steps 60, sample 1). Input JSONL `{"step": N, "right": true, ...}` (`left/right/forward/back/jump/grab/throw/run` bools; blank/`#` ignored; latest entry with `step <= s` held; none = `NONE`). Records a normal run (schema v3 `actions`, manifest `[game]` `GameRunMeta`); JSON adds `game`, `game_status` (`Won`/`Lost`/`Running`), `ticks`, `objective`, `actions_applied`, `inputs`, hashes, assert fields + `game: Won at tick N` / `Lost at tick N` / `game: no objective`; `--require-win` exits 1 unless Won; exit 1 `PLAY FAILED: ...`, 2 usage. `stats` reports `game: <status> ticks=N` (`(no objective)` if false); datasets/experiments report `games: won=.. lost=.. running=.. win_rate=.. avg_ticks=..`. Verified `game_demo.toml`: 125 entities, `half_extent = 16`, floor y = -16, 9 `[[locations]]`, no objective (free-roam, always Running); 120-step idle `2c5201b4deb745b6` -> `ecec1bdbd3331244`, 400-step right+forward play `30695ec2250077d7`, asserts 12/12. With the objective fixture `game_demo_objective.game.toml` right+forward from step 0 wins at tick 116, win-tick hash `4454a552ac26a238`, `--steps 240` final `169562414f1784ab`, post-win `--steps 260` final `3fa5600e497040df`. `stairs_test.toml` + `stairs_test.game.toml` (`half_extent = 4.5`, 4 entities, `stairs` + 6 `collider_boxes` at `[0,-3.9,0]`, `move_impulse = 1.5`, `jump_impulse = 4.7`, `control_mode = "continuous"`, goal center `[0,-3.06,0.75]` radius 0.20, no `max_steps`): 120-step idle `0d376be0154f9e9b` -> `c28023614f907712`, held forward wins at tick 121, win-tick hash `6c5beecd13a9572e`, asserts 7/7.

## 5. How editor-saved edits look

Editor backed by `Scenario`: edits mutate the loaded scenario and rebuild the live sim; UI/placement: `docs/editor-guide.md`. `Save` (`Ctrl+S`) writes via `Scenario::save` (`toml::to_string_pretty`) to the loaded path and clears the edit log; `Revert edits` restores the last baseline. `Save As` validates a `.toml` path, writes there, and makes it the loaded path (keeps undo history; clears dirty baseline/edit log); `Ctrl+Z`/`Ctrl+Y` snapshot undo/redo (64 per SceneSlot); unsaved-changes guard on close/sub-mode switch (`Save`/`Discard`/`Cancel`). Moves/param edits update explicit `[[entities]]` `position`/`params`; spawn/duplicate appends an explicit entity (`kind`, `position`; duplicate copies `velocity` + `size`/`speed`); delete removes it; bulk `[[spawn]]` rules are read-only per-entity; `Apply seed & count` sets `scenario.seed` and reshapes spawn rules to the target (max 16,384 per rule; validated first, rolled back on error); `[[groups]]`/`[[locations]]`/`[[asserts]]`/`[kinds.*]` preserved.

Saved shape: comments/inline tables lost; `seed`/`fixed_dt`/`half_extent`, empty `[kinds]` if none, explicit `[[entities]]` (`kind`, `position`, optional `velocity`/`rotation`/`[entities.params]`), `[[spawn]]` (`kind`, `count`, `distribution`, `[spawn.region]`, `[spawn.overrides.<param>]`). Reloads via `Scenario::load`, passes `headless check`, same `state_hash` (`cargo run -q -p demo -- --smoke-save <scenario>`: 256 -> 257 entities, hash match). After a human save re-read the file; both edits coexist in the explicit entity list.
