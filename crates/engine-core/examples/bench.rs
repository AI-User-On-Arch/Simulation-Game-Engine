//! Dependency-free benchmark harness for the headless simulation core.
//!
//! Run in release mode:
//! ```text
//! cargo run --release -p engine-core --example bench
//! ```
//!
//! Measures `Simulation::step`, `snapshot` and `state_hash` across entity counts.
//! Each measurement does a warmup, then `RUNS` independent timed runs; per-run
//! spread (min/median/mean/max) is reported so a single lucky run is not used.
//! Prints human-readable lines and one JSON object per metric.

use std::hint::black_box;
use std::time::Instant;

use engine_core::{Scenario, SimConfig, Simulation};

const RUNS: usize = 7;
const SEED: u64 = 42;

/// (entity count, iterations per timed run) for the step benchmark.
/// Iterations are fixed per count so runs are comparable across machines.
const STEP_CASES: &[(u32, usize)] = &[(100, 20_000), (1_000, 10_000), (10_000, 1_000)];

/// (entity count, iterations per timed run) for snapshot / state_hash.
const READ_CASES: &[(u32, usize)] = &[(100, 2_000), (1_000, 500), (10_000, 100)];

/// (entity count, iterations per timed run) for physics (collision) stepping.
/// Densities are chosen so the bodies pile up and collide under gravity.
const PHYSICS_CASES: &[(u32, usize)] = &[(100, 2_000), (1_000, 400), (5_000, 80)];

/// (entity count, iterations per timed run) for dense dynamic cube/box physics
/// (AABB colliders, gravity, damping, friction/restitution + static box obstacles).
const CRATE_CASES: &[(u32, usize)] = &[(100, 500), (500, 150), (1_500, 40)];

/// Steps used by the physics determinism check.
const DETERMINISM_STEPS: u32 = 120;

/// Build a collision-heavy physics scenario in code: `balls` dynamic `ball`
/// spheres under gravity in a 1x1x1-ish box (half_extent 1.0), spawned as a
/// uniform box rule. Sizes shrink with count so the pile stays colliding.
fn physics_scenario(balls: u32) -> Scenario {
    let (size_min, size_max) = if balls <= 200 {
        (0.05, 0.07)
    } else if balls <= 1_500 {
        (0.035, 0.05)
    } else {
        (0.022, 0.032)
    };
    let source = format!(
        r#"seed = {SEED}
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.5
friction = 0.2

[[spawn]]
kind = "ball"
count = {balls}
distribution = "uniform"
region = {{ type = "box", min = [-0.8, 0.0, -0.8], max = [0.8, 1.0, 0.8] }}
overrides = {{ size = {{ min = {size_min}, max = {size_max} }}, speed = {{ min = 0.0, max = 0.4 }} }}
"#
    );
    let scenario = Scenario::from_toml_str(&source).expect("physics bench scenario parses");
    assert!(
        scenario.validate().is_empty(),
        "physics bench scenario invalid: {:?}",
        scenario.validate()
    );
    scenario
}

/// Build a collision-heavy dynamic-box scenario in code: `crates` dynamic
/// cube-shape physics bodies (AABB colliders) under gravity plus three static
/// box obstacles, spawned as a uniform box rule.
fn crate_scenario(crates: u32) -> Scenario {
    let (size_min, size_max) = if crates <= 200 {
        (0.05, 0.07)
    } else if crates <= 700 {
        (0.035, 0.05)
    } else {
        (0.022, 0.032)
    };
    let source = format!(
        r#"seed = {SEED}
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.5
friction = 0.25

[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.05, min = 0.005, max = 0.25 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.05, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.25, min = 0.0, max = 1.0 }} }}

[kinds.obstacle]
behavior = "static"
shape = "box"

[[entities]]
kind = "obstacle"
position = [-0.65, 0.15, -0.65]
params = {{ size = 0.15 }}

[[entities]]
kind = "obstacle"
position = [0.65, 0.15, 0.65]
params = {{ size = 0.15 }}

[[entities]]
kind = "obstacle"
position = [0.0, 0.3, -0.65]
params = {{ size = 0.12 }}

[[spawn]]
kind = "crate"
count = {crates}
distribution = "uniform"
region = {{ type = "box", min = [-0.8, 0.0, -0.8], max = [0.8, 1.0, 0.8] }}
overrides = {{ size = {{ min = {size_min}, max = {size_max} }}, speed = {{ min = 0.0, max = 0.4 }} }}
"#
    );
    let scenario = Scenario::from_toml_str(&source).expect("crate bench scenario parses");
    assert!(
        scenario.validate().is_empty(),
        "crate bench scenario invalid: {:?}",
        scenario.validate()
    );
    assert_eq!(
        scenario.effective_kinds()["crate"].effective_shape(),
        engine_core::Shape::Cube
    );
    scenario
}

struct Spread {
    min_ns: f64,
    median_ns: f64,
    mean_ns: f64,
    max_ns: f64,
}

fn summarize(mut samples: Vec<f64>) -> Spread {
    assert!(!samples.is_empty());
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_ns = samples[0];
    let max_ns = samples[samples.len() - 1];
    let mean_ns = samples.iter().sum::<f64>() / samples.len() as f64;
    let median_ns = if samples.len() % 2 == 1 {
        samples[samples.len() / 2]
    } else {
        (samples[samples.len() / 2 - 1] + samples[samples.len() / 2]) / 2.0
    };
    Spread {
        min_ns,
        median_ns,
        mean_ns,
        max_ns,
    }
}

fn report(metric: &str, entities: u32, iters: usize, spread: &Spread, units_per_sec: Option<f64>) {
    let per_sec = units_per_sec.unwrap_or_else(|| 1.0e9 / spread.median_ns);
    println!(
        "{metric:<12} count={entities:<6} runs={RUNS} iters={iters:<6} \
         median_ns={:.1} mean_ns={:.1} min_ns={:.1} max_ns={:.1} per_sec={:.0}",
        spread.median_ns, spread.mean_ns, spread.min_ns, spread.max_ns, per_sec
    );
    println!(
        "{{\"metric\":\"{metric}\",\"count\":{entities},\"runs\":{RUNS},\"iters\":{iters},\
         \"median_ns\":{:.1},\"mean_ns\":{:.1},\"min_ns\":{:.1},\"max_ns\":{:.1},\"per_sec\":{:.0}}}",
        spread.median_ns, spread.mean_ns, spread.min_ns, spread.max_ns, per_sec
    );
}

fn bench_physics_metric(
    metric: &str,
    scenario: Scenario,
    entities: u32,
    total_entities: u32,
    iters: usize,
) {
    let mut sim = scenario.build().expect("physics scenario builds");
    assert_eq!(sim.view().len(), total_entities as usize);
    // Warmup: let bodies fall/settle into collisions and prime caches.
    sim.step_n(120);

    let mut per_iter_ns = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..iters {
            sim.step();
            black_box(&sim);
        }
        let elapsed = start.elapsed().as_nanos() as f64;
        per_iter_ns.push(elapsed / iters as f64);
    }
    black_box(sim.tick());

    let spread = summarize(per_iter_ns);
    let ns_per_entity = spread.median_ns / entities as f64;
    let entities_per_sec = entities as f64 * 1.0e9 / spread.median_ns;
    println!(
        "{metric} count={entities:<6} runs={RUNS} iters={iters:<6} \
         median_ns={:.1} mean_ns={:.1} min_ns={:.1} max_ns={:.1} \
         ns_per_entity={ns_per_entity:.2} per_sec={entities_per_sec:.0}",
        spread.median_ns, spread.mean_ns, spread.min_ns, spread.max_ns
    );
    println!(
        "{{\"metric\":\"{metric}\",\"count\":{entities},\"runs\":{RUNS},\"iters\":{iters},\
         \"median_ns\":{:.1},\"mean_ns\":{:.1},\"min_ns\":{:.1},\"max_ns\":{:.1},\
         \"ns_per_entity\":{ns_per_entity:.2},\"per_sec\":{entities_per_sec:.0}}}",
        spread.median_ns, spread.mean_ns, spread.min_ns, spread.max_ns
    );
}

fn bench_physics(entities: u32, iters: usize) {
    bench_physics_metric(
        "physics_step",
        physics_scenario(entities),
        entities,
        entities,
        iters,
    );
}

fn bench_crate_physics(entities: u32, iters: usize) {
    bench_physics_metric(
        "box_physics_step",
        crate_scenario(entities),
        entities,
        entities + 3,
        iters,
    );
}

fn bench_physics_determinism_metric(
    metric: &str,
    cases: &[(u32, usize)],
    scenario_for: fn(u32) -> Scenario,
) {
    for &(entities, _) in cases {
        let scenario = scenario_for(entities);
        let mut a = scenario.build().expect("physics scenario builds");
        let mut b = scenario.build().expect("physics scenario builds");
        let initial = a.state_hash();
        a.step_n(DETERMINISM_STEPS);
        b.step_n(DETERMINISM_STEPS);
        let ha = a.state_hash();
        let hb = b.state_hash();
        let matched = ha == hb;
        println!(
            "{metric} count={entities:<6} steps={DETERMINISM_STEPS} \
             initial={:016x} hash={ha:016x} match={matched}",
            initial
        );
        println!(
            "{{\"metric\":\"{metric}\",\"count\":{entities},\"steps\":{DETERMINISM_STEPS},\
             \"initial_hash\":\"{:016x}\",\"final_hash\":\"{ha:016x}\",\"match\":{matched}}}",
            initial
        );
        assert!(matched, "{metric} failed for {entities} bodies");
        assert_ne!(ha, initial, "{metric} state did not change for {entities} bodies");
    }
}

fn bench_physics_determinism() {
    bench_physics_determinism_metric("physics_determinism", PHYSICS_CASES, physics_scenario);
    bench_physics_determinism_metric("box_physics_determinism", CRATE_CASES, crate_scenario);
}

fn bench_step(entities: u32, iters: usize) {
    let mut sim = Simulation::new(SimConfig {
        seed: SEED,
        particle_count: entities,
        ..Default::default()
    });
    // Warmup: spawn/query arrays hot, branch predictor and caches primed.
    sim.step_n(200);

    let mut per_iter_ns = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..iters {
            sim.step();
            black_box(&sim);
        }
        let elapsed = start.elapsed().as_nanos() as f64;
        per_iter_ns.push(elapsed / iters as f64);
    }
    black_box(sim.tick());

    let spread = summarize(per_iter_ns);
    let entities_per_sec = entities as f64 * 1.0e9 / spread.median_ns;
    report("step", entities, iters, &spread, Some(entities_per_sec));
}

fn bench_snapshot(entities: u32, iters: usize) {
    let sim = Simulation::new(SimConfig {
        seed: SEED,
        particle_count: entities,
        ..Default::default()
    });

    // Warmup.
    for _ in 0..20 {
        black_box(sim.snapshot());
    }

    let mut per_iter_ns = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..iters {
            black_box(sim.snapshot());
        }
        let elapsed = start.elapsed().as_nanos() as f64;
        per_iter_ns.push(elapsed / iters as f64);
    }
    let spread = summarize(per_iter_ns);
    report("snapshot", entities, iters, &spread, None);
}

fn bench_state_hash(entities: u32, iters: usize) {
    let sim = Simulation::new(SimConfig {
        seed: SEED,
        particle_count: entities,
        ..Default::default()
    });

    // Warmup.
    for _ in 0..20 {
        black_box(sim.state_hash());
    }

    let mut per_iter_ns = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..iters {
            black_box(sim.state_hash());
        }
        let elapsed = start.elapsed().as_nanos() as f64;
        per_iter_ns.push(elapsed / iters as f64);
    }
    let spread = summarize(per_iter_ns);
    report("state_hash", entities, iters, &spread, None);
}

fn main() {
    println!("# engine-core bench: runs={RUNS} seed={SEED} (times are per single step/op)");
    for &(entities, iters) in STEP_CASES {
        bench_step(entities, iters);
    }
    for &(entities, iters) in PHYSICS_CASES {
        bench_physics(entities, iters);
    }
    for &(entities, iters) in CRATE_CASES {
        bench_crate_physics(entities, iters);
    }
    bench_physics_determinism();
    for &(entities, iters) in READ_CASES {
        bench_snapshot(entities, iters);
        bench_state_hash(entities, iters);
    }
}
