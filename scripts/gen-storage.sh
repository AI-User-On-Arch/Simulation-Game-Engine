#!/usr/bin/env bash
# Generate the demo storage store at data/demo/ for testing Data mode
# (runs/experiments/datasets, filters/search/stats/coverage) and the headless
# data CLI. Deletes and recreates data/demo/, uses fixed seeds and temp
# experiment TOML files under /tmp (not committed).
# Marks generated data: data/demo/generated.toml + `generated=yes` tags on runs,
# experiments and datasets. Analysis snapshots are written by scripts/gen-analysis.sh.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

OUT="data/demo"
HEADLESS="$ROOT/target/debug/headless"

cargo build -q -p headless

rm -rf "$OUT"
mkdir -p "$OUT"

tmp="$(mktemp -d /tmp/opencode/gen-data.XXXXXX)"
trap 'rm -rf "$tmp"' EXIT

# --- Experiments (temp TOML files under /tmp; absolute base paths) -------------
cat > "$tmp/physics_seeds.toml" <<EOF
id = "physics-seeds"
name = "Physics demo seed sweep"
base = "$ROOT/scenarios/physics_demo.toml"
steps = 60
sample_every = 6
tags = ["sweep", "physics", "generated=yes"]
notes = "Physics demo seed sweep (seeds 1-4)"

[sweep]
seed = [1, 2, 3, 4]
EOF

cat > "$tmp/demo_seeds.toml" <<EOF
id = "demo-seeds"
name = "Particle demo seed sweep"
base = "$ROOT/scenarios/demo.toml"
steps = 60
sample_every = 5
tags = ["sweep", "baseline", "generated=yes"]
notes = "Particle demo seed sweep (seeds 11-13)"

[sweep]
seed = [11, 12, 13]
EOF

cat > "$tmp/physics_tuned.toml" <<EOF
id = "physics-tuned"
name = "Physics tuned variants"
base = "$ROOT/scenarios/physics_demo.toml"
steps = 48
sample_every = 4
tags = ["sweep", "tuned", "generated=yes"]
notes = "Seed sweep + named variants with param/fixed_dt overrides"

[sweep]
seed = [7, 8]

[[variants]]
name = "lively"
seed = 21
params = { restitution = 0.9 }

[[variants]]
name = "damped"
seed = 22
fixed_dt = 0.0125
params = { damping = 0.6 }
EOF

"$HEADLESS" sweep "$tmp/physics_seeds.toml" --out "$OUT" >/dev/null
"$HEADLESS" sweep "$tmp/demo_seeds.toml" --out "$OUT" >/dev/null
"$HEADLESS" sweep "$tmp/physics_tuned.toml" --out "$OUT" >/dev/null

# --- Direct recorded runs (varied sources, steps, sample_every, tags, notes) ---
"$HEADLESS" record scenarios/physics_demo.toml --out "$OUT" --steps 90 --sample 6 \
    --source human_demo --tag group=human --tag difficulty=hard --tag generated=yes \
    --notes "human demonstration run" >/dev/null
"$HEADLESS" record scenarios/demo.toml --out "$OUT" --steps 120 --sample 10 \
    --source experiment --tag group=baseline --tag difficulty=easy --tag generated=yes \
    --notes "baseline particle run" >/dev/null
"$HEADLESS" record scenarios/physics_demo.toml --out "$OUT" --steps 60 --sample 4 \
    --source policy --tag group=policy --tag difficulty=medium --tag generated=yes \
    --notes "policy rollout on physics demo" >/dev/null
"$HEADLESS" record scenarios/physics.toml --out "$OUT" --steps 80 --sample 8 \
    --source manual --tag group=baseline --tag difficulty=hard --tag generated=yes \
    --notes "obstacle stress run" >/dev/null

# Game play runs (engine-game objective fixture): real reach_zone outcomes.
# Win: scripted winning route (Won at tick 116) from apps/headless/tests/cli.rs.
# Loss: same objective with max_steps=120 and no inputs (Lost at tick 120).
cat > "$tmp/game_win.jsonl" <<'EOF'
{"step": 0, "right": true, "forward": true}
EOF
cat > "$tmp/game_loss.game.toml" <<'EOF'
[controls]
kind = "player"
[objective]
type = "reach_zone"
center = [9.0, -15.76, -5.0]
radius = 0.5
max_steps = 120
EOF
"$HEADLESS" play scenarios/game_demo.toml --out "$OUT" \
    --game "$ROOT/crates/engine-game/tests/fixtures/game_demo_objective.game.toml" \
    --steps 240 --sample 10 --no-asserts --inputs "$tmp/game_win.jsonl" \
    --source policy --tag generated=yes --tag group=game --tag outcome=won \
    --notes "game demo: reach-zone win" >/dev/null
"$HEADLESS" play scenarios/game_demo.toml --out "$OUT" \
    --game "$tmp/game_loss.game.toml" \
    --steps 120 --sample 10 --no-asserts \
    --source policy --tag generated=yes --tag group=game --tag outcome=lost \
    --notes "game demo: timed out" >/dev/null

# --- Pick run ids for dataset curation ----------------------------------------
first_run() { "$HEADLESS" runs "$OUT" "$@" | awk '/^run-/{print $1; exit}'; }
mapfile -t phys_sweep < <("$HEADLESS" runs "$OUT" --experiment physics-seeds | awk '{print $1}')
mapfile -t tuned_sweep < <("$HEADLESS" runs "$OUT" --experiment physics-tuned | awk '{print $1}')
mapfile -t demo_sweep < <("$HEADLESS" runs "$OUT" --experiment demo-seeds | awk '{print $1}')
human="$(first_run --source human_demo)"
policy="$(first_run --source policy --scenario physics_demo.toml)"
manual="$(first_run --source manual)"
baseline="$(first_run --source experiment)"

# --- Datasets: all five kinds, versions via add/remove/split/slice/set ---------
# 1. evaluation (physics seeds; split + slice + metadata edits -> v4)
"$HEADLESS" dataset create "$OUT" --name physics-eval --kind evaluation \
    --from-experiment physics-seeds --tag domain=physics --tag tier=core --tag generated=yes \
    --notes "Physics seed sweep evaluation" >/dev/null
"$HEADLESS" dataset split "$OUT" --name physics-eval --run "${phys_sweep[0]}" --split test >/dev/null
"$HEADLESS" dataset slice "$OUT" --name physics-eval --run "${phys_sweep[1]}" --start 6 --end 48 >/dev/null
"$HEADLESS" dataset set "$OUT" --name physics-eval \
    --tag domain=physics --tag tier=core --tag versioned=yes --tag generated=yes \
    --notes "Physics seed sweep evaluation (sliced)" \
    --description "Physics evaluation dataset" >/dev/null

# 2. rl_transitions (tuned physics sweep + extra runs; v5)
"$HEADLESS" dataset create "$OUT" --name physics-rl --kind rl_transitions \
    --from-experiment physics-tuned --tag domain=physics --tag use=rl --tag generated=yes \
    --notes "RL transitions from tuned physics sweep" >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name physics-rl --run "${phys_sweep[2]}" --split val --start 0 --end 30 >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name physics-rl --run "$policy" --split train >/dev/null
"$HEADLESS" dataset split "$OUT" --name physics-rl --run "${tuned_sweep[0]}" --split test >/dev/null
"$HEADLESS" dataset set "$OUT" --name physics-rl \
    --tag domain=physics --tag use=rl --tag quality=high --tag generated=yes \
    --notes "RL transitions (curated)" --description "Policy/transition dataset" >/dev/null

# 3. demonstrations (human demo + policy; slice + metadata -> v4)
"$HEADLESS" dataset create "$OUT" --name human-demos --kind demonstrations \
    --from-run "$human" --tag domain=human --tag use=bc --tag generated=yes \
    --notes "Human demonstration" >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name human-demos --run "$policy" --split val >/dev/null
"$HEADLESS" dataset slice "$OUT" --name human-demos --run "$human" --start 6 --end 60 >/dev/null
"$HEADLESS" dataset set "$OUT" --name human-demos \
    --tag domain=human --tag use=bc --tag curated=yes --tag generated=yes \
    --notes "Curated human demos" >/dev/null

# 4. supervised_pairs (particle sweep + baseline; remove-run + split -> v4)
"$HEADLESS" dataset create "$OUT" --name supervised-pairs --kind supervised_pairs \
    --from-run "${demo_sweep[0]}" --from-run "${demo_sweep[1]}" \
    --tag domain=baseline --tag use=supervised --tag generated=yes \
    --notes "Particle baseline supervised pairs" >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name supervised-pairs --run "$baseline" --split val >/dev/null
"$HEADLESS" dataset remove-run "$OUT" --name supervised-pairs --run "${demo_sweep[1]}" >/dev/null
"$HEADLESS" dataset split "$OUT" --name supervised-pairs --run "${demo_sweep[0]}" --split train >/dev/null

# 5. evaluation (particle sweep + obstacle run; metadata -> v2)
"$HEADLESS" dataset create "$OUT" --name particle-bench --kind evaluation \
    --from-experiment demo-seeds --from-run "$manual" \
    --tag domain=baseline --tag use=bench --tag generated=yes \
    --notes "Particle + obstacle benchmark" >/dev/null
"$HEADLESS" dataset set "$OUT" --name particle-bench \
    --tag domain=baseline --tag use=bench --tag tier=bench --tag generated=yes \
    --description "Benchmark dataset" >/dev/null

# 6. other (mixed sources; add-run -> v2)
"$HEADLESS" dataset create "$OUT" --name mixed-other --kind other \
    --from-run "$policy" --from-run "$manual" \
    --tag domain=mixed --tag use=other --tag generated=yes \
    --notes "Mixed sources dataset" >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name mixed-other --run "$human" --split val >/dev/null

# 7. evaluation (game play outcomes selected by game filters; win + loss -> v2)
"$HEADLESS" dataset create "$OUT" --name game-eval --kind evaluation \
    --from-game-status won --objective-only --min-ticks 1 --max-ticks 250 \
    --tag domain=game --tag use=eval --tag generated=yes \
    --notes "Game objective outcomes (win/loss)" >/dev/null
"$HEADLESS" dataset add-run "$OUT" --name game-eval \
    --from-game-status lost --objective-only --min-ticks 100 --split val >/dev/null

# Root marker: this store is generated test data, not real captures.
cat > "$OUT/generated.toml" <<'EOF'
generated = true
kind = "demo"
purpose = "data-ui-testing"
note = "Generated test data; not real simulation/game captures"
writers = ["scripts/gen-storage.sh", "scripts/gen-analysis.sh"]
EOF

echo "== demo data store: $OUT =="
echo "generated marker: $OUT/generated.toml"
echo "runs: $("$HEADLESS" runs "$OUT" | wc -l)"
echo "experiments: $("$HEADLESS" experiments "$OUT" | wc -l)"
echo "datasets:"
"$HEADLESS" dataset list "$OUT"
du -sh "$OUT"
