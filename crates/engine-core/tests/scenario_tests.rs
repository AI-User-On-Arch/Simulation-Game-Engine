use std::path::PathBuf;

use engine_core::scenario::{self, Distribution, ParamRange, Region, SpawnRule};
use engine_core::{
    AssertDef, AssertOp, AssertTarget, EntityDef, MAX_EXTENDS_DEPTH, Scenario, Simulation,
    parse_state_hash,
};

fn demo_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/demo.toml")
}

fn tmp_path(name: &str) -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("engine-core-{name}-{}.toml", std::process::id()))
}

fn spawn_rule(kind: &str, count: u32, region: Region, distribution: Distribution) -> SpawnRule {
    SpawnRule {
        kind: kind.to_string(),
        count,
        region,
        distribution,
        overrides: Default::default(),
    }
}

#[test]
fn demo_scenario_loads_validates_and_builds() {
    let sc = Scenario::load(demo_path()).expect("demo scenario loads");
    assert!(sc.validate().is_empty(), "demo issues: {:?}", sc.validate());
    assert_eq!(sc.seed, 41);
    let sim = sc.build().expect("demo builds");
    assert_eq!(sim.view().len(), 256);
    assert_eq!(sim.tick(), 0);
    // Deterministic: same scenario => same initial hash, same trajectory.
    let mut a = sc.build().unwrap();
    let mut b = Scenario::load(demo_path()).unwrap().build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    for _ in 0..120 {
        a.step();
        b.step();
    }
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.tick(), 120);
}

#[test]
fn reset_of_scenario_sim_restores_initial_state() {
    let sc = Scenario::load(demo_path()).unwrap();
    let mut sim = sc.build().unwrap();
    let initial = sim.state_hash();
    sim.step_n(50);
    assert_ne!(sim.state_hash(), initial);
    sim.reset();
    assert_eq!(sim.state_hash(), initial);
    assert_eq!(sim.tick(), 0);
}

#[test]
fn spawn_rules_are_seed_deterministic_and_seed_sensitive() {
    let mut sc = Scenario::default();
    sc.spawn_rules.push(spawn_rule(
        "particle",
        64,
        Region::Box {
            min: [-0.5; 3],
            max: [0.5; 3],
        },
        Distribution::Uniform,
    ));
    let h1 = sc.build().unwrap().state_hash();
    let h2 = sc.build().unwrap().state_hash();
    assert_eq!(h1, h2);
    sc.seed = 43;
    let h3 = sc.build().unwrap().state_hash();
    assert_ne!(h1, h3);
    assert!(sc.validate().is_empty());
}

#[test]
fn plane_and_grid_regions_work() {
    let mut sc = Scenario::default();
    sc.spawn_rules.push(spawn_rule(
        "particle",
        100,
        Region::Plane {
            axis: scenario::Axis::Y,
            at: 0.25,
            u: [-0.4, 0.4],
            v: [-0.4, 0.4],
        },
        Distribution::Uniform,
    ));
    sc.spawn_rules.push(spawn_rule(
        "particle",
        27,
        Region::Box {
            min: [-0.5, -0.5, -0.5],
            max: [0.5, 0.5, 0.5],
        },
        Distribution::Grid,
    ));
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let sim = sc.build().unwrap();
    let view = sim.view();
    assert_eq!(view.len(), 127);
    for p in &view[..100] {
        assert!((p.position[1] - 0.25).abs() < 1.0e-6, "plane y fixed: {p:?}");
    }
    // Grid entities are deterministic and identical across seeds (positions), while
    // uniform ones differ.
    let mut other = sc.clone();
    other.seed = 999;
    let a = sc.build().unwrap();
    let b = other.build().unwrap();
    let va = a.view();
    let vb = b.view();
    assert_eq!(va.len(), vb.len());
    for (pa, pb) in va[100..].iter().zip(&vb[100..]) {
        assert_eq!(pa.position, pb.position, "grid position independent of seed");
    }
    assert_ne!(a.state_hash(), b.state_hash());
}

#[test]
fn explicit_entity_params_and_velocity_are_applied() {
    let mut sc = Scenario::default();
    sc.entities.push(EntityDef {
        kind: "particle".to_string(),
        position: [0.1, -0.2, 0.3],
        velocity: Some([0.5, 0.0, 0.0]),
        rotation: [0.0, 0.0, 0.0],
        params: [("size".to_string(), 0.1)].into_iter().collect(),
        collider_boxes: Vec::new(),
        collider_ramp: None,
        collider_arc: None,
        conveyor: None,
        trigger_door: None,
        door: None,
        elevator: None,
        name: None,
        tags: Vec::new(),
    });
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let sim = sc.build().unwrap();
    let p = sim.view()[0];
    assert_eq!(p.position, [0.1, -0.2, 0.3]);
    assert_eq!(p.velocity, [0.5, 0.0, 0.0]);
    assert_eq!(p.size, 0.1);
}

#[test]
fn validation_reports_all_issues_with_field_paths() {
    let source = r#"
seed = 7
fixed_dt = -1.0
half_extent = 1.0

[[entities]]
kind = "rocket"
position = [0.0, 0.0, 0.0]

[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
params = { size = 99.0, mass = 1.0 }

[[spawn]]
kind = "particle"
count = 0
region = { type = "box", min = [0.5, -0.5, -0.5], max = [0.1, 0.5, 0.5] }
overrides = { speed = { min = -1.0, max = 2.0 } }
"#;
    let sc = Scenario::from_toml_str(source).expect("structurally valid TOML");
    let errors = sc.validate();
    let joined: String = errors.iter().map(|e| format!("{e}\n")).collect();
    assert!(errors.len() >= 5, "expected several issues, got:\n{joined}");
    for needle in [
        "fixed_dt",
        "entities[0].kind",
        "unknown kind 'rocket'",
        "entities[1].params.mass",
        "entities[1].params.size",
        "spawn[0].count",
        "spawn[0].region.min[0]",
        "spawn[0].overrides.speed",
    ] {
        assert!(joined.contains(needle), "missing '{needle}' in:\n{joined}");
    }
    // Every issue names a path and expected behavior.
    for e in &errors {
        assert!(!e.path.is_empty(), "error without path: {e}");
        assert!(e.message.contains("expected") || e.message.contains("unknown"), "{e}");
    }
}

#[test]
fn unknown_keys_are_rejected_at_parse_time() {
    let err = Scenario::from_toml_str("seed = 1\nnot_a_field = 2\n").unwrap_err();
    let text = err.to_string();
    assert!(text.contains("not_a_field"), "parse error should name key: {text}");

    let err = Scenario::from_toml_str(
        r#"
[[entities]]
kind = "particle"
position = [0, 0, 0]
bogus = 1
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");

    let err = Scenario::from_toml_str(
        r#"
[[spawn]]
kind = "particle"
count = 4
region = { type = "sphere", radius = 1.0 }
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("sphere"), "{err}");
}

#[test]
fn load_invalid_file_reports_path_and_validate_issues() {
    let path = tmp_path("bad");
    std::fs::write(
        &path,
        r#"
seed = 1
[[entities]]
kind = "particle"
position = [5.0, 0.0, 0.0]
"#,
    )
    .unwrap();
    let sc = Scenario::load(&path).unwrap();
    let issues = sc.validate();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].path, "entities[0].position[0]");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn unknown_param_in_entity_and_kind_override() {
    let mut sc = Scenario::default();
    sc.kinds.insert(
        "blob".to_string(),
        engine_core::KindDef {
            behavior: scenario::Behavior::Bounce,
            shape: None,
            asset: None,
            params: [(
                "size".to_string(),
                scenario::ParamDef {
                    ty: scenario::ParamType::F32,
                    default: 0.05,
                    min: 0.01,
                    max: 0.2,
                    unit: None,
                },
            )]
            .into_iter()
            .collect(),
        },
    );
    // Custom kind inherits built-in bounce params: speed is still known.
    let mut e = EntityDef {
        kind: "blob".to_string(),
        position: [0.0; 3],
        velocity: None,
        rotation: [0.0, 0.0, 0.0],
        params: Default::default(),
        collider_boxes: Vec::new(),
        collider_ramp: None,
        collider_arc: None,
        conveyor: None,
        trigger_door: None,
        door: None,
        elevator: None,
        name: None,
        tags: Vec::new(),
    };
    e.params.insert("bogus".to_string(), 1.0);
    sc.entities.push(e);
    let issues = sc.validate();
    assert!(issues.iter().any(|i| i.path == "entities[0].params.bogus"), "{issues:?}");
}

#[test]
fn save_load_round_trip_preserves_state_hash() {
    let sc = Scenario::load(demo_path()).unwrap();
    let path = tmp_path("roundtrip");
    sc.save(&path).unwrap();
    let reloaded = Scenario::load(&path).unwrap();
    assert_eq!(sc, reloaded);
    assert_eq!(sc.build().unwrap().state_hash(), reloaded.build().unwrap().state_hash());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn edit_primitives_validate_and_round_trip() {
    let mut sc = Scenario::load(demo_path()).unwrap();
    // add_entity
    let idx = sc.add_entity("particle", [0.0, 0.0, 0.0]).unwrap();
    assert_eq!(idx, 1);
    assert!(sc.add_entity("particle", [5.0, 0.0, 0.0]).is_err());
    assert!(sc.add_entity("nope", [0.0, 0.0, 0.0]).is_err());
    // set_entity_param
    sc.set_entity_param(idx, "size", 0.08).unwrap();
    assert!(sc.set_entity_param(idx, "size", 5.0).is_err());
    assert!(sc.set_entity_param(idx, "bogus", 1.0).is_err());
    // move_entity
    sc.move_entity(idx, [0.25, -0.25, 0.5]).unwrap();
    assert!(sc.move_entity(idx, [9.0, 0.0, 0.0]).is_err());
    assert!(sc.move_entity(999, [0.0, 0.0, 0.0]).is_err());
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let expected_hash = sc.build().unwrap().state_hash();

    let path = tmp_path("edit");
    sc.save(&path).unwrap();
    let reloaded = Scenario::load(&path).unwrap();
    assert_eq!(reloaded.entities[1].position, [0.25, -0.25, 0.5]);
    assert_eq!(reloaded.entities[1].params.get("size"), Some(&0.08));
    assert_eq!(reloaded.build().unwrap().state_hash(), expected_hash);
    let mut again = reloaded;
    // remove_entity
    let removed = again.remove_entity(idx).unwrap();
    assert_eq!(removed.kind, "particle");
    assert!(again.remove_entity(999).is_err());
    assert_eq!(again.entities.len(), 1);
    assert!(again.validate().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn schema_is_generated_and_mentions_real_definitions() {
    let s = scenario::schema();
    assert!(s.len() > 200);
    for needle in [
        "seed",
        "fixed_dt",
        "half_extent",
        "kinds.",
        "particle",
        "behavior",
        "bounce",
        "size",
        "speed",
        "default",
        "min",
        "max",
        "unit",
        "entities",
        "position",
        "velocity",
        "params",
        "spawn",
        "count",
        "region",
        "box",
        "plane",
        "uniform",
        "grid",
        "overrides",
        "16384",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
    // Param defaults/ranges come from code, not prose.
    let kinds = scenario::builtin_kinds();
    let size = &kinds["particle"].params["size"];
    assert!(s.contains(&format!("default = {}", size.default)));
    assert!(s.contains(&format!("min = {}", size.min)));
}

#[test]
fn total_entity_limit_is_enforced() {
    let mut sc = Scenario::default();
    sc.spawn_rules.push(spawn_rule(
        "particle",
        16_384,
        Region::Box {
            min: [-0.5; 3],
            max: [0.5; 3],
        },
        Distribution::Uniform,
    ));
    sc.spawn_rules.push(spawn_rule(
        "particle",
        1,
        Region::Box {
            min: [-0.5; 3],
            max: [0.5; 3],
        },
        Distribution::Uniform,
    ));
    let issues = sc.validate();
    assert!(issues.iter().any(|i| i.path == "spawn"), "{issues:?}");
}

#[test]
fn fixed_override_in_spawn_round_trips() {
    let mut sc = Scenario::default();
    let mut rule = spawn_rule(
        "particle",
        4,
        Region::Box {
            min: [-0.5; 3],
            max: [0.5; 3],
        },
        Distribution::Uniform,
    );
    rule.overrides.insert("size".to_string(), ParamRange::Fixed(0.05));
    rule.overrides.insert(
        "speed".to_string(),
        ParamRange::Range { min: 0.2, max: 0.4 },
    );
    sc.spawn_rules.push(rule);
    let path = tmp_path("override");
    sc.save(&path).unwrap();
    let reloaded = Scenario::load(&path).unwrap();
    assert_eq!(reloaded, sc);
    let sim = reloaded.build().unwrap();
    assert_eq!(sim.view().len(), 4);
    let _ = std::fs::remove_file(&path);
    let _ = Simulation::from_scenario(&reloaded).unwrap();
}

// --- Declarative assertions ([[asserts]]) -----------------------------------

const ASSERT_SCENARIO: &str = r#"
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
step = 0
target = "entity_count"
op = "eq"
value = 5

[[asserts]]
step = 1
target = "entity"
entity = 0
field = "position.x"
op = "between"
min = 0.1
max = 0.2

[[asserts]]
step = 2
target = "min_speed"
op = "gt"
value = 0.0

[[asserts]]
step = 0
target = "entity"
entity = 0
field = "param.size"
op = "eq"
value = 0.045
"#;

#[test]
fn asserts_parse_validate_and_pass() {
    let sc = Scenario::from_toml_str(ASSERT_SCENARIO).expect("asserts parse");
    assert_eq!(sc.asserts.len(), 4);
    assert!(sc.validate().is_empty(), "validation issues: {:?}", sc.validate());

    let text = sc.to_toml_string().unwrap();
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    assert!(text.contains("[[asserts]]"));

    let report = sc.evaluate_asserts().expect("evaluate");
    assert!(report.passed, "report failed: {report:?}");
    assert_eq!(report.checked, 4);
    assert_eq!(report.failed, 0);
    assert_eq!(report.final_tick, 2);
    assert_eq!(report.steps_run, 2);
    // Outcomes are returned in declaration order, not evaluation order.
    let indices: Vec<usize> = report.results.iter().map(|r| r.index).collect();
    assert_eq!(indices, vec![0, 1, 2, 3]);
    assert_eq!(report.results[0].step, 0);
    assert_eq!(report.results[1].step, 1);
    assert!(report.results[1].target.contains("entity#0.position.x"));
    assert!(report.failures().next().is_none());

    // Determinism: repeated evaluation is identical and matches stepping the sim.
    let again = sc.evaluate_asserts().unwrap();
    assert_eq!(report, again);
    let mut sim = sc.build().unwrap();
    sim.step_n(2);
    assert_eq!(report.final_state_hash, sim.state_hash());
    assert_eq!(report.final_state_hash_hex(), format!("{:016x}", sim.state_hash()));
    assert_eq!(engine_core::evaluate_asserts(&sc).unwrap(), report);

    // evaluate_asserts_on with a fresh sim advances it too.
    let mut sim2 = sc.build().unwrap();
    let r2 = sc.evaluate_asserts_on(&mut sim2).unwrap();
    assert_eq!(r2, report);
    assert_eq!(sim2.tick(), 2);
}

#[test]
fn failing_assert_reports_actual_vs_expected() {
    let source = r#"
seed = 3
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
velocity = [0.5, 0.0, 0.0]

[[asserts]]
step = 1
target = "entity_count"
op = "eq"
value = 99

[[asserts]]
step = 0
target = "mean_speed"
op = "between"
min = 5.0
max = 6.0

[[asserts]]
step = 0
target = "state_hash"
op = "eq"
hash = "0000000000000000"

[[asserts]]
step = 0
target = "entity"
entity = 0
field = "velocity.x"
op = "eq"
value = 0.5
"#;
    let sc = Scenario::from_toml_str(source).unwrap();
    let report = sc.evaluate_asserts().unwrap();
    assert!(!report.passed);
    assert_eq!(report.checked, 4);
    assert_eq!(report.failed, 3);
    assert_eq!(report.results.len(), 4);

    let r0 = &report.results[0];
    assert_eq!(r0.step, 1);
    assert!(!r0.passed);
    assert_eq!(r0.actual, "1.000000");
    assert_eq!(r0.expected, "99.000000");
    let r1 = &report.results[1];
    assert!(!r1.passed);
    assert_eq!(r1.expected, "[5.000000, 6.000000]");
    assert_eq!(r1.actual, "0.500000");
    let r2 = &report.results[2];
    assert!(!r2.passed);
    assert_eq!(r2.target, "state_hash");
    assert_eq!(r2.expected, "0000000000000000");
    assert_eq!(r2.actual.len(), 16);
    assert!(report.results[3].passed);
    assert_eq!(report.failures().count(), 3);
}

fn assert_issues(source: &str) -> Vec<engine_core::ScenarioError> {
    let sc = Scenario::from_toml_str(source).expect("structurally valid TOML");
    sc.validate()
}

#[test]
fn invalid_assert_definitions_validate_with_paths() {
    // Unknown target/op are rejected at parse time.
    let err = Scenario::from_toml_str(
        "[[asserts]]\ntarget = \"bogus\"\nop = \"eq\"\nvalue = 1.0\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");
    let err = Scenario::from_toml_str(
        "[[asserts]]\ntarget = \"entity_count\"\nop = \"nope\"\nvalue = 1.0\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");
    // Unknown key inside an assertion is rejected.
    let err = Scenario::from_toml_str(
        "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1.0\nbogus = 1\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");

    let cases: &[(&str, &str)] = &[
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\n",
            "asserts[0].value",
        ),
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"between\"\nmin = 1.0\n",
            "asserts[0].max",
        ),
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"between\"\nmin = 3.0\nmax = 1.0\n",
            "asserts[0].min",
        ),
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1.0\nmin = 0.0\n",
            "asserts[0].min",
        ),
        (
            "[[asserts]]\ntarget = \"entity\"\nop = \"eq\"\nvalue = 1.0\n",
            "asserts[0].entity",
        ),
        (
            "[[asserts]]\ntarget = \"entity\"\nentity = 0\nop = \"eq\"\nvalue = 1.0\n",
            "asserts[0].field",
        ),
        (
            "[[asserts]]\ntarget = \"entity\"\nentity = 0\nfield = \"bogus\"\nop = \"eq\"\nvalue = 1.0\n",
            "asserts[0].field",
        ),
        (
            "[[asserts]]\ntarget = \"entity\"\nentity = 99\nfield = \"speed\"\nop = \"eq\"\nvalue = 1.0\n",
            "asserts[0].entity",
        ),
        (
            "[[asserts]]\ntarget = \"state_hash\"\nop = \"eq\"\n",
            "asserts[0].hash",
        ),
        (
            "[[asserts]]\ntarget = \"state_hash\"\nop = \"eq\"\nhash = \"nothex\"\n",
            "asserts[0].hash",
        ),
        (
            "[[asserts]]\ntarget = \"state_hash\"\nop = \"lt\"\nhash = \"abcd\"\n",
            "asserts[0].op",
        ),
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1.0\nhash = \"abcd\"\n",
            "asserts[0].hash",
        ),
        (
            "[[asserts]]\ntarget = \"mean_speed\"\nop = \"eq\"\nvalue = 1.0\nentity = 0\n",
            "asserts[0].entity",
        ),
        (
            "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1.0\nstep = 1000001\n",
            "asserts[0].step",
        ),
    ];
    for (snippet, needle) in cases {
        let issues = assert_issues(snippet);
        let joined: String = issues.iter().map(|e| format!("{e}\n")).collect();
        assert!(
            issues.iter().any(|e| e.path == *needle),
            "missing path {needle} for snippet:\n{snippet}\nerrors:\n{joined}"
        );
    }
    // Invalid assert blocks make build/evaluate fail without panicking.
    let bad = Scenario::from_toml_str(
        "[[asserts]]\ntarget = \"entity_count\"\nop = \"eq\"\n",
    )
    .unwrap();
    assert!(bad.build().is_err());
    assert!(bad.evaluate_asserts().is_err());
}

#[test]
fn state_hash_assert_passes_and_detects_drift() {
    let mut sc = Scenario::from_toml_str(ASSERT_SCENARIO).unwrap();
    let baseline = sc.evaluate_asserts().unwrap();
    let baseline_hash = baseline.final_state_hash;
    let hex = baseline.final_state_hash_hex();
    // Append a hash assertion on the scenario struct.
    let hash_assert = AssertDef {
        step: 2,
        target: AssertTarget::StateHash,
        entity: None,
        field: None,
        op: AssertOp::Eq,
        value: None,
        min: None,
        max: None,
        hash: Some(hex.clone()),
    };
    sc.asserts.push(hash_assert.clone());
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let report = sc.evaluate_asserts().unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.results.last().unwrap().actual, hex);

    // Any edit that changes the state makes the pinned hash assertion fail.
    sc.entities[0].position[0] += 0.001;
    let report = sc.evaluate_asserts().unwrap();
    assert!(!report.passed);
    let last = report.results.last().unwrap();
    assert_eq!(last.expected, hex);
    assert_ne!(last.actual, hex);

    // hash parsing accepts both forms.
    assert_eq!(parse_state_hash(&hex), Some(baseline_hash));
    assert_eq!(parse_state_hash(&format!("0x{hex}")), Some(baseline_hash));
    assert_eq!(parse_state_hash("xyz"), None);
    let mut ne = hash_assert;
    ne.op = AssertOp::Ne;
    sc.asserts.clear();
    sc.asserts.push(ne);
    assert!(sc.evaluate_asserts().unwrap().passed);
}

#[test]
fn evaluate_asserts_on_rejects_past_step_and_handles_no_asserts() {
    let sc = Scenario::from_toml_str(ASSERT_SCENARIO).unwrap();
    let mut sim = sc.build().unwrap();
    sim.step_n(1);
    // ASSERT_SCENARIO has step-0 assertions: evaluating now is an error, not a panic.
    let err = sc.evaluate_asserts_on(&mut sim).unwrap_err();
    assert!(err.to_string().contains("asserts["), "{err}");
    assert!(err.to_string().contains("before current simulation tick"), "{err}");

    // No asserts => trivially passing, no stepping.
    let plain = Scenario::from_toml_str(
        "seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    assert!(plain.asserts.is_empty());
    let report = plain.evaluate_asserts().unwrap();
    assert!(report.passed);
    assert_eq!(report.checked, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.steps_run, 0);
    assert_eq!(report.results.len(), 0);
    let mut sim = plain.build().unwrap();
    let on = plain.evaluate_asserts_on(&mut sim).unwrap();
    assert_eq!(on.final_tick, 0);
    assert_eq!(on.steps_run, 0);
    assert_eq!(on.final_state_hash, sim.state_hash());
}

#[test]
fn schema_mentions_assertions_and_validate_reports_assert_paths() {
    let s = scenario::schema();
    for needle in [
        "[[asserts]]",
        "entity_count",
        "state_hash",
        "between",
        "min_speed",
        "position.x",
        "param.size",
        "eq",
        "ne",
        "lt",
        "le",
        "gt",
        "ge",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
    // Demo scenario remains assert-free and valid; adding a bad assert only adds its issue.
    let mut demo = Scenario::load(demo_path()).unwrap();
    assert!(demo.asserts.is_empty());
    assert!(demo.validate().is_empty());
    demo.asserts.push(AssertDef {
        step: 0,
        target: AssertTarget::EntityCount,
        entity: None,
        field: None,
        op: AssertOp::Between,
        value: Some(3.0),
        min: None,
        max: None,
        hash: None,
    });
    let issues = demo.validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"asserts[0].value"), "{issues:?}");
    assert!(paths.contains(&"asserts[0].min"), "{issues:?}");
    assert!(paths.contains(&"asserts[0].max"), "{issues:?}");
}

// --- Scenario composition (extends) -----------------------------------------

fn write_tmp(name: &str, content: &str) -> PathBuf {
    let path = tmp_path(name);
    std::fs::write(&path, content).unwrap();
    path
}

fn tmp_name(name: &str) -> String {
    tmp_path(name)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn ext_base_toml() -> &'static str {
    r#"
seed = 7
fixed_dt = 0.02
half_extent = 2.0

[kinds.particle]
behavior = "bounce"
[kinds.particle.params.size]
type = "f32"
default = 0.05
min = 0.005
max = 0.25
unit = "world units"

[[entities]]
kind = "particle"
position = [0.1, 0.2, 0.3]
velocity = [0.1, 0.0, 0.0]

[[spawn]]
kind = "particle"
count = 3
region = { type = "box", min = [-0.5, -0.5, -0.5], max = [0.5, 0.5, 0.5] }

[[asserts]]
step = 0
target = "entity_count"
op = "ge"
value = 4
"#
}

#[test]
fn extends_inherits_scalars_and_appends_lists_and_kinds() {
    let base_path = write_tmp("extbase", ext_base_toml());
    let base_name = tmp_name("extbase");
    let variant = format!(
        r#"
extends = "{base_name}"
fixed_dt = 0.01

[kinds.particle]
behavior = "bounce"
[kinds.particle.params.size]
type = "f32"
default = 0.06
min = 0.005
max = 0.25
unit = "world units"

[kinds.blob]
behavior = "bounce"
[kinds.blob.params.size]
type = "f32"
default = 0.08
min = 0.01
max = 0.2

[[entities]]
kind = "particle"
position = [0.4, -0.3, 0.2]
velocity = [0.0, 0.2, 0.0]

[[spawn]]
kind = "particle"
count = 2
region = {{ type = "box", min = [-0.4, -0.4, -0.4], max = [0.4, 0.4, 0.4] }}

[[asserts]]
step = 0
target = "entity_count"
op = "eq"
value = 7
"#
    );
    let variant_path = write_tmp("extvar", &variant);
    let sc = Scenario::load(&variant_path).expect("variant loads");

    // Scalars: fixed_dt overridden, seed/half_extent inherited from base.
    assert_eq!(sc.seed, 7);
    assert!((sc.fixed_dt - 0.01).abs() < 1.0e-7);
    assert_eq!(sc.half_extent, 2.0);
    assert_eq!(sc.extends.as_deref(), Some(base_name.as_str()));

    // Lists append base then child.
    assert_eq!(sc.entities.len(), 2);
    assert_eq!(sc.entities[0].position, [0.1, 0.2, 0.3]);
    assert_eq!(sc.entities[1].position, [0.4, -0.3, 0.2]);
    assert_eq!(sc.spawn_rules.len(), 2);
    assert_eq!(sc.spawn_rules[0].count, 3);
    assert_eq!(sc.spawn_rules[1].count, 2);
    assert_eq!(sc.asserts.len(), 2);
    assert_eq!(sc.asserts[0].target, AssertTarget::EntityCount);
    assert_eq!(sc.asserts[0].op, AssertOp::Ge);
    assert_eq!(sc.asserts[1].op, AssertOp::Eq);

    // Kinds merge per kind and param: particle size overridden, speed built-in kept,
    // new blob kind added.
    let kinds = sc.effective_kinds();
    assert_eq!(kinds["particle"].params["size"].default, 0.06);
    assert_eq!(kinds["particle"].params["speed"].default, 0.6);
    assert!(kinds.contains_key("blob"));
    assert_eq!(kinds["blob"].params["size"].default, 0.08);

    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let report = sc.evaluate_asserts().unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.checked, 2);

    // Deterministic: merged build matches manual expectation and is repeatable.
    let mut a = sc.build().unwrap();
    let mut b = Scenario::load(&variant_path).unwrap().build().unwrap();
    assert_eq!(a.view().len(), 7);
    assert_eq!(a.state_hash(), b.state_hash());
    a.step_n(30);
    b.step_n(30);
    assert_eq!(a.state_hash(), b.state_hash());
    let _ = base_path;
    let _ = std::fs::remove_file(tmp_path("extvar"));
    let _ = std::fs::remove_file(tmp_path("extbase"));
}

#[test]
fn extends_scalar_override_and_pathless_loads() {
    let base_path = write_tmp("extbase2", ext_base_toml());
    let base_name = tmp_name("extbase2");
    let variant = format!("extends = \"{base_name}\"\nseed = 99\n");
    // Pathless load cannot resolve a relative extends.
    let err = Scenario::from_toml_str(&variant).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("extends") && text.contains("from_toml_str_with_base"), "{text}");
    // With a base directory the same source resolves.
    let sc = Scenario::from_toml_str_with_base(&variant, "/tmp/opencode").unwrap();
    assert_eq!(sc.seed, 99, "child scalar overrides base");
    assert!((sc.fixed_dt - 0.02).abs() < 1.0e-7, "fixed_dt inherited");
    assert_eq!(sc.half_extent, 2.0, "half_extent inherited");
    assert_eq!(sc.entities.len(), 1);
    assert_eq!(sc.spawn_rules.len(), 1);
    assert_eq!(sc.extends.as_deref(), Some(base_name.as_str()));
    // No extends => from_toml_str still works normally.
    let plain = Scenario::from_toml_str("seed = 5\n").unwrap();
    assert_eq!(plain.seed, 5);
    assert_eq!(plain.extends, None);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn extends_cycle_missing_and_depth_errors() {
    // Cycle a -> b -> a.
    let a_name = tmp_name("cyca");
    let b_name = tmp_name("cycb");
    write_tmp("cyca", &format!("extends = \"{b_name}\"\nseed = 1\n"));
    write_tmp("cycb", &format!("extends = \"{a_name}\"\nseed = 2\n"));
    let err = Scenario::load(tmp_path("cyca")).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("cycle"), "expected cycle error, got: {text}");
    assert!(text.contains(&a_name), "{text}");

    // Self-cycle.
    let self_name = tmp_name("selfcyc");
    write_tmp("selfcyc", &format!("extends = \"{self_name}\"\n"));
    let err = Scenario::load(tmp_path("selfcyc")).unwrap_err();
    assert!(err.to_string().contains("cycle"), "{err}");

    // Missing base names the path.
    let miss = tmp_name("missingbase");
    write_tmp("misschild", &format!("extends = \"{miss}\"\n"));
    let err = Scenario::load(tmp_path("misschild")).unwrap_err();
    let text = err.to_string();
    assert!(text.contains(&miss), "missing base path not named: {text}");
    assert!(text.contains("cannot read scenario file"), "{text}");

    // Depth limit: MAX_EXTENDS_DEPTH + 1 hops fails; one hop fewer works.
    let n = (MAX_EXTENDS_DEPTH + 2) as usize;
    for i in 0..n {
        let body = if i + 1 < n {
            format!("extends = \"{}\"\n", tmp_name(&format!("depth{}", i + 1)))
        } else {
            "seed = 3\n".to_string()
        };
        write_tmp(&format!("depth{i}"), &body);
    }
    let err = Scenario::load(tmp_path("depth0")).unwrap_err();
    assert!(err.to_string().contains("depth limit"), "{err}");
    let ok = Scenario::load(tmp_path("depth1"));
    assert!(ok.is_ok(), "MAX_EXTENDS_DEPTH chain should load: {ok:?}");
    for i in 0..n {
        let _ = std::fs::remove_file(tmp_path(&format!("depth{i}")));
    }
    let _ = std::fs::remove_file(tmp_path("cyca"));
    let _ = std::fs::remove_file(tmp_path("cycb"));
    let _ = std::fs::remove_file(tmp_path("selfcyc"));
    let _ = std::fs::remove_file(tmp_path("misschild"));
}

#[test]
fn extends_save_round_trip_preserves_small_variant() {
    let base_path = write_tmp("rtbase", ext_base_toml());
    let base_name = tmp_name("rtbase");
    let variant = format!(
        r#"
extends = "{base_name}"
seed = 5

[kinds.particle]
behavior = "bounce"
[kinds.particle.params.size]
type = "f32"
default = 0.06
min = 0.005
max = 0.25
unit = "world units"

[[entities]]
kind = "particle"
position = [0.4, -0.3, 0.2]
velocity = [0.0, 0.2, 0.0]

[[asserts]]
step = 0
target = "entity_count"
op = "eq"
value = 5
"#
    );
    let var_path = tmp_path("rtvar");
    std::fs::write(&var_path, &variant).unwrap();
    let sc = Scenario::load(&var_path).expect("variant loads");
    assert_eq!(sc.seed, 5);
    assert_eq!(sc.entities.len(), 2);
    assert_eq!(sc.spawn_rules.len(), 1);
    assert_eq!(sc.asserts.len(), 2);
    assert_eq!(sc.effective_kinds()["particle"].params["size"].default, 0.06);
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let hash = sc.build().unwrap().state_hash();

    // Saved variant stays small: keeps extends, only child additions/overrides.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains(&format!("extends = \"{base_name}\"")), "{text}");
    assert!(text.contains("seed = 5"), "{text}");
    assert_eq!(text.matches("[[entities]]").count(), 1, "{text}");
    assert!(!text.contains("[[spawn]]"), "base spawn rules must not be duplicated:\n{text}");
    assert_eq!(text.matches("[[asserts]]").count(), 1, "{text}");
    assert!(text.contains("[kinds.particle.params.size]"), "{text}");
    assert!(!text.contains("0.1,"), "base entity position leaked into variant:\n{text}");

    sc.save(&var_path).unwrap();
    let reloaded = Scenario::load(&var_path).unwrap();
    assert_eq!(reloaded.extends, sc.extends);
    assert_eq!(reloaded.validate().len(), 0);
    assert_eq!(reloaded.seed, sc.seed);
    assert_eq!(reloaded.entities, sc.entities);
    assert_eq!(reloaded.spawn_rules, sc.spawn_rules);
    assert_eq!(reloaded.asserts, sc.asserts);
    assert_eq!(reloaded.build().unwrap().state_hash(), hash);
    assert_eq!(reloaded, sc);
    let report = reloaded.evaluate_asserts().unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.final_state_hash, hash);

    // Editor-style append on the resolved variant still saves a small valid variant.
    let mut edited = sc.clone();
    edited.add_entity("particle", [0.2, 0.2, 0.2]).unwrap();
    let edited_text = edited.to_toml_string().unwrap();
    assert!(edited_text.contains(&format!("extends = \"{base_name}\"")), "{edited_text}");
    assert_eq!(edited_text.matches("[[entities]]").count(), 2, "{edited_text}");
    let edit_path = tmp_path("rtedit");
    std::fs::write(&edit_path, &edited_text).unwrap();
    let edited_reloaded = Scenario::load(&edit_path).unwrap();
    assert_eq!(edited_reloaded.entities.len(), 3);
    assert_eq!(edited_reloaded.extends, sc.extends);
    assert_eq!(edited_reloaded.build().unwrap().state_hash(), edited.build().unwrap().state_hash());
    let _ = std::fs::remove_file(&edit_path);
    let _ = std::fs::remove_file(&var_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn extends_nested_chain_merges_and_resolves_relative_to_each_file() {
    let base_name = tmp_name("nbase");
    let mid_name = tmp_name("nmid");
    let base_path = write_tmp("nbase", ext_base_toml());
    let mid_path = write_tmp(
        "nmid",
        &format!(
            "extends = \"{base_name}\"\nfixed_dt = 0.005\n\n[[entities]]\nkind = \"particle\"\nposition = [0.3, 0.3, 0.3]\nvelocity = [0.0, 0.0, 0.3]\n"
        ),
    );
    let child_path = write_tmp(
        "nchild",
        &format!(
            "extends = \"{mid_name}\"\nseed = 11\n\n[[entities]]\nkind = \"particle\"\nposition = [0.5, 0.5, 0.5]\nvelocity = [0.1, 0.0, 0.0]\n\n[[asserts]]\nstep = 0\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 6\n"
        ),
    );

    let sc = Scenario::load(&child_path).expect("nested chain loads");
    assert_eq!(sc.extends.as_deref(), Some(mid_name.as_str()));
    assert_eq!(sc.seed, 11, "seed from child overrides base");
    assert!((sc.fixed_dt - 0.005).abs() < 1.0e-7, "fixed_dt from mid");
    assert_eq!(sc.half_extent, 2.0, "half_extent from base");
    // Explicit entities: base(1) + mid(1) + child(1) = 3; spawn 3 => 6 total.
    assert_eq!(sc.entities.len(), 3);
    assert_eq!(sc.entities[0].position, [0.1, 0.2, 0.3]);
    assert_eq!(sc.entities[1].position, [0.3, 0.3, 0.3]);
    assert_eq!(sc.entities[2].position, [0.5, 0.5, 0.5]);
    assert_eq!(sc.spawn_rules.len(), 1);
    assert_eq!(sc.asserts.len(), 2, "base assert + child assert");
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let hash = sc.build().unwrap().state_hash();
    let report = sc.evaluate_asserts().unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.final_state_hash, hash);

    // Saving the child keeps only the mid link and child's own delta.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains(&format!("extends = \"{mid_name}\"")), "{text}");
    assert!(!text.contains(&base_name), "indirect base must not be inlined:\n{text}");
    assert_eq!(text.matches("[[entities]]").count(), 1, "{text}");
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded.extends, sc.extends);
    assert_eq!(reloaded.entities, sc.entities);
    assert_eq!(reloaded.spawn_rules, sc.spawn_rules);
    assert_eq!(reloaded.asserts, sc.asserts);
    assert_eq!(reloaded.build().unwrap().state_hash(), hash);
    assert_eq!(reloaded.evaluate_asserts().unwrap().passed, true);

    // Loading the same nested chain twice is deterministic.
    let a = Scenario::load(&child_path).unwrap().build().unwrap().state_hash();
    let b = Scenario::load(&child_path).unwrap().build().unwrap().state_hash();
    assert_eq!(a, b);

    // Mid file still loads on its own (inherits base, own fixed_dt/entity).
    let mid = Scenario::load(&mid_path).unwrap();
    assert_eq!(mid.seed, 7);
    assert!((mid.fixed_dt - 0.005).abs() < 1.0e-7);
    assert_eq!(mid.entities.len(), 2);

    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&mid_path);
    let _ = std::fs::remove_file(&base_path);
}

// --- Physics behavior (behavior = "physics") --------------------------------

const PHYS_DROP: &str = r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -10.0, 0.0]
damping = 0.0
restitution = 0.5

[[entities]]
kind = "ball"
position = [0.0, 0.5, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.1 }
"#;

#[test]
fn physics_ball_falls_under_gravity_and_bounces_off_wall() {
    let sc = Scenario::from_toml_str(PHYS_DROP).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    let dt = sc.fixed_dt;
    assert_eq!(sim.gravity(), [0.0, -10.0, 0.0]);
    assert_eq!(sim.damping(), 0.0);
    assert_eq!(sim.restitution(), 0.5);
    let p0 = sim.view()[0];
    assert_eq!(p0.position, [0.0, 0.5, 0.0]);

    // First step: semi-implicit Euler: v += g*dt, p += v*dt.
    sim.step();
    let p1 = sim.view()[0];
    assert!((p1.velocity[1] - (-10.0 * dt)).abs() < 1.0e-5, "{p1:?}");
    assert!((p1.position[1] - (0.5 - 10.0 * dt * dt)).abs() < 1.0e-5, "{p1:?}");
    assert!(p1.position[1] < 0.5);

    // Keep stepping until the ball hits the floor (bound = half_extent - size = 0.9).
    let mut bounced = false;
    let mut min_y = f32::INFINITY;
    let mut prev_vy = p1.velocity[1];
    for _ in 0..300 {
        sim.step();
        let p = sim.view()[0];
        for c in p.position.iter().chain(p.velocity.iter()) {
            assert!(c.is_finite(), "non-finite physics state: {p:?}");
        }
        assert!(p.position[1].abs() <= 0.9 + 1.0e-4, "escaped box: {p:?}");
        min_y = min_y.min(p.position[1]);
        if prev_vy < 0.0 && p.velocity[1] > 0.0 {
            bounced = true;
            // Restitution scales the reflected speed (gravity applied before bounce).
            assert!(p.velocity[1] <= 0.5 * (-prev_vy) + 0.2, "restitution: {p:?}");
            break;
        }
        prev_vy = p.velocity[1];
    }
    assert!(bounced, "ball never bounced off the floor; min_y={min_y}");

    // Damping reduces speed when gravity is off.
    let damped = r#"
seed = 2
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
damping = 2.0
restitution = 0.5
[[entities]]
kind = "ball"
position = [0.0, 0.0, 0.0]
velocity = [4.0, 0.0, 0.0]
params = { size = 0.05 }
"#;
    let mut sim = Scenario::from_toml_str(damped).unwrap().build().unwrap();
    sim.step_n(60);
    let p = sim.view()[0];
    assert!(p.speed < 1.0 && p.speed > 0.1, "damping expected ~0.55, got {}", p.speed);
    assert!(p.velocity[0] > 0.0);
}

#[test]
fn physics_ball_ball_collision_changes_velocities() {
    let src = r#"
seed = 3
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
damping = 0.0
restitution = 1.0

[[entities]]
kind = "ball"
position = [-0.15, 0.0, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.1 }

[[entities]]
kind = "ball"
position = [0.15, 0.0, 0.0]
velocity = [-1.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    let before = sim.view();
    assert!(before[0].velocity[0] > 0.0 && before[1].velocity[0] < 0.0);
    // Closing speed 2 over an initial gap of 0.1: collision within ~3-4 steps.
    for _ in 0..8 {
        sim.step();
    }
    let after = sim.view();
    for p in &after {
        assert!(p.position.iter().all(|c| c.is_finite()));
        assert!(p.velocity.iter().all(|c| c.is_finite()));
    }
    // Equal-size elastic collision: velocities swapped (x components reversed).
    assert!(after[0].velocity[0] < -0.5, "ball 0 should bounce back: {after:?}");
    assert!(after[1].velocity[0] > 0.5, "ball 1 should move right: {after:?}");
    assert!((after[0].velocity[0] + 1.0).abs() < 0.15, "{after:?}");
    assert!((after[1].velocity[0] - 1.0).abs() < 0.15, "{after:?}");
    // Separation maintained after the collision impulse.
    let dx = after[0].position[0] - after[1].position[0];
    let dist = (dx * dx
        + (after[0].position[1] - after[1].position[1]).powi(2)
        + (after[0].position[2] - after[1].position[2]).powi(2))
    .sqrt();
    assert!(dist >= 0.199, "balls still overlapping after collision: dist={dist}");
}

const PHYS_MIX: &str = r#"
seed = 42
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -8.0, 0.0]
damping = 0.05
restitution = 0.75

[[entities]]
kind = "ball"
position = [-0.8, 1.2, 0.0]
velocity = [0.8, 0.0, 0.0]
params = { size = 0.09 }

[[spawn]]
kind = "ball"
count = 8
distribution = "uniform"
region = { type = "box", min = [-1.2, 0.0, -1.2], max = [1.2, 1.5, 1.2] }
overrides = { size = { min = 0.05, max = 0.09 }, speed = { min = 0.0, max = 0.8 } }

[[asserts]]
step = 0
target = "entity_count"
op = "eq"
value = 9

[[asserts]]
step = 60
target = "mean_speed"
op = "between"
min = 0.0
max = 10.0
"#;

#[test]
fn physics_determinism_round_trip_and_extends() {
    let sc = Scenario::from_toml_str(PHYS_MIX).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.gravity, [0.0, -8.0, 0.0]);
    assert_eq!(sc.damping, 0.05);
    assert_eq!(sc.restitution, 0.75);
    assert!(builtin_kinds_for_test().contains_key("ball"));

    // Same scenario => identical trajectory and hashes at every checkpoint.
    let mut a = sc.build().unwrap();
    let mut b = Scenario::from_toml_str(PHYS_MIX).unwrap().build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    for step in 1..=60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "diverged at step {step}");
        if step % 10 == 0 {
            assert_eq!(a.snapshot(), b.snapshot());
        }
        for p in a.view() {
            assert!(p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite()));
        }
    }
    let hash60 = a.state_hash();
    let report = sc.evaluate_asserts().unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.final_state_hash, hash60);
    // Reset restores the initial state; replay reproduces the same hash.
    a.reset();
    assert_ne!(a.state_hash(), hash60);
    a.step_n(60);
    assert_eq!(a.state_hash(), hash60);

    // TOML round-trip and disk save/load preserve physics config + state hash.
    let text = sc.to_toml_string().unwrap();
    for needle in ["gravity", "damping", "restitution"] {
        assert!(text.contains(needle), "missing {needle} in:\n{text}");
    }
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let path = tmp_path("physics-roundtrip");
    sc.save(&path).unwrap();
    let loaded = Scenario::load(&path).unwrap();
    assert_eq!(loaded, sc);
    let mut from_disk = loaded.build().unwrap();
    from_disk.step_n(60);
    assert_eq!(from_disk.state_hash(), hash60);
    let _ = std::fs::remove_file(&path);

    // Extends inherits physics scalars; child overrides one of them.
    let base = r#"
seed = 5
half_extent = 2.0
gravity = [0.0, -5.0, 0.0]
damping = 0.1
restitution = 0.6
[[entities]]
kind = "ball"
position = [0.0, 1.0, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let base_path = write_tmp("physbase", base);
    let child = r#"
extends = "engine-core-physbase-__PID__.toml"
restitution = 0.9
[[entities]]
kind = "ball"
position = [0.6, 1.2, 0.0]
velocity = [0.2, 0.0, 0.0]
params = { size = 0.08 }
"#
    .replace("__PID__", &std::process::id().to_string());
    let child_path = write_tmp("physchild", &child);
    let ext = Scenario::load(&child_path).unwrap();
    assert_eq!(ext.gravity, [0.0, -5.0, 0.0]);
    assert_eq!(ext.damping, 0.1);
    assert_eq!(ext.restitution, 0.9);
    assert_eq!(ext.entities.len(), 2);
    let ext_text = ext.to_toml_string().unwrap();
    assert!(ext_text.contains("extends ="), "{ext_text}");
    assert!(ext_text.contains("restitution = 0.9"), "{ext_text}");
    assert!(!ext_text.contains("gravity"), "inherited gravity must stay in base:\n{ext_text}");
    let ext_path = tmp_path("physchild");
    ext.save(&ext_path).unwrap();
    let mut ext_a = ext.build().unwrap();
    let mut ext_b = Scenario::load(&ext_path).unwrap().build().unwrap();
    ext_a.step_n(40);
    ext_b.step_n(40);
    assert_eq!(ext_a.state_hash(), ext_b.state_hash());
    let _ = std::fs::remove_file(&ext_path);
    let _ = std::fs::remove_file(&base_path);
}

fn builtin_kinds_for_test() -> std::collections::BTreeMap<String, engine_core::KindDef> {
    scenario::builtin_kinds()
}

#[test]
fn physics_validation_schema_and_custom_kind() {
    // Validation errors carry field paths.
    for (toml, path, needle) in [
        ("gravity = [0.0, -200.0, 0.0]\n", "gravity[1]", "out of range"),
        ("damping = -1.0\n", "damping", "out of range"),
        ("damping = 20.0\n", "damping", "out of range"),
        ("restitution = 1.5\n", "restitution", "out of range"),
        ("restitution = -0.1\n", "restitution", "out of range"),
    ] {
        let sc = Scenario::from_toml_str(toml).unwrap();
        let issues = sc.validate();
        assert!(
            issues
                .iter()
                .any(|e| e.path == path && e.message.contains(needle)),
            "missing {path} / {needle} for {toml:?}: {issues:?}"
        );
    }
    // Unknown behavior is rejected at parse time.
    let err = Scenario::from_toml_str(
        "[kinds.thing]\nbehavior = \"magic\"\nparams = {}\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("magic"), "{err}");

    // Schema documents physics fields, behavior and built-in ball kind.
    let s = scenario::schema();
    for needle in [
        "gravity",
        "damping",
        "restitution",
        "physics",
        "kind: ball",
        "sphere-sphere",
        "walls",
        "[-100, 100]",
        "0..=10",
        "0..=1",
        "9.81",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
    assert!(s.contains("behavior = \"physics\""), "{s}");

    // Custom kind with behavior = "physics" validates and simulates.
    let custom = r#"
seed = 1
gravity = [0.0, -9.81, 0.0]
restitution = 0.5
[kinds.rock]
behavior = "physics"
params = { size = { type = "f32", default = 0.08, min = 0.01, max = 0.2 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 5.0 } }
[[entities]]
kind = "rock"
position = [0.0, 0.8, 0.0]
velocity = [0.0, 0.0, 0.0]
"#;
    let sc = Scenario::from_toml_str(custom).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    sim.step_n(30);
    let p = sim.view()[0];
    assert!(p.position.iter().all(|c| c.is_finite()));
    assert!(p.position[1] < 0.8, "custom physics kind should fall: {p:?}");
}

// --- Static obstacles + friction --------------------------------------------

#[test]
fn static_obstacle_is_immovable_and_ball_bounces_off_it() {
    let src = r#"
seed = 4
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.3 }

[[entities]]
kind = "ball"
position = [-0.8, 0.0, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.friction, 0.0);
    let mut a = sc.build().unwrap();
    let mut b = Scenario::from_toml_str(src).unwrap().build().unwrap();
    assert_eq!(a.friction(), 0.0);
    let obs0 = a.view()[0];
    assert_eq!(obs0.position, [0.0, 0.0, 0.0]);
    assert_eq!(obs0.velocity, [0.0, 0.0, 0.0]);
    assert_eq!(obs0.speed, 0.0);
    let mut collided = false;
    for step in 1..=40 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "obstacle divergence at {step}");
        let view = a.view();
        let obs = view[0];
        assert_eq!(obs.position, [0.0, 0.0, 0.0], "obstacle moved: {obs:?}");
        assert_eq!(obs.velocity, [0.0, 0.0, 0.0], "obstacle gained velocity");
        assert_eq!(obs.size, 0.3);
        let ball = view[1];
        for c in ball.position.iter().chain(ball.velocity.iter()) {
            assert!(c.is_finite(), "non-finite state at step {step}: {ball:?}");
        }
        let dx = ball.position[0] - obs.position[0];
        let dy = ball.position[1] - obs.position[1];
        let dz = ball.position[2] - obs.position[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        assert!(dist >= 0.4 - 1.0e-3, "penetrated obstacle at step {step}: dist={dist}");
        if ball.velocity[0] < -0.5 {
            collided = true;
        }
    }
    assert!(collided, "ball never bounced off static obstacle");
    let end = a.view()[1];
    assert!((end.velocity[0] + 1.0).abs() < 0.05, "infinite-mass reflection: {end:?}");
    assert_eq!(a.snapshot(), b.snapshot());

    // Static entities reject non-zero velocity at validation time.
    let bad = src.replace(
        "params = { size = 0.3 }",
        "velocity = [0.5, 0.0, 0.0]\nparams = { size = 0.3 }",
    );
    let issues = Scenario::from_toml_str(&bad).unwrap().validate();
    assert!(
        issues
            .iter()
            .any(|e| e.path == "entities[0].velocity" && e.message.contains("immovable")),
        "{issues:?}"
    );
}

#[test]
fn wall_friction_reduces_tangential_velocity() {
    for (friction, expected_vy) in [(0.0_f32, 1.0_f32), (0.5, 0.5), (1.0, 0.0)] {
        let src = format!(
            r#"
seed = 5
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = {friction}

[[entities]]
kind = "ball"
position = [0.5, 0.2, 0.0]
velocity = [2.0, 1.0, 0.0]
params = {{ size = 0.1 }}
"#
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        let mut sim = sc.build().unwrap();
        // Wall at x = +0.9; hit after (0.4) / 2.0 s = 12 steps.
        for _ in 0..25 {
            sim.step();
        }
        let p = sim.view()[0];
        assert!(p.velocity[0] < 0.0, "should reflect off +x wall: {p:?}");
        assert!(
            (p.velocity[1] - expected_vy).abs() < 1.0e-4,
            "friction={friction}: expected vy {expected_vy}, got {p:?}"
        );
        assert!(p.position.iter().all(|c| c.is_finite()));
    }
}

#[test]
fn pair_friction_reduces_tangential_relative_velocity() {
    let make = |friction: f32| {
        format!(
            r#"
seed = 6
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 0.8
friction = {friction}

[[entities]]
kind = "ball"
position = [-0.25, -0.05, 0.0]
velocity = [1.0, 0.8, 0.0]
params = {{ size = 0.1 }}

[[entities]]
kind = "ball"
position = [0.25, 0.0, 0.0]
velocity = [-1.0, 0.0, 0.0]
params = {{ size = 0.1 }}
"#
        )
    };
    let run = |friction: f32| {
        let sc = Scenario::from_toml_str(&make(friction)).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        let mut sim = sc.build().unwrap();
        let mut again = Scenario::from_toml_str(&make(friction)).unwrap().build().unwrap();
        for _ in 0..25 {
            sim.step();
            again.step();
            assert_eq!(sim.state_hash(), again.state_hash());
        }
        let view = sim.view();
        for p in &view {
            assert!(p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite()));
        }
        let rel = [
            view[1].velocity[0] - view[0].velocity[0],
            view[1].velocity[1] - view[0].velocity[1],
            view[1].velocity[2] - view[0].velocity[2],
        ];
        let rel_speed = (rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2]).sqrt();
        (rel_speed, sim.state_hash())
    };
    let (rel_none, h_none) = run(0.0);
    let (rel_some, h_some) = run(0.8);
    assert!(
        rel_some + 0.05 < rel_none,
        "friction should reduce relative tangential speed: none={rel_none} some={rel_some}"
    );
    assert_ne!(h_none, h_some);
    // Repeat is deterministic.
    let (_, h_repeat) = run(0.8);
    assert_eq!(h_some, h_repeat);
}

#[test]
fn kind_and_entity_friction_override_scenario_default() {
    // Scenario friction 0.9; entity friction param 0.0 removes wall tangential drag.
    let src = r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.9

[kinds.ball]
behavior = "physics"
params = { friction = { type = "f32", default = 1.0, min = 0.0, max = 1.0 } }

[[entities]]
kind = "ball"
position = [0.5, 0.2, 0.0]
velocity = [2.0, 1.0, 0.0]
params = { size = 0.1, friction = 0.0 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    for _ in 0..25 {
        sim.step();
    }
    let p = sim.view()[0];
    assert!(p.velocity[0] < 0.0, "wall reflect: {p:?}");
    assert!((p.velocity[1] - 1.0).abs() < 1.0e-4, "entity friction 0 override: {p:?}");

    // Without the entity override, kind default friction 1.0 zeroes tangential vy.
    let default_src = src.replace("params = { size = 0.1, friction = 0.0 }", "params = { size = 0.1 }");
    let mut sim2 = Scenario::from_toml_str(&default_src).unwrap().build().unwrap();
    for _ in 0..25 {
        sim2.step();
    }
    let p2 = sim2.view()[0];
    assert!(p2.velocity[0] < 0.0, "{p2:?}");
    assert!(p2.velocity[1].abs() < 1.0e-4, "kind friction 1.0 should kill vy: {p2:?}");
}

#[test]
fn friction_obstacle_validation_schema_round_trip_and_extends() {
    for (toml, path, needle) in [
        ("friction = -0.1\n", "friction", "out of range"),
        ("friction = 1.5\n", "friction", "out of range"),
        (
            "[kinds.ball]\nbehavior = \"physics\"\nparams = { friction = { type = \"f32\", default = 0.5, min = -0.5, max = 2.0 } }\n",
            "kinds.ball.params.friction.min",
            "0..=1",
        ),
        (
            "[kinds.ball]\nbehavior = \"physics\"\nparams = { friction = { type = \"f32\", default = 0.5, min = -0.5, max = 2.0 } }\n",
            "kinds.ball.params.friction.max",
            "0..=1",
        ),
    ] {
        let sc = Scenario::from_toml_str(toml).unwrap();
        let issues = sc.validate();
        assert!(
            issues
                .iter()
                .any(|e| e.path == path && e.message.contains(needle)),
            "missing {path}/{needle} for {toml:?}: {issues:?}"
        );
    }
    // Unknown behavior still rejected; static kind built-in available.
    assert!(scenario::builtin_kinds()["obstacle"].behavior == engine_core::Behavior::Static);
    let s = scenario::schema();
    for needle in [
        "friction",
        "static",
        "kind: obstacle",
        "obstacle",
        "tangential",
        "sqrt(friction_a * friction_b)",
        "1 - friction",
        "0..=1",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }

    // Round-trip + extends with friction and a static obstacle.
    let base = r#"
seed = 8
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.1
restitution = 0.7
friction = 0.3

[[entities]]
kind = "obstacle"
position = [0.0, 0.5, 0.0]
params = { size = 0.3 }

[[entities]]
kind = "ball"
position = [-0.7, 1.0, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let base_path = write_tmp("fricbase", base);
    let child = format!(
        "extends = \"{}\"\nfriction = 0.6\n\n[[entities]]\nkind = \"obstacle\"\nposition = [0.9, 0.5, 0.0]\nparams = {{ size = 0.2 }}\n",
        tmp_name("fricbase")
    );
    let child_path = write_tmp("fricchild", &child);
    let sc = Scenario::load(&child_path).expect("child loads");
    assert_eq!(sc.friction, 0.6);
    assert_eq!(sc.gravity, [0.0, -9.81, 0.0]);
    assert_eq!(sc.entities.len(), 3);
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("extends ="), "{text}");
    assert!(text.contains("friction = 0.6"), "{text}");
    assert!(!text.contains("gravity"), "inherited gravity must stay in base:\n{text}");
    let back = Scenario::from_toml_str_with_base(&text, "/tmp/opencode").unwrap();
    assert_eq!(back, sc);
    let mut a = sc.build().unwrap();
    let mut b = Scenario::load(&child_path).unwrap().build().unwrap();
    assert_eq!(a.friction(), 0.6);
    let obs0 = a.view()[0].position;
    for _ in 0..30 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash());
        let view = a.view();
        for p in &view {
            assert!(p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite()));
        }
        assert_eq!(view[0].position, obs0, "static obstacle moved");
        assert_eq!(view[2].position, [0.9, 0.5, 0.0], "second obstacle moved");
    }
    // Save/reload the variant keeps extends + friction delta and same state hash.
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded.extends, sc.extends);
    assert_eq!(reloaded.friction, 0.6);
    let mut c = reloaded.build().unwrap();
    c.step_n(30);
    assert_eq!(c.state_hash(), a.state_hash());
    // Round-trip base alone via to_toml_string preserves friction + obstacle kind.
    let base_sc = Scenario::load(&base_path).unwrap();
    let base_text = base_sc.to_toml_string().unwrap();
    assert!(base_text.contains("friction = 0.3"), "{base_text}");
    assert!(base_text.contains("kind = \"obstacle\""), "{base_text}");
    assert_eq!(Scenario::from_toml_str(&base_text).unwrap(), base_sc);
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);
}

// --- Physics iteration 3: substeps/anti-tunneling + per-kind overrides -------

#[test]
fn fast_ball_does_not_tunnel_through_static_obstacle() {
    for substeps in [1_u32, 4] {
        let src = format!(
            r#"
seed = 9
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0
substeps = {substeps}

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = {{ size = 0.2 }}

[[entities]]
kind = "ball"
position = [-0.9, 0.0, 0.0]
velocity = [180.0, 0.0, 0.0]
params = {{ size = 0.05 }}
"#
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        assert_eq!(sc.substeps, substeps);
        let mut a = sc.build().unwrap();
        let mut b = Scenario::from_toml_str(&src).unwrap().build().unwrap();
        assert_eq!(a.substeps(), substeps);
        for step in 1..=40 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "substeps={substeps} diverged at {step}");
            let view = a.view();
            assert_eq!(view[0].position, [0.0, 0.0, 0.0], "obstacle moved");
            let ball = view[1];
            for c in ball.position.iter().chain(ball.velocity.iter()) {
                assert!(c.is_finite(), "non-finite at step {step}: {ball:?}");
            }
            assert!(
                ball.position[0] <= -0.25 + 1.0e-3,
                "ball tunneled past obstacle surface at step {step}: {ball:?}"
            );
        }
    }
}

#[test]
fn substeps_validation_schema_extends_and_round_trip() {
    for bad in [0_u32, 17] {
        let sc = Scenario::from_toml_str(&format!("substeps = {bad}\n")).unwrap();
        let issues = sc.validate();
        assert!(
            issues
                .iter()
                .any(|e| e.path == "substeps" && e.message.contains("1..=16")),
            "substeps={bad}: {issues:?}"
        );
    }
    let s = scenario::schema();
    for needle in ["substeps", "1..=16", "swept", "never tunnel", "restitution", "damping", "friction"] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
    let base = r#"
seed = 21
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
substeps = 4
[[entities]]
kind = "ball"
position = [0.0, 1.0, 0.0]
velocity = [0.3, 0.0, 0.0]
params = { size = 0.08 }
"#;
    let base_path = write_tmp("subbase", base);
    let child = format!(
        "extends = \"{}\"\nsubsteps = 8\n[[entities]]\nkind = \"ball\"\nposition = [0.3, 1.2, 0.0]\nvelocity = [-0.2, 0.0, 0.0]\nparams = {{ size = 0.06 }}\n",
        tmp_name("subbase")
    );
    let child_path = write_tmp("subchild", &child);
    let sc = Scenario::load(&child_path).unwrap();
    assert_eq!(sc.substeps, 8);
    assert_eq!(sc.gravity, [0.0, -9.81, 0.0]);
    assert_eq!(sc.entities.len(), 2);
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("substeps = 8"), "{text}");
    assert!(!text.contains("gravity"), "inherited gravity stays in base:\n{text}");
    let back = Scenario::from_toml_str_with_base(&text, "/tmp/opencode").unwrap();
    assert_eq!(back, sc);
    let mut a = sc.build().unwrap();
    let mut b = Scenario::load(&child_path).unwrap().build().unwrap();
    assert_eq!(a.substeps(), 8);
    for step in 1..=40 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "substep determinism step {step}");
        for p in a.view() {
            assert!(p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite()));
        }
    }
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded.substeps, 8);
    let mut c = reloaded.build().unwrap();
    c.step_n(40);
    assert_eq!(c.state_hash(), a.state_hash());
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn per_kind_and_entity_restitution_damping_overrides() {
    let src = r#"
seed = 13
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -10.0, 0.0]
damping = 0.0
restitution = 0.5
friction = 0.0

[kinds.bouncy]
behavior = "physics"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.95, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }

[kinds.dead]
behavior = "physics"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.12, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }

[[entities]]
kind = "bouncy"
position = [-0.6, 1.0, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "dead"
position = [0.6, 1.0, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.08 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    // Round-trip preserves the per-kind override definitions.
    let text = sc.to_toml_string().unwrap();
    assert_eq!(Scenario::from_toml_str(&text).unwrap(), sc);
    assert!(text.contains("[kinds.bouncy]"), "{text}");
    assert!(text.contains("[kinds.dead]"), "{text}");
    let mut sim = sc.build().unwrap();
    let mut max_vy = [f32::NEG_INFINITY, f32::NEG_INFINITY];
    let mut seen_fall = [false, false];
    let mut repeat = Scenario::from_toml_str(src).unwrap().build().unwrap();
    for step in 1..=140 {
        sim.step();
        repeat.step();
        assert_eq!(sim.state_hash(), repeat.state_hash(), "step {step}");
        let view = sim.view();
        for i in 0..2 {
            let p = &view[i];
            for c in p.position.iter().chain(p.velocity.iter()) {
                assert!(c.is_finite(), "non-finite at {step}: {p:?}");
            }
            if p.velocity[1] < -0.1 {
                seen_fall[i] = true;
            }
            if seen_fall[i] && p.velocity[1] > 0.0 {
                max_vy[i] = max_vy[i].max(p.velocity[1]);
            }
        }
    }
    let bouncy_rebound = max_vy[0];
    let dead_rebound = max_vy[1];
    assert!(bouncy_rebound > 4.0, "bouncy kind should rebound high: {bouncy_rebound}");
    assert!(dead_rebound < 2.5, "dead kind should barely rebound: {dead_rebound}");
    assert!(
        bouncy_rebound > dead_rebound * 3.0,
        "restitution override should differentiate: bouncy={bouncy_rebound} dead={dead_rebound}"
    );

    // Kind damping default + entity-level damping override in a frictionless case.
    let damp_src = r#"
seed = 14
fixed_dt = 0.016666667
half_extent = 4.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0
damping = 0.0

[kinds.slippery]
behavior = "physics"
params = { size = { type = "f32", default = 0.05, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, damping = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }

[[entities]]
kind = "slippery"
position = [-1.0, 0.0, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.05 }

[[entities]]
kind = "slippery"
position = [-1.0, 0.5, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.05, damping = 5.0 }
"#;
    let sc = Scenario::from_toml_str(damp_src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    sim.step_n(60);
    let view = sim.view();
    assert!(view[0].speed > 0.9, "kind damping 0 should keep speed: {:?}", view[0]);
    assert!(view[1].speed < 0.05, "entity damping 5 should slow strongly: {:?}", view[1]);

    // Kind override parameter definitions must stay inside their ranges.
    let bad = r#"
[kinds.bouncy]
behavior = "physics"
params = { restitution = { type = "f32", default = 0.5, min = -0.1, max = 2.0 }, damping = { type = "f32", default = 1.0, min = -1.0, max = 20.0 } }
"#;
    let issues = Scenario::from_toml_str(bad).unwrap().validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    for p in [
        "kinds.bouncy.params.restitution.min",
        "kinds.bouncy.params.restitution.max",
        "kinds.bouncy.params.damping.min",
        "kinds.bouncy.params.damping.max",
    ] {
        assert!(paths.contains(&p), "missing {p} in {issues:?}");
    }
}

// --- Deterministic contact events -------------------------------------------

#[test]
fn falling_ball_records_wall_bounce_event_with_expected_speed() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -10.0, 0.0]
restitution = 0.5
[[entities]]
kind = "ball"
position = [0.0, -0.8, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    let mut sim = sc.build().unwrap();
    let mut prev_vy = 0.0_f32;
    let mut found = None;
    for _ in 0..100 {
        sim.step();
        for ev in sim.events() {
            if let engine_core::ContactEvent::Wall { entity, axis, side, speed } = *ev {
                found = Some((entity, axis, side, speed, prev_vy));
            }
        }
        if found.is_some() {
            break;
        }
        prev_vy = sim.view()[0].velocity[1];
    }
    let (entity, axis, side, speed, vy_before) =
        found.expect("floor bounce event missing");
    assert_eq!(entity, 0);
    assert_eq!(axis, engine_core::Axis::Y);
    assert_eq!(side, -1);
    assert!(speed > 1.0, "impact speed should be positive: {speed}");
    // Speed is the outward normal speed just before the bounce (gravity applied
    // in this step: vy_before - 10*dt).
    let expected = -(vy_before - 10.0 * sc.fixed_dt);
    assert!((speed - expected).abs() < 1.0e-4, "expected {expected}, got {speed}");
}

#[test]
fn ball_hits_static_obstacle_records_contact_event_with_ids() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 2
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0

[kinds.obstacle]
behavior = "static"
shape = "sphere"

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }

[[entities]]
kind = "ball"
position = [-0.6, 0.0, 0.0]
velocity = [3.0, 0.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    let mut sim = sc.build().unwrap();
    let mut hits = Vec::new();
    for _ in 0..30 {
        sim.step();
        hits.extend(sim.events().iter().copied());
    }
    assert_eq!(hits.len(), 1, "expected one obstacle contact: {hits:?}");
    match hits[0] {
        engine_core::ContactEvent::StaticObstacle {
            entity,
            obstacle,
            speed,
            point,
            normal,
        } => {
            assert_eq!(entity, 1);
            assert_eq!(obstacle, 0);
            assert!((speed - 3.0).abs() < 0.2, "impact speed ~3: {speed}");
            assert!((point[0] + 0.3).abs() < 0.05, "contact point x ~ -0.3: {point:?}");
            assert!((normal[0] + 1.0).abs() < 0.05, "normal points -x: {normal:?}");
        }
        other => panic!("wrong event kind: {other:?}"),
    }
}

#[test]
fn two_balls_colliding_record_dynamic_pair_event() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 3
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0

[[entities]]
kind = "ball"
position = [-0.15, 0.0, 0.0]
velocity = [1.0, 0.0, 0.0]
params = { size = 0.1 }

[[entities]]
kind = "ball"
position = [0.15, 0.0, 0.0]
velocity = [-1.0, 0.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    let mut sim = sc.build().unwrap();
    let mut pairs = Vec::new();
    for _ in 0..8 {
        sim.step();
        for ev in sim.events() {
            if let engine_core::ContactEvent::DynamicPair { a, b, speed } = *ev {
                pairs.push((a, b, speed));
            }
        }
    }
    assert_eq!(pairs.len(), 1, "expected one pair event: {pairs:?}");
    let (a, b, speed) = pairs[0];
    assert_eq!((a, b), (0, 1));
    assert!((speed - 2.0).abs() < 0.1, "closing speed ~2: {speed}");
}

#[test]
fn substep_events_are_deterministic_and_take_events_clears() {
    let src = r#"
seed = 4
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
restitution = 0.8
friction = 0.2
substeps = 4

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.25 }

[[entities]]
kind = "ball"
position = [-0.8, 0.6, 0.0]
velocity = [1.2, 0.0, 0.0]
params = { size = 0.09 }

[[entities]]
kind = "ball"
position = [0.8, 0.6, 0.0]
velocity = [-1.2, 0.0, 0.0]
params = { size = 0.09 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    let mut a = sc.build().unwrap();
    let mut b = Scenario::from_toml_str(src).unwrap().build().unwrap();
    let mut all_a = Vec::new();
    let mut saw_event = false;
    for step in 1..=60 {
        a.step();
        b.step();
        assert_eq!(a.events(), b.events(), "event lists diverged at step {step}");
        assert_eq!(a.events_dropped(), b.events_dropped());
        assert_eq!(a.event_count(), a.events().len());
        assert_eq!(a.state_hash(), b.state_hash());
        if !a.events().is_empty() {
            saw_event = true;
        }
        all_a.extend(a.events().iter().copied());
    }
    assert!(saw_event, "expected some contact events");
    assert!(!all_a.is_empty());
    // Both kinds of contacts appear: static obstacle and/or walls and pairs.
    let taken = a.take_events();
    assert!(taken.len() == a.events().len() || a.events().is_empty());
    assert!(a.events().is_empty(), "take_events should clear the buffer");
    assert_eq!(a.event_count(), 0);
    // Replay from reset gives the identical event sequence.
    a.reset();
    let mut all_replay = Vec::new();
    for _ in 0..60 {
        a.step();
        all_replay.extend(a.events().iter().copied());
    }
    assert_eq!(all_replay, all_a);
}

#[test]
fn contact_event_cap_bounds_memory_and_is_deterministic() {
    let mut sc = Scenario::default();
    sc.seed = 5;
    sc.fixed_dt = 1.0 / 60.0;
    sc.half_extent = 1.0;
    sc.gravity = [0.0, 0.0, 0.0];
    // 5000 legacy bounce particles all crossing the +x wall in one step.
    for _ in 0..5000 {
        sc.entities.push(EntityDef {
            kind: "particle".to_string(),
            position: [0.95, 0.0, 0.0],
            velocity: Some([5.0, 0.0, 0.0]),
            rotation: [0.0, 0.0, 0.0],
            params: [("size".to_string(), 0.01)].into_iter().collect(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
            name: None,
            tags: Vec::new(),
        });
    }
    assert!(sc.validate().is_empty());
    let mut a = sc.build().unwrap();
    let mut b = sc.build().unwrap();
    a.step();
    b.step();
    let cap = engine_core::MAX_CONTACT_EVENTS_PER_STEP;
    assert_eq!(a.events().len(), cap, "events must be capped at {cap}");
    assert_eq!(a.events_dropped(), 5000 - cap);
    assert_eq!(a.events(), b.events());
    assert_eq!(a.events_dropped(), b.events_dropped());
    assert_eq!(a.state_hash(), b.state_hash());
    for ev in a.events() {
        match *ev {
            engine_core::ContactEvent::Wall { axis, side, speed, .. } => {
                assert_eq!(axis, engine_core::Axis::X);
                assert_eq!(side, 1);
                assert!((speed - 5.0).abs() < 1.0e-5);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    let taken = a.take_events();
    assert_eq!(taken.len(), cap);
    assert!(a.events().is_empty());
    // Next step repopulates (particles bounced back to x<bound, so no wall hit
    // this step -> events stay empty); stepping a fresh copy confirms reset state.
    a.step();
    assert_eq!(a.events().len(), 0);
    assert_eq!(a.events_dropped(), 0);
    b.step();
    assert_eq!(a.state_hash(), b.state_hash(), "events must not change state");
}

#[test]
fn contact_events_do_not_change_state_hash() {
    // Hash of scenarios/physics_demo.toml at 120 steps recorded before contact
    // events were added: recording must not alter the simulation state.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenarios/physics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    let mut sim = sc.build().unwrap();
    let initial = sim.state_hash();
    sim.step_n(120);
    assert_eq!(initial, 0xd6f0a92d0850dce4);
    assert_eq!(sim.state_hash(), 0x83bbc8ee9a059cc5);
    assert!(sim.event_count() > 0, "demo should emit contact events");
    assert_eq!(sim.events_dropped(), 0);
    // Same hash on a second identical run with events consumed every step.
    let mut sim2 = Scenario::load(&path).unwrap().build().unwrap();
    for _ in 0..120 {
        sim2.step();
        let _ = sim2.take_events();
    }
    assert_eq!(sim2.state_hash(), sim.state_hash());
}

#[test]
fn physics_scenario_hash_is_unchanged_by_optimizations() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/physics.toml");
    let sc = Scenario::load(&path).unwrap();
    let mut sim = sc.build().unwrap();
    assert_eq!(sim.state_hash(), 0x2e20086e99a4a8d7);
    sim.step_n(120);
    assert_eq!(sim.state_hash(), 0xe432385d1477aad4);
}

// --- Visual shape hints on kinds --------------------------------------------

#[test]
fn kind_shape_defaults_parse_validate_schema_and_round_trip() {
    use engine_core::Shape;
    // Built-in kinds derive effective shapes from behavior.
    let builtin = scenario::builtin_kinds();
    assert_eq!(builtin["particle"].shape, None);
    assert_eq!(builtin["particle"].effective_shape(), Shape::Cube);
    assert_eq!(builtin["ball"].effective_shape(), Shape::Icosahedron);
    assert_eq!(builtin["obstacle"].effective_shape(), Shape::Box);
    assert_eq!(Scenario::default().effective_kinds()["ball"].effective_shape(), Shape::Icosahedron);

    let src = r#"
seed = 1
[kinds.rock]
behavior = "physics"
shape = "octahedron"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }

[kinds.blob]
behavior = "static"
params = { size = { type = "f32", default = 0.1, min = 0.005, max = 1.0 } }

[[entities]]
kind = "rock"
position = [0.0, 0.5, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "blob"
position = [0.5, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.kinds["rock"].shape, Some(Shape::Octahedron));
    assert_eq!(sc.kinds["blob"].shape, None);
    let eff = sc.effective_kinds();
    assert_eq!(eff["rock"].shape, Some(Shape::Octahedron));
    assert_eq!(eff["rock"].effective_shape(), Shape::Octahedron);
    assert_eq!(eff["blob"].effective_shape(), Shape::Box);

    // Save round-trip preserves explicit shape and omits unset shape.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("shape = \"octahedron\""), "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    assert_eq!(back.kinds["blob"].shape, None);
    let path = tmp_path("shape-roundtrip");
    sc.save(&path).unwrap();
    let loaded = Scenario::load(&path).unwrap();
    assert_eq!(loaded, sc);
    let _ = std::fs::remove_file(&path);

    // Invalid shape reports the kind field path (parse accepts raw, validate rejects).
    let bad = Scenario::from_toml_str(
        "[kinds.bad]\nbehavior = \"physics\"\nshape = \"teapot\"\nparams = {}\n",
    )
    .unwrap();
    let issues = bad.validate();
    assert!(
        issues
            .iter()
            .any(|e| e.path == "kinds.bad.shape"
                && e.message.contains("teapot")
                && e.message.contains("sphere, box, cube, octahedron")
                && e.message.contains("cylinder")
                && e.message.contains("cone")
                && e.message.contains("capsule")
                && e.message.contains("torus")
                && e.message.contains("icosahedron")
                && e.message.contains("dodecahedron")
                && e.message.contains("pyramid")),
        "{issues:?}"
    );
    assert!(bad.build().is_err());

    // Schema documents the shape field, enum values and behavior defaults.
    let s = scenario::schema();
    for needle in [
        "shape",
        "\"sphere\" | \"box\" | \"cube\" | \"octahedron\"",
        "bounce -> cube",
        "physics -> icosahedron",
        "static -> box",
        "default shape = \"cube\"",
        "default shape = \"icosahedron\"",
        "default shape = \"box\"",
        "\"cylinder\"",
        "\"cone\"",
        "\"capsule\"",
        "\"torus\"",
        "\"dodecahedron\"",
        "\"pyramid\"",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
}

#[test]
fn kind_shape_extends_merge_and_hash_independence() {
    use engine_core::Shape;
    let base = r#"
seed = 22
half_extent = 2.0
[kinds.foo]
behavior = "physics"
shape = "box"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }
[[entities]]
kind = "foo"
position = [0.0, 0.8, 0.0]
velocity = [0.2, 0.0, 0.0]
"#;
    let base_path = write_tmp("shapebase", base);
    let inherited = format!(
        "extends = \"{}\"\n[kinds.foo]\nbehavior = \"physics\"\nparams = {{ size = {{ type = \"f32\", default = 0.09, min = 0.005, max = 0.25 }} }}\n",
        tmp_name("shapebase")
    );
    let inh_path = write_tmp("shapeinh", &inherited);
    let sc = Scenario::load(&inh_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.effective_kinds()["foo"].effective_shape(), Shape::Box);
    assert_eq!(sc.effective_kinds()["foo"].params["size"].default, 0.09);

    let overridden = format!(
        "extends = \"{}\"\n[kinds.foo]\nbehavior = \"physics\"\nshape = \"sphere\"\nparams = {{ size = {{ type = \"f32\", default = 0.09, min = 0.005, max = 0.25 }} }}\n",
        tmp_name("shapebase")
    );
    let ovr_path = write_tmp("shapeovr", &overridden);
    let sc2 = Scenario::load(&ovr_path).unwrap();
    assert_eq!(sc2.effective_kinds()["foo"].effective_shape(), Shape::Sphere);
    let text2 = sc2.to_toml_string().unwrap();
    assert!(text2.contains("extends ="), "{text2}");
    assert!(text2.contains("shape = \"sphere\""), "{text2}");
    assert!(!text2.contains("\"box\""), "base shape must stay in base:\n{text2}");
    sc2.save(&ovr_path).unwrap();
    let reloaded = Scenario::load(&ovr_path).unwrap();
    assert_eq!(reloaded.kinds["foo"].shape, Some(Shape::Sphere));

    // Shape is visual-only metadata: changing shape must not change state hash.
    let plain = r#"
seed = 33
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
restitution = 0.7
friction = 0.2
substeps = 4
[[entities]]
kind = "ball"
position = [-0.4, 1.0, 0.0]
velocity = [0.5, 0.0, 0.1]
params = { size = 0.08 }
[[entities]]
kind = "obstacle"
position = [0.2, 0.4, 0.0]
params = { size = 0.2 }
"#;
    let shaped = format!(
        "{plain}\n[kinds.ball]\nbehavior = \"physics\"\nshape = \"octahedron\"\n[kinds.obstacle]\nbehavior = \"static\"\nshape = \"cube\"\n"
    );
    let mut a = Scenario::from_toml_str(plain).unwrap().build().unwrap();
    let sc_shaped = Scenario::from_toml_str(&shaped).unwrap();
    assert!(sc_shaped.validate().is_empty(), "{:?}", sc_shaped.validate());
    assert_eq!(
        sc_shaped.effective_kinds()["ball"].effective_shape(),
        Shape::Octahedron
    );
    assert_eq!(
        sc_shaped.effective_kinds()["obstacle"].effective_shape(),
        Shape::Cube
    );
    let mut b = sc_shaped.build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash(), "shape must not affect initial hash");
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "shape must not affect simulation");
    }
    let _ = std::fs::remove_file(&inh_path);
    let _ = std::fs::remove_file(&ovr_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn all_shapes_parse_validate_defaults_and_round_trip() {
    use engine_core::Shape;
    assert_eq!(Shape::ALL.len(), 11);
    // Every canonical shape parses as an explicit kind override and round-trips.
    for name in Shape::ALL {
        let parsed = Shape::parse(name).expect(name);
        assert_eq!(parsed.as_str(), name);
        let src = format!(
            "seed = 1\n[kinds.k]\nbehavior = \"physics\"\nshape = \"{name}\"\nparams = {{ size = {{ type = \"f32\", default = 0.05, min = 0.005, max = 0.25 }} }}\n[[entities]]\nkind = \"k\"\nposition = [0.0, 0.5, 0.0]\n"
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{name}: {:?}", sc.validate());
        assert_eq!(sc.kinds["k"].shape, Some(parsed.clone()));
        assert_eq!(sc.effective_kinds()["k"].effective_shape(), parsed);
        let text = sc.to_toml_string().unwrap();
        assert!(text.contains(&format!("shape = \"{name}\"")), "{name}: {text}");
        let back = Scenario::from_toml_str(&text).unwrap();
        assert_eq!(back, sc);
    }
    // Behavior defaults for scenario-defined kinds without an explicit shape.
    let defaults = Scenario::from_toml_str(
        r#"
seed = 1
[kinds.p]
behavior = "physics"
params = { size = { type = "f32", default = 0.05, min = 0.005, max = 0.25 } }
[kinds.s]
behavior = "static"
params = { size = { type = "f32", default = 0.05, min = 0.005, max = 0.25 } }
[kinds.b]
behavior = "bounce"
params = { size = { type = "f32", default = 0.05, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 1.0, min = 0.0, max = 10.0 } }
"#,
    )
    .unwrap();
    assert!(defaults.validate().is_empty(), "{:?}", defaults.validate());
    let eff = defaults.effective_kinds();
    assert_eq!(eff["p"].effective_shape(), Shape::Icosahedron);
    assert_eq!(eff["s"].effective_shape(), Shape::Box);
    assert_eq!(eff["b"].effective_shape(), Shape::Cube);
    // Extends can override with a new shape; hashes stay shape-independent.
    let base = r#"
seed = 9
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
[kinds.p]
behavior = "physics"
shape = "cylinder"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }
[[entities]]
kind = "p"
position = [0.0, 1.0, 0.0]
velocity = [0.2, 0.0, 0.1]
"#;
    let base_path = write_tmp("newshapebase", base);
    let child = format!(
        "extends = \"{}\"\n[kinds.p]\nbehavior = \"physics\"\nshape = \"torus\"\nparams = {{ size = {{ type = \"f32\", default = 0.08, min = 0.005, max = 0.25 }} }}\n",
        tmp_name("newshapebase")
    );
    let child_path = write_tmp("newshapechild", &child);
    let sc = Scenario::load(&child_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.effective_kinds()["p"].effective_shape(), Shape::Torus);
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("shape = \"torus\""), "{text}");
    assert!(!text.contains("\"cylinder\""), "base shape stays in base:\n{text}");
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded.kinds["p"].shape, Some(Shape::Torus));
    let plain_base = Scenario::from_toml_str(&base.replace("shape = \"cylinder\"\n", "")).unwrap();
    let mut a = plain_base.build().unwrap();
    let mut b = Scenario::load(&child_path).unwrap().build().unwrap();
    for _ in 0..30 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "shape must not change physics");
    }
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);
}

// --- Simulation state snapshot / restore ------------------------------------

#[test]
fn snapshot_restore_reproduces_future_hash_and_events() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/physics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    let mut sim = sc.build().unwrap();
    assert_eq!(sim.state_hash(), 0xd6f0a92d0850dce4);

    // Run to tick 30, where contacts/events start occurring, then capture.
    sim.step_n(30);
    let snap = sim.capture_state();
    assert_eq!(snap.tick(), 30);
    assert_eq!(snap.time(), sim.time());
    assert_eq!(snap.state_hash(), sim.state_hash());
    assert_eq!(snap.snapshot(), sim.snapshot());
    let snap_hash = snap.state_hash();
    let snap_obs = snap.snapshot();
    // Captured shape/scenario metadata survives in the simulation state.
    assert_eq!(
        sim.scenario().unwrap().effective_kinds()["ball"].effective_shape(),
        engine_core::Shape::Icosahedron
    );

    // Continue the uninterrupted run from tick 30 to 90; record hashes + events.
    let mut expected_hashes = Vec::new();
    let mut expected_events = Vec::new();
    let mut saw_event = false;
    for _ in 0..60 {
        sim.step();
        expected_hashes.push(sim.state_hash());
        if !sim.events().is_empty() {
            saw_event = true;
        }
        expected_events.push(sim.events().to_vec());
    }
    assert!(saw_event, "physics_demo should emit contact events");
    let final_hash = *expected_hashes.last().unwrap();

    // Restore into the same simulation: events cleared, future identical.
    sim.restore_state(&snap);
    assert_eq!(sim.tick(), 30);
    assert_eq!(sim.state_hash(), snap.state_hash());
    assert_eq!(sim.events().len(), 0);
    assert_eq!(sim.events_dropped(), 0);
    for i in 0..60 {
        sim.step();
        assert_eq!(sim.state_hash(), expected_hashes[i], "hash diverged at future step {i}");
        assert_eq!(sim.events(), expected_events[i].as_slice(), "events diverged at future step {i}");
    }
    assert_eq!(sim.state_hash(), final_hash);

    // Restore the same snapshot into a completely different simulation: full
    // replacement including scenario/kinds/shapes/params and physics config.
    let mut other = Simulation::new(engine_core::SimConfig {
        seed: 999,
        particle_count: 3,
        fixed_dt: 0.5,
    });
    other.restore_state(&snap);
    assert_eq!(other.tick(), 30);
    assert_eq!(other.state_hash(), snap.state_hash());
    assert_eq!(other.config(), sim.config());
    assert_eq!(other.scenario().unwrap(), &sc);
    assert_eq!(
        other.scenario().unwrap().effective_kinds()["ball"].effective_shape(),
        engine_core::Shape::Icosahedron
    );
    for i in 0..60 {
        other.step();
        assert_eq!(other.state_hash(), expected_hashes[i], "fresh-restored hash diverged at {i}");
        assert_eq!(other.events(), expected_events[i].as_slice());
    }
    // Snapshot itself is unchanged after use.
    assert_eq!(snap.tick(), 30);
    assert_eq!(snap.state_hash(), snap_hash);
    assert_eq!(snap.snapshot(), snap_obs);
}

#[test]
fn snapshots_are_independent_and_reset_restores_scenario_metadata() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/physics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    let initial_hash = sc.build().unwrap().state_hash();
    let mut sim = sc.build().unwrap();
    sim.step_n(20);
    let snap_a = sim.capture_state();
    let hash_a = snap_a.state_hash();

    sim.step_n(20);
    let snap_b = sim.capture_state();
    let hash_b = snap_b.state_hash();
    assert_ne!(hash_a, hash_b);
    assert_eq!(snap_a.tick(), 20);
    assert_eq!(snap_b.tick(), 40);

    // Stepping/mutating the live sim does not alter earlier snapshots.
    sim.step_n(30);
    assert_eq!(snap_a.state_hash(), hash_a);
    assert_eq!(snap_b.state_hash(), hash_b);

    // Restoring A and replaying 20 steps reproduces B's state hash.
    sim.restore_state(&snap_a);
    assert_eq!(sim.state_hash(), hash_a);
    sim.step_n(20);
    assert_eq!(sim.state_hash(), hash_b);
    assert_eq!(sim.tick(), 40);

    // Snapshot clone is itself independent; restoring same snapshot twice works.
    let snap_c = snap_a.clone();
    for _ in 0..2 {
        sim.restore_state(&snap_a);
        sim.step_n(20);
        assert_eq!(sim.state_hash(), hash_b);
    }
    sim.restore_state(&snap_c);
    sim.step_n(20);
    assert_eq!(sim.state_hash(), hash_b);
    assert_eq!(snap_b.tick(), 40);

    // Direct Simulation::clone is an independent full copy as well.
    let mut cloned = sim.clone();
    let h_clone = cloned.state_hash();
    cloned.step_n(5);
    assert_ne!(cloned.state_hash(), h_clone);
    assert_eq!(sim.state_hash(), hash_b, "clone must not alias original");

    // Scenario metadata (kind shapes/params) is retained: reset() rebuilds the
    // original scenario world and replays to the known demo hash.
    sim.restore_state(&snap_b);
    assert_eq!(
        sim.scenario().unwrap().effective_kinds()["bouncy"].effective_shape(),
        engine_core::Shape::Dodecahedron
    );
    assert_eq!(
        sim.scenario().unwrap().effective_kinds()["dead"].effective_shape(),
        engine_core::Shape::Capsule
    );
    sim.reset();
    assert_eq!(sim.state_hash(), initial_hash);
    sim.step_n(120);
    assert_eq!(sim.state_hash(), 0x83bbc8ee9a059cc5);
}

// --- Static box (AABB) colliders --------------------------------------------

#[test]
fn ball_bounces_off_box_face_at_expected_offset_and_event() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 10
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.3 }

[[entities]]
kind = "ball"
position = [-0.6, 0.25, 0.0]
velocity = [2.0, 0.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    assert_eq!(
        sc.effective_kinds()["obstacle"].effective_shape(),
        engine_core::Shape::Box
    );
    let mut sim = sc.build().unwrap();
    let mut hit = None;
    for _ in 0..30 {
        sim.step();
        if let Some(ev) = sim.events().iter().find_map(|e| match *e {
            engine_core::ContactEvent::StaticObstacle { .. } => Some(*e),
            _ => None,
        }) {
            hit = Some((ev, sim.view()[1]));
            break;
        }
    }
    let (event, ball) = hit.expect("box face contact event");
    match event {
        engine_core::ContactEvent::StaticObstacle {
            entity,
            obstacle,
            speed,
            point,
            normal,
        } => {
            assert_eq!((entity, obstacle), (1, 0));
            assert!((speed - 2.0).abs() < 0.05, "impact normal speed: {speed}");
            // Box half-extent 0.3: contact point is the face at x=-0.3, y kept 0.25.
            assert!((point[0] + 0.3).abs() < 1.0e-3, "box face point: {point:?}");
            assert!((point[1] - 0.25).abs() < 1.0e-3, "{point:?}");
            assert!((normal[0] + 1.0).abs() < 1.0e-4, "outward -X normal: {normal:?}");
            assert!(normal[1].abs() < 1.0e-4);
        }
        _ => unreachable!(),
    }
    // Ball center stopped at the box face minus its radius (x = -0.4), not at
    // the sphere-arc position (-0.266 for a sphere radius 0.3 at y=0.25).
    assert!((ball.position[0] + 0.4).abs() < 1.0e-3, "box face offset: {ball:?}");
    assert!(ball.velocity[0] < 0.0, "bounced back: {ball:?}");
    assert!(ball.velocity[1].abs() < 1.0e-5);
}

#[test]
fn high_speed_ball_does_not_tunnel_through_box() {
    for (shape, expected_surface) in [("box", -0.25_f32), ("cube", -0.25_f32)] {
        let src = format!(
            r#"
seed = 11
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0
[kinds.obstacle]
behavior = "static"
shape = "{shape}"
[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = {{ size = 0.2 }}
[[entities]]
kind = "ball"
position = [-0.9, 0.0, 0.0]
velocity = [180.0, 0.0, 0.0]
params = {{ size = 0.05 }}
"#
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        let obs = &sc.effective_kinds()["obstacle"];
        assert_eq!(obs.effective_shape(), engine_core::Shape::parse(shape).unwrap());
        let mut a = sc.build().unwrap();
        let mut b = Scenario::from_toml_str(&src).unwrap().build().unwrap();
        for step in 1..=40 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "{shape} diverged step {step}");
            assert_eq!(a.events(), b.events());
            let view = a.view();
            assert_eq!(view[0].position, [0.0, 0.0, 0.0], "obstacle moved");
            let ball = view[1];
            for c in ball.position.iter().chain(ball.velocity.iter()) {
                assert!(c.is_finite());
            }
            assert!(
                ball.position[0] <= expected_surface + 1.0e-3,
                "tunneled through {shape} at step {step}: {ball:?}"
            );
        }
    }
}

#[test]
fn box_corner_contact_normal_and_point_are_sane() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 12
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.0

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }

[[entities]]
kind = "ball"
position = [-0.5, -0.5, 0.0]
velocity = [1.0, 1.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    let mut sim = sc.build().unwrap();
    let mut hit = None;
    for _ in 0..30 {
        sim.step();
        if let Some(ev) = sim.events().iter().find_map(|e| match *e {
            engine_core::ContactEvent::StaticObstacle { entity, .. } if entity == 1 => Some(*e),
            _ => None,
        }) {
            hit = Some(ev);
            break;
        }
    }
    let event = hit.expect("corner contact event");
    match event {
        engine_core::ContactEvent::StaticObstacle {
            entity,
            obstacle,
            speed,
            point,
            normal,
        } => {
            assert_eq!((entity, obstacle), (1, 0));
            assert!((point[0] + 0.2).abs() < 1.0e-3, "corner x: {point:?}");
            assert!((point[1] + 0.2).abs() < 1.0e-3, "corner y: {point:?}");
            assert!(point[2].abs() < 1.0e-3);
            let inv = 1.0 / 2.0_f32.sqrt();
            assert!((normal[0] + inv).abs() < 1.0e-2, "corner normal: {normal:?}");
            assert!((normal[1] + inv).abs() < 1.0e-2, "corner normal: {normal:?}");
            assert!(normal[2].abs() < 1.0e-5);
            assert!((speed - 2.0_f32.sqrt()).abs() < 0.05, "closing speed: {speed}");
        }
        _ => unreachable!(),
    }
    // Reflected off the corner along the opposite diagonal.
    let ball = sim.view()[1];
    assert!(ball.velocity[0] < 0.0 && ball.velocity[1] < 0.0, "{ball:?}");
    assert!(ball.position.iter().all(|c| c.is_finite()));
}

#[test]
fn friction_acts_on_box_face_contact() {
    let sc = Scenario::from_toml_str(
        r#"
seed = 13
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, 0.0, 0.0]
restitution = 1.0
friction = 0.2

[[entities]]
kind = "obstacle"
position = [0.0, 0.0, 0.0]
params = { size = 0.3 }

[[entities]]
kind = "ball"
position = [-0.6, 0.1, 0.0]
velocity = [2.0, 1.0, 0.0]
params = { size = 0.1 }
"#,
    )
    .unwrap();
    let mut sim = sc.build().unwrap();
    let mut collided = false;
    for _ in 0..30 {
        sim.step();
        if sim.events().iter().any(|e| matches!(e, engine_core::ContactEvent::StaticObstacle { .. })) {
            collided = true;
            break;
        }
    }
    assert!(collided, "box contact event expected");
    let ball = sim.view()[1];
    assert!((ball.velocity[0] + 2.0).abs() < 0.1, "normal reflected: {ball:?}");
    // mu = 0.2, normal delta-v 4 -> tangential 1 reduced by 0.8 -> ~0.2.
    assert!((ball.velocity[1] - 0.2).abs() < 0.05, "tangential friction: {ball:?}");
    assert!(ball.velocity[2].abs() < 1.0e-5);
    assert!(ball.position.iter().all(|c| c.is_finite()));
}

// --- Dynamic AABB boxes (shape box/cube) ------------------------------------

const CRATE_KIND: &str = r#"
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.12, min = 0.05, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
"#;

#[test]
fn dynamic_box_falls_rests_on_floor_and_obeys_wall_friction() {
    // Fall & settle on the box floor.
    let src = format!(
        "seed = 30\nfixed_dt = 0.016666667\nhalf_extent = 2.0\ngravity = [0.0, -9.81, 0.0]\ndamping = 0.1\nrestitution = 0.3\nfriction = 0.4\nsubsteps = 2\n{CRATE_KIND}\n[[entities]]\nkind = \"crate\"\nposition = [0.0, 1.0, 0.0]\nvelocity = [0.0, 0.0, 0.0]\nparams = {{ size = 0.2 }}\n"
    );
    let sc = Scenario::from_toml_str(&src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(
        sc.effective_kinds()["crate"].effective_shape(),
        engine_core::Shape::Cube
    );
    let mut a = sc.build().unwrap();
    let mut b = Scenario::from_toml_str(&src).unwrap().build().unwrap();
    let mut settled = false;
    for step in 1..=500 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "crate divergence at {step}");
        let p = a.view()[0];
        assert!(p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite()));
        assert!(
            p.position[1] >= -(2.0 - 0.2) - 1.0e-3,
            "box penetrated floor at step {step}: {p:?}"
        );
        if step > 200 && (p.position[1] + 1.8).abs() < 0.02 {
            settled = true;
        }
    }
    assert!(settled, "crate did not settle on the floor");
    assert!(a.snapshot() == b.snapshot());

    // Box-wall tangential friction (cube colliding with +x wall).
    let wall_src = format!(
        "seed = 31\nfixed_dt = 0.016666667\nhalf_extent = 1.0\ngravity = [0.0, 0.0, 0.0]\nrestitution = 1.0\nfriction = 0.5\n{CRATE_KIND}\n[[entities]]\nkind = \"crate\"\nposition = [0.5, 0.2, 0.0]\nvelocity = [2.0, 1.0, 0.0]\nparams = {{ size = 0.1, restitution = 1.0, damping = 0.0, friction = 0.5 }}\n"
    );
    let mut sim = Scenario::from_toml_str(&wall_src).unwrap().build().unwrap();
    for _ in 0..25 {
        sim.step();
    }
    let p = sim.view()[0];
    assert!(p.velocity[0] < 0.0, "box should bounce off +x wall: {p:?}");
    assert!((p.velocity[1] - 0.5).abs() < 1.0e-4, "wall friction on box: {p:?}");
}

#[test]
fn dynamic_box_box_collision_and_sphere_hits_box() {
    // Box-box head-on elastic swap (equal sizes/masses).
    let src = format!(
        "seed = 32\nfixed_dt = 0.016666667\nhalf_extent = 5.0\ngravity = [0.0, 0.0, 0.0]\nrestitution = 1.0\nfriction = 0.0\n{CRATE_KIND}\n[[entities]]\nkind = \"crate\"\nposition = [-0.35, 0.0, 0.0]\nvelocity = [1.0, 0.0, 0.0]\nparams = {{ size = 0.2, restitution = 1.0, damping = 0.0, friction = 0.0 }}\n\n[[entities]]\nkind = \"crate\"\nposition = [0.35, 0.0, 0.0]\nvelocity = [-1.0, 0.0, 0.0]\nparams = {{ size = 0.2, restitution = 1.0, damping = 0.0, friction = 0.0 }}\n"
    );
    let sc = Scenario::from_toml_str(&src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    let mut pair_events = Vec::new();
    for _ in 0..25 {
        sim.step();
        for e in sim.events() {
            if let engine_core::ContactEvent::DynamicPair { a, b, speed } = *e {
                if a == 0 && b == 1 {
                    pair_events.push(speed);
                }
            }
        }
    }
    let v = sim.view();
    assert!(v[0].velocity[0] < -0.5, "box 0 should bounce back: {v:?}");
    assert!(v[1].velocity[0] > 0.5, "box 1 should move right: {v:?}");
    assert!(v[0].position[0] <= v[1].position[0] - 0.4 + 1.0e-3, "boxes still overlap: {v:?}");
    assert!(!pair_events.is_empty(), "expected box-box DynamicPair event");
    assert!((pair_events[0] - 2.0).abs() < 0.15, "closing speed: {pair_events:?}");

    // Sphere (id 1) hits a dynamic box (id 0): both move, event pair ids sorted.
    let sphere_hits = format!(
        "seed = 33\nfixed_dt = 0.016666667\nhalf_extent = 5.0\ngravity = [0.0, 0.0, 0.0]\nrestitution = 1.0\nfriction = 0.0\n{CRATE_KIND}\n[[entities]]\nkind = \"crate\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.0, 0.0, 0.0]\nparams = {{ size = 0.25, restitution = 1.0, damping = 0.0, friction = 0.0 }}\n\n[[entities]]\nkind = \"ball\"\nposition = [-0.7, 0.1, 0.0]\nvelocity = [2.0, 0.0, 0.0]\nparams = {{ size = 0.1 }}\n"
    );
    let sc2 = Scenario::from_toml_str(&sphere_hits).unwrap();
    assert!(sc2.validate().is_empty(), "{:?}", sc2.validate());
    let mut sim2 = sc2.build().unwrap();
    let mut pair = None;
    for _ in 0..30 {
        sim2.step();
        if let Some(ev) = sim2.events().iter().find_map(|e| match *e {
            engine_core::ContactEvent::DynamicPair { a, b, speed } => Some((a, b, speed)),
            _ => None,
        }) {
            pair = Some(ev);
            break;
        }
    }
    let (a, b, speed) = pair.expect("sphere-box DynamicPair event");
    assert_eq!((a, b), (0, 1));
    assert!((speed - 2.0).abs() < 0.1, "closing speed ~2: {speed}");
    let v2 = sim2.view();
    assert!(v2[0].velocity[0] > 0.1, "box should be pushed +x: {v2:?}");
    assert!(v2[1].velocity[0] < 1.9, "sphere slowed/bounced: {v2:?}");
    assert!(v2.iter().all(|p| p.position.iter().chain(p.velocity.iter()).all(|c| c.is_finite())));
}

#[test]
fn high_speed_dynamic_box_does_not_tunnel_static_box_or_sphere() {
    for obstacle_shape in ["box", "sphere"] {
        let src = format!(
            "seed = 34\nfixed_dt = 0.016666667\nhalf_extent = 2.0\ngravity = [0.0, 0.0, 0.0]\nrestitution = 1.0\nfriction = 0.0\n{CRATE_KIND}\n[kinds.obstacle]\nbehavior = \"static\"\nshape = \"{obstacle_shape}\"\n[[entities]]\nkind = \"obstacle\"\nposition = [0.0, 0.0, 0.0]\nparams = {{ size = 0.2 }}\n\n[[entities]]\nkind = \"crate\"\nposition = [-0.9, 0.0, 0.0]\nvelocity = [180.0, 0.0, 0.0]\nparams = {{ size = 0.05, restitution = 1.0, damping = 0.0, friction = 0.0 }}\n"
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        let mut a = sc.build().unwrap();
        let mut b = Scenario::from_toml_str(&src).unwrap().build().unwrap();
        let mut saw_static = false;
        for step in 1..=40 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "{obstacle_shape} step {step}");
            assert_eq!(a.events(), b.events());
            if a.events().iter().any(|e| matches!(e, engine_core::ContactEvent::StaticObstacle { .. })) {
                saw_static = true;
            }
            let view = a.view();
            assert_eq!(view[0].position, [0.0, 0.0, 0.0]);
            let bx = view[1];
            assert!(bx.position.iter().chain(bx.velocity.iter()).all(|c| c.is_finite()));
            assert!(
                bx.position[0] <= -0.25 + 1.0e-3,
                "box tunneled through static {obstacle_shape} at step {step}: {bx:?}"
            );
        }
        assert!(saw_static, "expected static {obstacle_shape} contact event");
    }
}

// --- Visual-only entity rotation metadata -----------------------------------

#[test]
fn entity_rotation_defaults_parse_validate_schema_and_round_trip() {
    // Default rotation is [0,0,0] and omitted from serialized TOML.
    let sc = Scenario::from_toml_str(
        "seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    assert_eq!(sc.entities[0].rotation, [0.0, 0.0, 0.0]);
    assert_eq!(sc.entities[0].rotation(), [0.0, 0.0, 0.0]);
    let text = sc.to_toml_string().unwrap();
    assert!(!text.contains("rotation"), "default rotation should be omitted:\n{text}");
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());

    // Explicit Euler degrees parse, validate, access and round-trip.
    let src = r#"
seed = 2
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
rotation = [10.0, -45.0, 90.5]
params = { size = 0.05 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert_eq!(sc.entities[0].rotation(), [10.0, -45.0, 90.5]);
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("rotation = ["), "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    assert_eq!(back.entities[0].rotation(), [10.0, -45.0, 90.5]);

    // Out-of-range and non-finite values report the per-axis entity path.
    let mut oh = sc.clone();
    oh.entities[0].rotation = [361.0, -360.001, 0.0];
    let issues = oh.validate();
    assert!(issues.iter().any(|e| e.path == "entities[0].rotation[0]"
        && e.message.contains("-360..=360")), "{issues:?}");
    assert!(issues.iter().any(|e| e.path == "entities[0].rotation[1]"), "{issues:?}");
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut x = sc.clone();
        x.entities[0].rotation = [0.0, bad, 0.0];
        let issues = x.validate();
        assert!(issues.iter().any(|e| e.path == "entities[0].rotation[1]"
            && e.message.contains("finite")), "bad={bad}: {issues:?}");
    }

    // Boundary values are accepted.
    for angle in [-360.0_f32, 360.0, 0.0] {
        let mut x = sc.clone();
        x.entities[0].rotation = [angle, angle, angle];
        assert!(x.validate().is_empty(), "angle {angle}: {:?}", x.validate());
    }

    // Schema documents the visual-only rotation field and range.
    let s = scenario::schema();
    for needle in [
        "rotation [f32; 3]",
        "visual-only metadata",
        "ignored by physics/colliders/AABB",
        "-360..=360",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
}

#[test]
fn entity_rotation_extends_save_and_hash_independence() {
    let base = r#"
seed = 40
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
restitution = 0.7
friction = 0.25
substeps = 4
[[entities]]
kind = "ball"
position = [0.0, 1.0, 0.0]
velocity = [0.2, 0.0, 0.0]
rotation = [15.0, 0.0, -30.0]
[[entities]]
kind = "obstacle"
position = [0.5, 0.2, 0.0]
params = { size = 0.3 }
"#;
    let base_path = write_tmp("rotbase", base);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"ball\"\nposition = [-0.5, 1.2, 0.0]\nvelocity = [0.0, 0.0, 0.2]\nrotation = [0.0, 45.0, 10.0]\n",
        tmp_name("rotbase")
    );
    let child_path = write_tmp("rotchild", &child);
    let sc = Scenario::load(&child_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.entities.len(), 3);
    assert_eq!(sc.entities[0].rotation(), [15.0, 0.0, -30.0], "base rotation kept");
    assert_eq!(sc.entities[1].rotation(), [0.0, 0.0, 0.0], "base default kept");
    assert_eq!(sc.entities[2].rotation(), [0.0, 45.0, 10.0], "child rotation loaded");
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("extends = "), "{text}");
    assert!(text.contains("rotation = ["), "{text}");
    assert!(text.contains("45.0") || text.contains("45"), "{text}");
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded, sc);
    assert_eq!(reloaded.entities[2].rotation(), [0.0, 45.0, 10.0]);

    // Rotation is visual-only: same seed/world with different rotations gives
    // identical simulation hashes.
    let plain = base.replace("rotation = [15.0, 0.0, -30.0]\n", "");
    let mut a = Scenario::from_toml_str(&plain).unwrap().build().unwrap();
    let mut b = Scenario::from_toml_str(base).unwrap().build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash(), "initial hash must ignore rotation");
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "simulation must ignore rotation");
    }
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn physics_collisions_scenario_asserts_and_hash() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenarios/physics_collisions.toml");
    let sc = Scenario::load(&path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let report = sc.evaluate_asserts().unwrap();
    assert!(report.passed, "physics_collisions asserts failed: {report:?}");
    assert_eq!(report.checked, 9);
    assert_eq!(report.final_state_hash_hex(), "84efe7a606b91d8e");
    let mut sim = sc.build().unwrap();
    assert_eq!(sim.state_hash(), 0x5abc8129d182d597);
    sim.step_n(120);
    assert_eq!(sim.state_hash(), 0x84efe7a606b91d8e);
}

// --- Visual asset bindings on kinds ----------------------------------------

#[test]
fn kind_asset_parse_validate_schema_and_round_trip() {
    let builtin = scenario::builtin_kinds();
    for (name, kind) in &builtin {
        assert_eq!(kind.asset, None, "builtin {name} asset");
        assert_eq!(kind.effective_asset(), None, "builtin {name} effective asset");
    }

    let src = r#"
seed = 5
[kinds.runner]
behavior = "physics"
shape = "capsule"
asset = "runner"
params = { size = { type = "f32", default = 0.12, min = 0.05, max = 0.2 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }

[kinds.box]
behavior = "static"
asset = "crate/crate_rounded.v2"
params = { size = { type = "f32", default = 0.15, min = 0.005, max = 1.0 } }

[kinds.plain]
behavior = "static"
params = { size = { type = "f32", default = 0.1, min = 0.005, max = 1.0 } }

[[entities]]
kind = "runner"
position = [0.0, 0.5, 0.0]
velocity = [0.0, 0.0, 0.0]

[[entities]]
kind = "box"
position = [0.5, 0.0, 0.0]

[[entities]]
kind = "plain"
position = [-0.5, 0.0, 0.0]
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.kinds["runner"].asset.as_deref(), Some("runner"));
    assert_eq!(sc.kinds["plain"].asset, None);
    let eff = sc.effective_kinds();
    assert_eq!(eff["runner"].asset.as_deref(), Some("runner"));
    assert_eq!(eff["runner"].effective_asset(), Some("runner"));
    assert_eq!(eff["box"].effective_asset(), Some("crate/crate_rounded.v2"));
    assert_eq!(eff["plain"].effective_asset(), None);
    assert_eq!(eff["ball"].effective_asset(), None);

    // Save round-trip preserves explicit asset and omits unset asset.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("asset = \"runner\""), "{text}");
    assert!(text.contains("asset = \"crate/crate_rounded.v2\""), "{text}");
    assert_eq!(text.matches("asset = ").count(), 2, "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let path = tmp_path("asset-roundtrip");
    sc.save(&path).unwrap();
    let loaded = Scenario::load(&path).unwrap();
    assert_eq!(loaded, sc);
    let _ = std::fs::remove_file(&path);

    // Empty, whitespace, uppercase, and malformed path segments are rejected
    // at the kind asset field path (parse accepts raw strings, validate rejects).
    for bad in ["", " ", "bad name", "Runner", "crate//x", "/crate", "crate/", "../x", "a..b", "bad@name"] {
        let toml = format!(
            "[kinds.bad]\nbehavior = \"static\"\nasset = \"{bad}\"\nparams = {{ size = {{ type = \"f32\", default = 0.1, min = 0.005, max = 1.0 }} }}\n"
        );
        let parsed = Scenario::from_toml_str(&toml).unwrap();
        let issues = parsed.validate();
        assert!(
            issues.iter().any(|e| e.path == "kinds.bad.asset" && e.message.contains("invalid asset")),
            "bad asset {bad:?}: {issues:?}"
        );
        assert!(parsed.build().is_err(), "bad asset {bad:?} must fail build");
    }

    // Schema documents the asset field, visual-only semantics and known names.
    let s = scenario::schema();
    for needle in [
        "asset  optional visual asset name",
        "assets/manifest.json",
        "available: runner, crate, crate_rounded, box_big, ramp_wedge",
        "visual-only metadata ignored by physics/colliders",
        "not part of simulation state/hashes",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
}

#[test]
fn kind_asset_extends_merge_and_hash_independence() {
    let base = r#"
seed = 22
half_extent = 2.0
[kinds.foo]
behavior = "physics"
shape = "cube"
asset = "crate"
params = { size = { type = "f32", default = 0.08, min = 0.005, max = 0.25 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 } }
[[entities]]
kind = "foo"
position = [0.0, 0.8, 0.0]
velocity = [0.2, 0.0, 0.0]
"#;
    let base_path = write_tmp("assetbase", base);
    let inherited = format!(
        "extends = \"{}\"\n[kinds.foo]\nbehavior = \"physics\"\nparams = {{ size = {{ type = \"f32\", default = 0.09, min = 0.005, max = 0.25 }} }}\n",
        tmp_name("assetbase")
    );
    let inh_path = write_tmp("assetinh", &inherited);
    let sc = Scenario::load(&inh_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.effective_kinds()["foo"].effective_asset(), Some("crate"));
    assert_eq!(sc.effective_kinds()["foo"].params["size"].default, 0.09);

    let overridden = format!(
        "extends = \"{}\"\n[kinds.foo]\nbehavior = \"physics\"\nasset = \"box_big\"\nparams = {{ size = {{ type = \"f32\", default = 0.09, min = 0.005, max = 0.25 }} }}\n",
        tmp_name("assetbase")
    );
    let ovr_path = write_tmp("assetovr", &overridden);
    let sc2 = Scenario::load(&ovr_path).unwrap();
    assert!(sc2.validate().is_empty(), "{:?}", sc2.validate());
    assert_eq!(sc2.effective_kinds()["foo"].effective_asset(), Some("box_big"));
    let text2 = sc2.to_toml_string().unwrap();
    assert!(text2.contains("extends ="), "{text2}");
    assert!(text2.contains("asset = \"box_big\""), "{text2}");
    assert!(!text2.contains("\"crate\""), "base asset must stay in base:\n{text2}");
    sc2.save(&ovr_path).unwrap();
    let reloaded = Scenario::load(&ovr_path).unwrap();
    assert_eq!(reloaded.kinds["foo"].asset.as_deref(), Some("box_big"));

    // Asset binding is visual-only metadata: changing it must not change state hash.
    let plain = r#"
seed = 33
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
restitution = 0.7
friction = 0.2
substeps = 4
[[entities]]
kind = "ball"
position = [-0.4, 1.0, 0.0]
velocity = [0.5, 0.0, 0.1]
params = { size = 0.08 }
[[entities]]
kind = "obstacle"
position = [0.2, 0.4, 0.0]
params = { size = 0.2 }
"#;
    let bound = format!(
        "{plain}\n[kinds.ball]\nbehavior = \"physics\"\nshape = \"icosahedron\"\nasset = \"runner\"\n[kinds.obstacle]\nbehavior = \"static\"\nshape = \"box\"\nasset = \"crate_rounded\"\n"
    );
    let mut a = Scenario::from_toml_str(plain).unwrap().build().unwrap();
    let sc_bound = Scenario::from_toml_str(&bound).unwrap();
    assert!(sc_bound.validate().is_empty(), "{:?}", sc_bound.validate());
    assert_eq!(sc_bound.effective_kinds()["ball"].effective_asset(), Some("runner"));
    assert_eq!(sc_bound.effective_kinds()["obstacle"].effective_asset(), Some("crate_rounded"));
    let mut b = sc_bound.build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash(), "asset must not affect initial hash");
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "asset must not affect simulation");
    }

    // Demo scenario kind bindings (visual-only; hashes pinned elsewhere).
    let base_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios");
    let game = Scenario::load(base_dir.join("game_demo.toml")).unwrap();
    assert!(game.validate().is_empty(), "{:?}", game.validate());
    let gk = game.effective_kinds();
    assert_eq!(gk["player"].effective_asset(), Some("runner_v2"));
    assert_eq!(gk["crate"].effective_asset(), Some("crate"));
    assert_eq!(gk["ball"].effective_asset(), Some("ball"));
    let phys = Scenario::load(base_dir.join("physics_demo.toml")).unwrap();
    assert!(phys.validate().is_empty(), "{:?}", phys.validate());
    assert_eq!(phys.effective_kinds()["crate"].effective_asset(), Some("crate"));

    let _ = std::fs::remove_file(&inh_path);
    let _ = std::fs::remove_file(&ovr_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn player_detaches_slides_and_reverses_after_static_wall_contact() {
    use engine_core::EntityAction;
    let src = r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.35
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.25, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 } }
[kinds.wall]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.45, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.6, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "wall"
position = [0.9, -1.55, 0.0]
params = { size = 0.45 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    let player = |sim: &Simulation| sim.view().into_iter().find(|p| p.id == 0).unwrap();
    for _ in 0..30 {
        sim.step();
    }
    let set_v = |sim: &mut Simulation, v: [f32; 3]| {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: v })
            .unwrap();
    };

    // Drive into the wall's -x face and keep pressing: contact clamps at x≈0.21.
    for _ in 0..80 {
        set_v(&mut sim, [2.0, 0.0, 0.0]);
        sim.step();
    }
    let hit = player(&sim);
    assert!((hit.position[0] - 0.21).abs() < 0.02, "hit x should sit at wall face: {hit:?}");
    // Keep pushing into the wall; velocity/position must stay finite and bounded.
    for _ in 0..40 {
        set_v(&mut sim, [2.0, 0.0, 0.0]);
        sim.step();
    }
    let pressed = player(&sim);
    assert!(pressed.position[0] <= 0.22, "pressing into wall must not pass/clamp wrong: {pressed:?}");
    assert!(pressed.speed < 10.0 && pressed.velocity[1].abs() < 5.0, "no runaway velocity: {pressed:?}");

    // Sliding tangentially while touching the wall must work (was frozen before).
    let z0 = pressed.position[2];
    for _ in 0..30 {
        set_v(&mut sim, [0.0, 0.0, 2.0]);
        sim.step();
    }
    let slid = player(&sim);
    assert!(slid.position[2] > z0 + 0.4, "player should slide along wall: start z={z0} got {slid:?}");
    assert!(slid.position[0] < 0.24, "slide keeps wall clearance: {slid:?}");

    // Reverse away from the wall: must detach immediately and travel freely.
    for _ in 0..30 {
        set_v(&mut sim, [-2.0, 0.0, 0.0]);
        sim.step();
    }
    let away = player(&sim);
    assert!(away.position[0] < 0.0, "player must detach after reversing: {away:?}");
    assert!(away.speed < 10.0, "velocity finite after detach: {away:?}");

    // Push into the wall face, slide diagonally along it and around its corner,
    // then reverse away; corner contact must not freeze the player either.
    let mut sim2 = sc.build().unwrap();
    for _ in 0..30 {
        sim2.step();
    }
    for _ in 0..60 {
        sim2.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, 0.0, 0.0] })
            .unwrap();
        sim2.step();
    }
    let face = sim2.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(face.position[0] <= 0.22 && face.position[0] >= 0.18, "face contact bounded: {face:?}");
    for _ in 0..80 {
        sim2.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, 0.0, 2.0] })
            .unwrap();
        sim2.step();
    }
    let around = sim2.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(around.position[2] > 0.8, "should slide along face and past corner: {around:?}");
    assert!(around.position[0] > 0.4, "should clear corner laterally: {around:?}");
    for _ in 0..30 {
        sim2.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [-2.0, 0.0, -2.0] })
            .unwrap();
        sim2.step();
    }
    let escaped = sim2.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(escaped.position[0] < around.position[0] - 0.3, "must detach after corner: {escaped:?}");
    assert!(escaped.speed < 10.0, "finite velocity after corner escape: {escaped:?}");
}

// --- Visual/outliner entity groups -----------------------------------------

#[test]
fn group_parse_validate_schema_and_round_trip() {
    use engine_core::{GroupDef, MAX_GROUP_NAME_LEN, MAX_GROUPS};
    // Valid groups parse, validate, expose accessors and round-trip.
    let src = r#"
seed = 1
half_extent = 2.0
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
[[entities]]
kind = "particle"
position = [0.3, 0.0, 0.0]
[[entities]]
kind = "particle"
position = [0.6, 0.0, 0.0]
[[groups]]
name = "Left Stack"
entities = [0, 2]
[[groups]]
name = "Right"
entities = [1]
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.groups().len(), 2);
    assert_eq!(sc.groups()[0], GroupDef { name: "Left Stack".into(), entities: vec![0, 2] });
    assert_eq!(sc.group_of_entity(0), Some(0));
    assert_eq!(sc.group_of_entity(1), Some(1));
    assert_eq!(sc.group_of_entity(2), Some(0));
    assert_eq!(sc.group_of_entity(99), None);
    assert_eq!(sc.group_of_entity(3), None);

    // TOML round-trip preserves groups; empty groups are omitted otherwise.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("[[groups]]"), "{text}");
    assert!(text.contains("name = \"Left Stack\""), "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    assert_eq!(back.groups()[0].entities, vec![0, 2]);
    assert_eq!(back.groups()[1].entities, vec![1]);
    let path = tmp_path("groups-roundtrip");
    sc.save(&path).unwrap();
    assert_eq!(Scenario::load(&path).unwrap(), sc);
    let _ = std::fs::remove_file(&path);
    let plain = Scenario::from_toml_str("seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n").unwrap();
    let plain_text = plain.to_toml_string().unwrap();
    assert!(!plain_text.contains("[[groups]]"), "{plain_text}");

    // Validation errors carry group/entity field paths.
    let bad = Scenario::from_toml_str(
        r#"
seed = 1
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
[[entities]]
kind = "particle"
position = [0.2, 0.0, 0.0]
[[groups]]
name = "  "
entities = []
[[groups]]
name = "A"
entities = [0, 0, 5]
[[groups]]
name = "B"
entities = [0]
[[groups]]
name = "A"
entities = [1]
"#,
    )
    .unwrap();
    let issues = bad.validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    for want in [
        "groups[0].name",
        "groups[0].entities",
        "groups[1].entities[1]",
        "groups[1].entities[2]",
        "groups[2].entities[0]",
        "groups[3].name",
    ] {
        assert!(paths.contains(&want), "missing {want} in {issues:?}");
    }
    assert!(bad.build().is_err());
    // Invalid name length/trimmed rules and empty group list bodies.
    for bad_name in [format!("x{}", "a".repeat(MAX_GROUP_NAME_LEN)), " lead".to_string(), "trail ".to_string(), "a\tb".to_string()] {
        let parsed = Scenario::from_toml_str(&format!(
            "[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n[[groups]]\nname = \"{}\"\nentities = [0]\n",
            bad_name
        ))
        .unwrap();
        let issues = parsed.validate();
        assert!(issues.iter().any(|e| e.path == "groups[0].name"), "name {bad_name:?}: {issues:?}");
    }
    assert_eq!(MAX_GROUPS >= 1, true);

    // Schema documents group fields, limits and semantics.
    let s = scenario::schema();
    for needle in [
        "[[groups]]",
        "name     string required",
        "entities [usize] required",
        "at most",
        "ignored by simulation/physics",
        "extends: base groups followed by child groups",
        "duplicate names",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
}

#[test]
fn group_edit_helpers_and_entity_index_consistency() {
    fn expect_err<T: std::fmt::Debug>(r: Result<T, engine_core::ScenarioError>) -> engine_core::ScenarioError {
        match r {
            Ok(v) => panic!("expected error, got {v:?}"),
            Err(e) => e,
        }
    }
    let mut sc = Scenario::from_toml_str(
        "seed = 1\nhalf_extent = 2.0\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n[[entities]]\nkind = \"particle\"\nposition = [0.2, 0.0, 0.0]\n[[entities]]\nkind = \"particle\"\nposition = [0.4, 0.0, 0.0]\n[[entities]]\nkind = \"particle\"\nposition = [0.6, 0.0, 0.0]\n",
    )
    .unwrap();
    let idx = sc.add_group("Alpha", vec![0, 2]).unwrap();
    assert_eq!(idx, 0);
    assert_eq!(sc.add_group("Beta", vec![3]).unwrap(), 1);
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());

    // add_group errors: duplicate name, empty members, out-of-range, within-group
    // duplicate, already-grouped entity; scenario stays unchanged on errors.
    let before = sc.clone();
    let err = expect_err(sc.add_group("Alpha", vec![1]));
    assert_eq!(err.path, "groups[2].name");
    assert!(err.message.contains("duplicate group name"), "{err}");
    let err = expect_err(sc.add_group("Gamma", vec![]));
    assert_eq!(err.path, "groups[2].entities");
    let err = expect_err(sc.add_group("Gamma", vec![9]));
    assert_eq!(err.path, "groups[2].entities[0]");
    let err = expect_err(sc.add_group("Gamma", vec![1, 1]));
    assert_eq!(err.path, "groups[2].entities[1]");
    let err = expect_err(sc.add_group("Gamma", vec![2, 1]));
    assert_eq!(err.path, "groups[2].entities[0]");
    assert!(err.message.contains("already used"), "{err}");
    let err = expect_err(sc.add_group("   ", vec![1]));
    assert_eq!(err.path, "groups[2].name");
    assert_eq!(sc, before, "failed add_group must not mutate scenario");

    // rename_group validates duplicates/empty/range.
    assert_eq!(expect_err(sc.rename_group(1, "Alpha")).path, "groups[1].name");
    assert_eq!(expect_err(sc.rename_group(1, " ")).path, "groups[1].name");
    assert_eq!(expect_err(sc.rename_group(9, "X")).path, "groups[9]");
    sc.rename_group(1, "Beta Renamed").unwrap();
    assert_eq!(sc.groups()[1].name, "Beta Renamed");
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());

    // ungroup removes entity from its group; emptying a group prunes it.
    assert!(!sc.ungroup(1));
    assert!(sc.ungroup(2));
    assert_eq!(sc.groups()[0].entities, vec![0]);
    assert_eq!(sc.group_of_entity(2), None);
    assert!(sc.ungroup(3));
    assert_eq!(sc.groups().len(), 1, "empty group pruned");
    assert_eq!(sc.groups()[0].name, "Alpha");

    // add_entity appends a new index not in any group; groups stay valid.
    let added = sc.add_entity("particle", [0.8, 0.0, 0.0]).unwrap();
    assert_eq!(added, 4);
    assert_eq!(sc.group_of_entity(added), None);
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let grp = sc.add_group("New", vec![4]).unwrap();
    assert_eq!(grp, 1);

    // remove_entity shifts later member indices and prunes emptied groups.
    sc.remove_entity(1).unwrap(); // removes ungrouped entity; members >1 shift down
    assert_eq!(sc.groups()[0].entities, vec![0], "Alpha unaffected by removing index 1");
    assert_eq!(sc.groups()[1].entities, vec![3], "New: 4 -> 3");
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    sc.remove_entity(0).unwrap(); // removes Alpha's only member -> group pruned
    assert_eq!(sc.groups().len(), 1);
    assert_eq!(sc.groups()[0].name, "New");
    assert_eq!(sc.groups()[0].entities, vec![2], "New: 3 -> 2");
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    sc.remove_entity(2).unwrap(); // empties New -> pruned
    assert!(sc.groups().is_empty());
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(expect_err(sc.remove_entity(99)).path, "entities[99]");

    // remove_group returns the removed definition and validates range.
    assert_eq!(sc.add_group("G", vec![0]).unwrap(), 0);
    let removed = sc.remove_group(0).unwrap();
    assert_eq!(removed.name, "G");
    assert_eq!(expect_err(sc.remove_group(0)).path, "groups[0]");
}

#[test]
fn group_extends_merge_round_trip_and_hash_neutrality() {
    use engine_core::GroupDef;
    let base = r#"
seed = 23
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
substeps = 4
[[entities]]
kind = "ball"
position = [-0.4, 1.0, 0.0]
velocity = [0.5, 0.0, 0.1]
params = { size = 0.08 }
[[entities]]
kind = "obstacle"
position = [0.2, 0.4, 0.0]
params = { size = 0.2 }
[[groups]]
name = "Base Group"
entities = [0, 1]
"#;
    let base_path = write_tmp("groupbase", base);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"ball\"\nposition = [0.8, 1.0, 0.0]\nvelocity = [-0.3, 0.0, 0.0]\nparams = {{ size = 0.06 }}\n[[groups]]\nname = \"Child Group\"\nentities = [2]\n",
        tmp_name("groupbase")
    );
    let child_path = write_tmp("groupchild", &child);
    let sc = Scenario::load(&child_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.groups().len(), 2, "base + child groups appended");
    assert_eq!(sc.groups()[0], GroupDef { name: "Base Group".into(), entities: vec![0, 1] });
    assert_eq!(sc.groups()[1], GroupDef { name: "Child Group".into(), entities: vec![2] });

    // Saving the variant keeps the small extends delta with only child group.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("extends ="), "{text}");
    assert!(text.contains("name = \"Child Group\""), "{text}");
    assert!(!text.contains("Base Group"), "base group stays in base file:\n{text}");
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded, sc);

    // Duplicate names across merged base+child are rejected at validation.
    let dup_child = format!(
        "extends = \"{}\"\n[[groups]]\nname = \"Base Group\"\nentities = [0]\n",
        tmp_name("groupbase")
    );
    let dup_path = write_tmp("groupdup", &dup_child);
    let dup_sc = Scenario::load(&dup_path).unwrap();
    let issues = dup_sc.validate();
    assert!(
        issues
            .iter()
            .any(|e| e.path == "groups[1].name" && e.message.contains("duplicate group name")),
        "{issues:?}"
    );
    assert!(dup_sc.build().is_err());

    // Groups are visual metadata: adding/changing them does not change hashes.
    let mut a = Scenario::from_toml_str(base).unwrap().build().unwrap();
    let mut sc_g = Scenario::from_toml_str(&base.replace(
        "[[groups]]\nname = \"Base Group\"\nentities = [0, 1]\n",
        "",
    ))
    .unwrap();
    sc_g.add_group("Added", vec![0, 1]).unwrap();
    assert!(sc_g.validate().is_empty(), "{:?}", sc_g.validate());
    let mut b = sc_g.build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash(), "groups must not affect initial hash");
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "groups must not affect simulation");
    }
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&dup_path);
    let _ = std::fs::remove_file(&base_path);
}

// --- Multi-box static colliders (collider_boxes) ----------------------------

#[test]
fn collider_boxes_parse_validate_schema_round_trip_and_extends() {
    use engine_core::ColliderBox;
    let src = r#"
seed = 1
half_extent = 3.0
[kinds.wall]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.1, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.4, min = 0.0, max = 1.0 } }
[[entities]]
kind = "wall"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }
collider_boxes = [
    { center = [0.0, 0.5, -0.5], half_extents = [0.6, 0.2, 0.3] },
    { center = [0.0, 0.9, 0.3], half_extents = [0.4, 0.4, 0.2] },
]
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.entities[0].collider_boxes.len(), 2);
    assert_eq!(
        sc.entities[0].collider_boxes[0],
        ColliderBox { center: [0.0, 0.5, -0.5], half_extents: [0.6, 0.2, 0.3] }
    );
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("collider_boxes"), "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let path = tmp_path("collider-boxes-roundtrip");
    sc.save(&path).unwrap();
    assert_eq!(Scenario::load(&path).unwrap(), sc);
    let _ = std::fs::remove_file(&path);
    // Empty collider_boxes are omitted from serialization.
    let plain = Scenario::from_toml_str(&format!("{src}\n").replace(
        "collider_boxes = [\n    { center = [0.0, 0.5, -0.5], half_extents = [0.6, 0.2, 0.3] },\n    { center = [0.0, 0.9, 0.3], half_extents = [0.4, 0.4, 0.2] },\n]\n",
        "",
    ))
    .unwrap();
    assert!(plain.entities[0].collider_boxes.is_empty());
    assert!(!plain.to_toml_string().unwrap().contains("collider_boxes"));

    // Static kind requirement.
    let non_static = Scenario::from_toml_str(
        "seed = 1\nhalf_extent = 2.0\n[kinds.dynamic]\nbehavior = \"physics\"\nshape = \"box\"\n[[entities]]\nkind = \"dynamic\"\nposition = [0.0, 0.0, 0.0]\nparams = { size = 0.2 }\ncollider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.2, 0.2, 0.2] }]\n",
    )
    .unwrap();
    let issues = non_static.validate();
    assert!(
        issues.iter().any(|e| e.path == "entities[0].collider_boxes"
            && e.message.contains("static")),
        "{issues:?}"
    );
    assert!(non_static.build().is_err());

    // Max box count (>64).
    let mut too_many = sc.clone();
    too_many.entities[0].collider_boxes = vec![
        ColliderBox { center: [0.0, 0.0, 0.0], half_extents: [0.1, 0.1, 0.1] };
        engine_core::MAX_COLLIDER_BOXES + 1
    ];
    let issues = too_many.validate();
    assert!(
        issues.iter().any(|e| e.path == "entities[0].collider_boxes"
            && e.message.contains("64")),
        "{issues:?}"
    );

    // Non-positive / non-finite half extents and non-finite centers.
    let mut bad_extents = sc.clone();
    bad_extents.entities[0].collider_boxes[0] = ColliderBox {
        center: [0.0, 0.0, 0.0],
        half_extents: [0.1, 0.0, -0.2],
    };
    let issues = bad_extents.validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"entities[0].collider_boxes[0].half_extents[1]"), "{issues:?}");
    assert!(paths.contains(&"entities[0].collider_boxes[0].half_extents[2]"), "{issues:?}");
    let mut non_finite = sc.clone();
    non_finite.entities[0].collider_boxes[0] = ColliderBox {
        center: [f32::NAN, 0.0, 0.0],
        half_extents: [0.1, f32::INFINITY, 0.1],
    };
    let issues = non_finite.validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    assert!(paths.contains(&"entities[0].collider_boxes[0].center[0]"), "{issues:?}");
    assert!(paths.contains(&"entities[0].collider_boxes[0].half_extents[1]"), "{issues:?}");

    // Extends: base boxes survive merging; child boxes append and serialize.
    let base = r#"
seed = 4
half_extent = 3.0
[kinds.wall]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.1, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.4, min = 0.0, max = 1.0 } }
[[entities]]
kind = "wall"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.5, 0.2, 0.5] }]
"#;
    let base_path = write_tmp("cboxbase", base);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"wall\"\nposition = [1.0, 0.0, 0.0]\nparams = {{ size = 0.2 }}\ncollider_boxes = [{{ center = [0.0, 0.1, 0.0], half_extents = [0.3, 0.1, 0.3] }}]\n",
        tmp_name("cboxbase")
    );
    let child_path = write_tmp("cboxchild", &child);
    let merged = Scenario::load(&child_path).unwrap();
    assert!(merged.validate().is_empty(), "{:?}", merged.validate());
    assert_eq!(merged.entities.len(), 2);
    assert_eq!(merged.entities[0].collider_boxes[0].half_extents, [0.5, 0.2, 0.5]);
    assert_eq!(merged.entities[1].collider_boxes[0].center, [0.0, 0.1, 0.0]);
    let delta_text = merged.to_toml_string().unwrap();
    assert!(delta_text.contains("extends ="), "{delta_text}");
    assert!(delta_text.contains("collider_boxes"), "{delta_text}");
    merged.save(&child_path).unwrap();
    assert_eq!(Scenario::load(&child_path).unwrap(), merged);
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);

    // Schema documents the field, relative centers, max boxes and static rule.
    let schema = scenario::schema();
    for needle in [
        "collider_boxes optional list of static AABB boxes",
        "center is RELATIVE to the entity position",
        "positive finite half-extents",
        "max 64 boxes",
        "behavior = \"static\"",
    ] {
        assert!(schema.contains(needle), "schema missing '{needle}':\n{schema}");
    }
}

#[test]
fn multibox_static_collider_climb_events_no_tunnel_and_determinism() {
    use engine_core::{ContactEvent, EntityAction};
    // 1) Climb the real stairs_test scene by holding forward (preserving vy).
    let stairs_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/stairs_test.toml");
    let sc = Scenario::load(&stairs_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    let mut sim_b = sc.build().unwrap();
    let initial = sim.state_hash();
    let mut max_y = f32::NEG_INFINITY;
    let mut obstacles = 0usize;
    let goal_y_reached = -3.06_f32;
    for step in 0..180 {
        let y_vel = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity[1];
        let act = EntityAction::SetVelocity { entity: 0, velocity: [0.0, y_vel, 1.5] };
        sim.apply_entity_action(act).unwrap();
        sim_b.apply_entity_action(act).unwrap();
        sim.step();
        sim_b.step();
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        max_y = max_y.max(p.position[1]);
        obstacles += sim.events().iter().filter(|e| matches!(e, ContactEvent::StaticObstacle { obstacle: 1, .. })).count();
        assert_eq!(sim.state_hash(), sim_b.state_hash(), "deterministic hash at step {step}");
        assert_eq!(sim.events(), sim_b.events(), "deterministic events at step {step}");
        if max_y >= goal_y_reached - 0.04 {
            break;
        }
    }
    assert!(max_y >= goal_y_reached - 0.04, "sphere did not climb stair top: max_y={max_y}");
    assert!(max_y > -3.5, "expected >0.75 rise from floor: max_y={max_y}");
    assert!(obstacles > 0, "stairs contacts must emit StaticObstacle with obstacle id 1");
    assert_ne!(sim.state_hash(), initial);

    // 2) Two static boxes on one entity (id 0): each box emits StaticObstacle
    //    with obstacle id 0 for its hitting ball (ids 1 and 2), deterministic order.
    let events_src = r#"
seed = 2
fixed_dt = 0.05
half_extent = 5.0
gravity = [0.0, 0.0, 0.0]
restitution = 0.5
friction = 0.0
substeps = 2
[kinds.rail]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.0, min = 0.0, max = 1.0 } }
[[entities]]
kind = "rail"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }
collider_boxes = [
    { center = [-2.0, 0.0, 0.0], half_extents = [0.2, 0.3, 0.3] },
    { center = [2.0, 0.0, 0.0], half_extents = [0.2, 0.3, 0.3] },
]
[[entities]]
kind = "ball"
position = [-3.2, 0.0, 0.0]
velocity = [4.0, 0.0, 0.0]
params = { size = 0.1 }
[[entities]]
kind = "ball"
position = [3.2, 0.0, 0.0]
velocity = [-4.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let esc = Scenario::from_toml_str(events_src).unwrap();
    assert!(esc.validate().is_empty(), "{:?}", esc.validate());
    let mut e1 = esc.build().unwrap();
    let mut e2 = esc.build().unwrap();
    let mut seen: Vec<(u32, u32, f32)> = Vec::new();
    for _ in 0..30 {
        e1.step();
        e2.step();
        assert_eq!(e1.state_hash(), e2.state_hash());
        assert_eq!(e1.events(), e2.events());
        for ev in e1.events() {
            if let ContactEvent::StaticObstacle { entity, obstacle, speed, .. } = ev {
                seen.push((*entity, *obstacle, *speed));
            }
        }
    }
    let balls: std::collections::BTreeSet<u32> = seen.iter().map(|(e, ..)| *e).collect();
    assert_eq!(balls, [1u32, 2].into_iter().collect(), "events from both boxes/entities: {seen:?}");
    assert!(seen.iter().all(|(_, o, s)| *o == 0 && *s > 0.0), "{seen:?}");

    // 3) No tunneling at high speed through a multi-box static collider.
    let tunnel_src = r#"
seed = 3
fixed_dt = 0.1
half_extent = 5.0
gravity = [0.0, 0.0, 0.0]
restitution = 0.2
friction = 0.0
substeps = 1
[kinds.wall]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.0, min = 0.0, max = 1.0 } }
[[entities]]
kind = "wall"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.2, 0.2, 0.2] }]
[[entities]]
kind = "ball"
position = [-1.0, 0.0, 0.0]
velocity = [10.0, 0.0, 0.0]
params = { size = 0.1 }
"#;
    let tsc = Scenario::from_toml_str(tunnel_src).unwrap();
    assert!(tsc.validate().is_empty(), "{:?}", tsc.validate());
    let mut ts = tsc.build().unwrap();
    ts.step();
    let ball = ts.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!(ball.position[0] <= -0.295 && ball.position[0] >= -0.31, "swept stop at box face: {ball:?}");
    assert!(ts.events().iter().any(|e| matches!(e, ContactEvent::StaticObstacle { entity: 1, obstacle: 0, speed, .. } if *speed > 9.0)), "{:?}", ts.events());
    let mut ts2 = tsc.build().unwrap();
    ts2.step();
    assert_eq!(ts.state_hash(), ts2.state_hash());
}

// --- Capsule body collider + walkable ramp --------------------------------

#[test]
fn capsule_collider_height_param_roundtrip_and_torso_blocking() {
    use engine_core::{ContactEvent, EntityAction};
    let src = r#"
seed = 9
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.2
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.01, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.legacy]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.01, min = 0.0, max = 1.0 } }
[kinds.beam]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.1, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.0, min = 0.0, max = 1.0 } }
[[entities]]
kind = "beam"
position = [0.0, 0.0, 0.0]
params = { size = 0.2 }
collider_boxes = [{ center = [0.0, -1.0, 0.0], half_extents = [1.0, 0.2, 0.2] }]
[[entities]]
kind = "player"
position = [0.0, -1.7, -1.0]
params = { size = 0.24 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("collider_height"), "{text}");
    assert_eq!(Scenario::from_toml_str(&text).unwrap(), sc);
    // Bad collider_height range rejected at the param path.
    let bad = src.replace(
        "collider_height = { type = \"f32\", default = 1.0, min = 0.3, max = 4.0 }",
        "collider_height = { type = \"f32\", default = 1.0, min = -1.0, max = 4.0 }",
    );
    let bad_sc = Scenario::from_toml_str(&bad).unwrap();
    let issues = bad_sc.validate();
    assert!(issues.iter().any(|e| e.path.starts_with("kinds.player.params.collider_height")), "{issues:?}");
    let schema = scenario::schema();
    assert!(schema.contains("collider_height"), "schema missing collider_height");
    assert!(schema.contains("VERTICAL CAPSULE body collider"), "schema capsule docs");
    // Extends inherits the capsule kind/collider_height params.
    let base_path = write_tmp("capsulebase", src);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"beam\"\nposition = [0.0, 0.0, 1.5]\nparams = {{ size = 0.2 }}\ncollider_boxes = [{{ center = [0.0, -1.0, 0.0], half_extents = [0.5, 0.2, 0.2] }}]\n",
        tmp_name("capsulebase")
    );
    let child_path = write_tmp("capsulechild", &child);
    let merged = Scenario::load(&child_path).unwrap();
    assert!(merged.validate().is_empty(), "{:?}", merged.validate());
    assert_eq!(merged.effective_kinds()["player"].params["collider_height"].default, 1.0);
    assert_eq!(merged.entities.len(), 3);
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);

    // Capsule torso hits the raised beam; legacy foot-only sphere passes under.
    let mut cap = sc.build().unwrap();
    let leg_src = src.replace("kind = \"player\"", "kind = \"legacy\"");
    let leg_sc = Scenario::from_toml_str(&leg_src).unwrap();
    assert!(leg_sc.validate().is_empty(), "{:?}", leg_sc.validate());
    let mut leg = leg_sc.build().unwrap();
    for _ in 0..40 { cap.step(); leg.step(); }
    let mut cap_max_z = f32::NEG_INFINITY;
    let mut cap_obstacle_events = 0usize;
    for _ in 0..90 {
        for sim in [&mut cap, &mut leg] {
            let y_vel = sim.view().into_iter().find(|p| p.id == 1).unwrap().velocity[1];
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 1, velocity: [0.0, y_vel, 2.0] }).unwrap();
            sim.step();
        }
        let cp = cap.view().into_iter().find(|p| p.id == 1).unwrap();
        cap_max_z = cap_max_z.max(cp.position[2]);
        cap_obstacle_events += cap.events().iter().filter(|e| matches!(e, ContactEvent::StaticObstacle { entity: 1, obstacle: 0, .. })).count();
    }
    let lp = leg.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!(cap_max_z < -0.25, "capsule torso blocked by raised beam: max_z={cap_max_z}");
    assert!(cap_obstacle_events > 0, "capsule beam contact event emitted");
    assert!(lp.position[2] > 0.5, "legacy sphere passes under raised beam: {lp:?}");
    // Determinism: replay same capsule scenario yields same hash/events.
    let mut cap2 = sc.build().unwrap();
    for _ in 0..40 { cap2.step(); }
    for _ in 0..90 {
        let y_vel = cap2.view().into_iter().find(|p| p.id == 1).unwrap().velocity[1];
        cap2.apply_entity_action(EntityAction::SetVelocity { entity: 1, velocity: [0.0, y_vel, 2.0] }).unwrap();
        cap2.step();
    }
    assert_eq!(cap.state_hash(), cap2.state_hash());
}

#[test]
fn ramp_wedge_collider_ramp_is_walkable_without_jumping() {
    use engine_core::EntityAction;
    let src = r#"
seed = 11
half_extent = 8.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.2
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.ramp_wedge]
behavior = "static"
shape = "box"
asset = "ramp_wedge"
params = { size = { type = "f32", default = 0.35, min = 0.05, max = 0.5 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.0, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [1.8, -7.6, -3.1]
params = { size = 0.24 }
[[entities]]
kind = "ramp_wedge"
position = [1.8, -7.65, -4.0]
params = { size = 0.35 }
collider_ramp = { axis = "-z", width = 0.70, length = 0.509347, height = 0.254674 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let run = || {
        let mut sim = sc.build().unwrap();
        for _ in 0..40 { sim.step(); }
        let rest_y = sim.view().into_iter().find(|p| p.id == 0).unwrap().position[1];
        let mut max_y = rest_y;
        for _ in 0..110 {
            let y_vel = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity[1];
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, y_vel, -1.5] }).unwrap();
            sim.step();
            max_y = max_y.max(sim.view().into_iter().find(|p| p.id == 0).unwrap().position[1]);
        }
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        (rest_y, max_y, p.position, sim.state_hash())
    };
    // game_demo places the same walkable ramp_wedge entity via collider_ramp.
    let gd_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml");
    let gd = Scenario::load(&gd_path).unwrap();
    assert!(gd.validate().is_empty(), "{:?}", gd.validate());
    let ramp = gd.entities.iter().find(|e| e.kind == "ramp_wedge").expect("game_demo ramp entity");
    assert!(ramp.collider_ramp.is_some(), "game_demo ramp collider_ramp");
    assert!(ramp.collider_boxes.is_empty(), "game_demo ramp boxes removed");
    let (rest_y, max_y, pos, hash) = run();
    let (_, max_y2, pos2, hash2) = run();
    assert!(max_y > rest_y + 0.20, "walked up ramp without jumping: rest={rest_y} max={max_y}");
    assert!(max_y < rest_y + 0.35, "ramp height bounded: {max_y}");
    assert_eq!((max_y, pos, hash), (max_y2, pos2, hash2), "deterministic ramp walk");
}

#[test]
fn standing_gap_zero_on_crate_crate_rounded_box_big_and_stairs_tops() {
    let floor = -5.0_f32;
    let cases: Vec<(&str, String, f32)> = vec![
        (
            "crate",
            r#"
[kinds.prop]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.05, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.15, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[[entities]]
kind = "prop"
position = [0.0, -4.7, 0.0]
params = { size = 0.3 }
"#.to_string(),
            -4.4,
        ),
        (
            "crate_rounded",
            r#"
[kinds.prop]
behavior = "physics"
shape = "cube"
asset = "crate_rounded"
params = { size = { type = "f32", default = 0.3, min = 0.05, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.15, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[[entities]]
kind = "prop"
position = [0.0, -4.7, 0.0]
params = { size = 0.3 }
"#.to_string(),
            -4.4,
        ),
        (
            "box_big",
            r#"
[kinds.prop]
behavior = "static"
shape = "cube"
asset = "box_big"
params = { size = { type = "f32", default = 0.45, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "prop"
position = [0.0, -4.55, 0.0]
params = { size = 0.45 }
"#.to_string(),
            -4.10,
        ),
        (
            "stairs",
            r#"
[kinds.prop]
behavior = "static"
shape = "box"
asset = "stairs"
params = { size = { type = "f32", default = 0.6, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.1, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "prop"
position = [0.0, -4.4, 0.0]
params = { size = 0.6 }
collider_boxes = [
    { center = [0.0, -0.5, -0.75], half_extents = [0.6, 0.1, 0.15] },
    { center = [0.0, -0.4, -0.45], half_extents = [0.6, 0.2, 0.15] },
    { center = [0.0, -0.3, -0.15], half_extents = [0.6, 0.3, 0.15] },
    { center = [0.0, -0.2, 0.15], half_extents = [0.6, 0.4, 0.15] },
    { center = [0.0, -0.1, 0.45], half_extents = [0.6, 0.5, 0.15] },
    { center = [0.0, 0.0, 0.75], half_extents = [0.6, 0.6, 0.15] },
]
"#.to_string(),
            -3.8,
        ),
    ];
    for (name, body, top) in cases {
        let player_z = if name == "stairs" { 0.75 } else { 0.0 };
        let src = format!(
            "seed = 1\nfixed_dt = 0.016666667\nhalf_extent = 5.0\ngravity = [0.0, -9.81, 0.0]\ndamping = 0.05\nrestitution = 0.2\nfriction = 0.35\nsubsteps = 4\n[kinds.player]\nbehavior = \"physics\"\nshape = \"capsule\"\nparams = {{ size = {{ type = \"f32\", default = 0.24, min = 0.05, max = 0.4 }}, speed = {{ type = \"f32\", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = \"f32\", default = 0.2, min = 0.0, max = 1.0 }}, damping = {{ type = \"f32\", default = 0.05, min = 0.0, max = 10.0 }}, friction = {{ type = \"f32\", default = 0.01, min = 0.0, max = 1.0 }}, collider_height = {{ type = \"f32\", default = 1.0, min = 0.3, max = 4.0 }} }}\n{body}\n[[entities]]\nkind = \"player\"\nposition = [0.0, {}, {player_z}]\nparams = {{ size = 0.24 }}\n",
            top + 0.24 + 0.08
        );
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{name}: {:?}", sc.validate());
        let mut sim = sc.build().unwrap();
        // settle player onto the object top
        for _ in 0..180 {
            sim.step();
        }
        let player = sim.view().into_iter().find(|p| p.id == 1).unwrap();
        let obj = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        let feet = player.position[1] - 0.24;
        let dynamic_top = if name == "stairs" || name == "box_big" { top } else { obj.position[1] + obj.size };
        let gap = feet - dynamic_top;
        println!("standing {name}: feet={feet:.4} visual_top={dynamic_top:.4} gap={gap:.4}");
        assert!(gap.abs() <= 0.02, "{name}: feet not flush with top (gap {gap})");
        assert!(player.position[1] - 0.24 >= floor - 0.001);
    }
}

#[test]
fn zero_restitution_static_box_stops_and_slides_without_velocity_reversal() {
    use engine_core::EntityAction;
    let sc = Scenario::from_toml_str(r#"
seed = 15
fixed_dt = 0.016666667
half_extent = 3.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.cube]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.45, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -2.7, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "cube"
position = [0.9, -2.55, 0.0]
params = { size = 0.45 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    for _ in 0..40 { sim.step(); }
    let drive = |sim: &mut engine_core::Simulation, vz: f32| {
        let vy = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity[1];
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, vy, vz] }).unwrap();
        sim.step();
    };
    // Run head-on into static cube x face (contact x = 0.45 - 0.24 = 0.21).
    let mut min_vx = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for _ in 0..90 {
        drive(&mut sim, 0.0);
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        min_vx = min_vx.min(p.velocity[0]);
        max_x = max_x.max(p.position[0]);
    }
    let hit = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!((hit.position[0] - 0.21).abs() < 0.03, "stops at face: {hit:?}");
    assert!(max_x <= 0.23, "no penetration past face: max_x={max_x}");
    assert!(min_vx >= -1.0e-4, "velocity must not reverse (min_vx={min_vx}): {hit:?}");
    assert!(hit.velocity[0].abs() <= 0.05, "normal velocity stops at face: {hit:?}");
    // Diagonal into the wall: slides along +z face without reversing x.
    let z0 = hit.position[2];
    let mut min_vx2 = f32::INFINITY;
    for _ in 0..15 {
        drive(&mut sim, 1.5);
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        min_vx2 = min_vx2.min(p.velocity[0]);
    }
    let slid = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(slid.position[2] > z0 + 0.2, "slides along face: {slid:?}");
    assert!(slid.position[0] <= 0.23, "stays in contact: {slid:?}");
    assert!(min_vx2 >= -1.0e-4, "no x velocity reversal while sliding: {slid:?}");
    assert!(slid.velocity[2] > 1.0, "tangential slide retained: {slid:?}");
}

#[test]
fn core_carry_attach_follow_release_and_snapshot_restore() {
    use engine_core::EntityAction;
    let sc = Scenario::from_toml_str(r#"
seed = 21
fixed_dt = 0.016666667
half_extent = 5.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[kinds.wall]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -4.7, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "crate"
position = [0.0, -4.7, 0.8]
params = { size = 0.3 }
[[entities]]
kind = "crate"
position = [0.0, -4.7, 4.0]
params = { size = 0.3 }
[[entities]]
kind = "wall"
position = [-0.5, -4.7, 0.4]
params = { size = 0.3 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut sim = sc.build().unwrap();
    for _ in 0..40 { sim.step(); }
    assert_eq!(sim.nearest_grabbable(0, 0.9, 0.35), Some(1), "nearest dynamic physics body (static/far ignored)");
    assert_eq!(sim.nearest_grabbable(0, 0.9, 0.2), None, "oversized body excluded by max_size");
    // Static/out-of-scope targets cannot be carried.
    assert!(sim.attach_carried(0, 3, [0.0; 3]).is_err());
    assert!(sim.attach_carried(0, 2, [0.0; 3]).is_err() == false); // attachable but far (caller reach)
    assert_eq!(sim.release_carried([0.0; 3]).unwrap(), Some(2));
    sim.attach_carried(0, 1, [0.0, 0.5, 0.55]).unwrap();
    assert_eq!(sim.carried_entity(), Some(1));
    assert_eq!(sim.carried_by(), Some((0, 1)));
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    let c = sim.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!((c.position[0] - p.position[0]).abs() < 1e-5);
    assert!((c.position[1] - (p.position[1] + 0.5)).abs() < 1e-5);
    assert!((c.position[2] - (p.position[2] + 0.55)).abs() < 1e-5);
    assert!(c.speed < 1e-5, "carried body velocity zeroed");
    // Carry follows carrier movement; snapshot preserves carry relation.
    let snap = sim.capture_state();
    for _ in 0..12 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, 0.0, 0.0] }).unwrap();
        sim.step();
    }
    let p1 = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    let c1 = sim.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!((c1.position[0] - (p1.position[0] + 0.0)).abs() < 1e-4);
    assert!((c1.position[2] - (p1.position[2] + 0.55)).abs() < 1e-4, "carried follows player");
    assert!((c1.position[1] - (p1.position[1] + 0.5)).abs() < 1e-4, "no gravity while carried");
    let hash_after = sim.state_hash();
    sim.restore_state(&snap);
    assert_eq!(sim.carried_entity(), Some(1), "snapshot restores carried relation");
    for _ in 0..12 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, 0.0, 0.0] }).unwrap();
        sim.step();
    }
    assert_eq!(sim.state_hash(), hash_after, "restored carry replay deterministic");
    let rel = sim.release_carried([2.0, 1.0, 0.0]).unwrap();
    assert_eq!(rel, Some(1));
    assert_eq!(sim.carried_entity(), None);
    assert_eq!(sim.release_carried([0.0; 3]).unwrap(), None);
    let rv = sim.view().into_iter().find(|p| p.id == 1).unwrap();
    assert_eq!(rv.velocity, [2.0, 1.0, 0.0], "release applies velocity");
    let y0 = rv.position[1];
    for _ in 0..10 { sim.step(); }
    let after = sim.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!(after.position[0] > rv.position[0] + 0.2, "released body moves ballistically");
    assert!(after.position[1] != y0, "gravity re-enabled after release");
}

// --- Entity visual metadata: name / tags ------------------------------------

#[test]
fn entity_name_tags_parse_validate_schema_roundtrip_helpers_and_hash_neutrality() {
    use engine_core::{MAX_ENTITY_NAME_LEN, MAX_ENTITY_TAGS};
    let src = r#"
seed = 31
half_extent = 4.0
gravity = [0.0, -9.81, 0.0]
substeps = 4
[[entities]]
kind = "ball"
position = [0.0, 1.0, 0.0]
velocity = [0.5, 0.0, 0.0]
params = { size = 0.08 }
name = "Hero Crate"
tags = ["stacks", "quest"]
[[entities]]
kind = "obstacle"
position = [0.3, 0.0, 0.0]
params = { size = 0.2 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.entities[0].name(), Some("Hero Crate"));
    assert_eq!(sc.entities[0].tags(), &["stacks".to_string(), "quest".to_string()]);
    assert_eq!(sc.entities[1].name(), None);
    assert!(sc.entities[1].tags().is_empty());
    // Omitted when empty in TOML.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("name = \"Hero Crate\""), "{text}");
    assert!(text.contains("tags = ["), "{text}");
    assert_eq!(text.matches("name = ").count(), 1, "{text}");
    assert_eq!(Scenario::from_toml_str(&text).unwrap(), sc);
    let path = tmp_path("entity-name-tags-roundtrip");
    sc.save(&path).unwrap();
    assert_eq!(Scenario::load(&path).unwrap(), sc);
    let _ = std::fs::remove_file(&path);
    let plain = Scenario::from_toml_str("seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n").unwrap();
    let ptext = plain.to_toml_string().unwrap();
    assert!(!ptext.contains("name =") && !ptext.contains("tags ="), "{ptext}");

    // Validation rules & field paths.
    let bad_name = format!("name = \"{}\"", "a".repeat(MAX_ENTITY_NAME_LEN + 1));
    for (frag, path) in [
        ("name = \"\"".to_string(), "entities[0].name"),
        ("name = \" padded \"".to_string(), "entities[0].name"),
        ("name = \"bad\\tname\"".to_string(), "entities[0].name"),
        (bad_name, "entities[0].name"),
        ("tags = [\"\"]".to_string(), "entities[0].tags[0]"),
        ("tags = [\" a\"]".to_string(), "entities[0].tags[0]"),
        ("tags = [\"a\", \"a\"]".to_string(), "entities[0].tags[1]"),
        ("tags = [\"bad\\ntag\"]".to_string(), "entities[0].tags[0]"),
    ] {
        let one = format!("seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n{frag}\n");
        let parsed = Scenario::from_toml_str(&one).unwrap();
        let issues = parsed.validate();
        assert!(issues.iter().any(|e| e.path == path), "frag {frag:?}: {issues:?}");
    }
    let too_many: Vec<String> = (0..=MAX_ENTITY_TAGS).map(|i| format!("\"t{i}\"")).collect();
    let one = format!("seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\ntags = [{}]\n", too_many.join(", "));
    let parsed = Scenario::from_toml_str(&one).unwrap();
    let issues = parsed.validate();
    assert!(issues.iter().any(|e| e.path == "entities[0].tags"), "{issues:?}");
    let long_tag = format!("tags = [\"{}\"]", "t".repeat(33));
    let parsed = Scenario::from_toml_str(&format!("seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n{long_tag}\n")).unwrap();
    assert!(parsed.validate().iter().any(|e| e.path == "entities[0].tags[0]"));

    // Accessors/setters + add_entity defaults + duplicate copies name/tags.
    let mut ed = Scenario::from_toml_str("seed = 1\nhalf_extent = 2.0\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n").unwrap();
    ed.set_entity_name(0, Some("Named")).unwrap();
    ed.set_entity_tags(0, vec!["a".into(), "b".into()]).unwrap();
    assert_eq!(ed.entities[0].name(), Some("Named"));
    assert_eq!(ed.entities[0].tags(), &["a".to_string(), "b".to_string()]);
    assert!(ed.set_entity_name(0, Some(" ")).is_err());
    assert!(ed.set_entity_tags(0, vec!["a".into(), "a".into()]).is_err());
    assert_eq!(ed.set_entity_name(9, Some("x")).unwrap_err().path, "entities[9]");
    let dup = ed.duplicate_entity(0).unwrap();
    assert_eq!(dup, 1);
    assert_eq!(ed.entities[1].name(), Some("Named"));
    assert_eq!(ed.entities[1].tags(), &["a".to_string(), "b".to_string()]);
    let added = ed.add_entity("particle", [0.5, 0.0, 0.0]).unwrap();
    assert_eq!(ed.entities[added].name(), None);
    assert!(ed.entities[added].tags().is_empty());
    ed.set_entity_name(0, None).unwrap();
    assert_eq!(ed.entities[0].name(), None);
    assert!(ed.validate().is_empty(), "{:?}", ed.validate());

    // Schema documents both fields + limits.
    let s = scenario::schema();
    for needle in [
        "name     optional string",
        "tags     optional array",
        "<=64 chars",
        "max 16",
        "visual/outliner metadata",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }

    // Extends: base/child entities keep their own name/tags; roundtrip delta.
    let base = r#"
seed = 5
half_extent = 2.0
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
name = "Base"
tags = ["base"]
"#;
    let base_path = write_tmp("entmetabase", base);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"particle\"\nposition = [0.4, 0.0, 0.0]\nname = \"Child\"\ntags = [\"child\"]\n",
        tmp_name("entmetabase")
    );
    let child_path = write_tmp("entmetachild", &child);
    let merged = Scenario::load(&child_path).unwrap();
    assert!(merged.validate().is_empty(), "{:?}", merged.validate());
    assert_eq!(merged.entities[0].name(), Some("Base"));
    assert_eq!(merged.entities[1].name(), Some("Child"));
    assert_eq!(merged.entities[1].tags(), &["child".to_string()]);
    let dt = merged.to_toml_string().unwrap();
    assert!(dt.contains("extends =") && dt.contains("name = \"Child\""), "{dt}");
    merged.save(&child_path).unwrap();
    assert_eq!(Scenario::load(&child_path).unwrap(), merged);
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&base_path);

    // Hash neutrality: metadata must not affect state or simulation.
    let plain_src = src.replace("name = \"Hero Crate\"\n", "").replace("tags = [\"stacks\", \"quest\"]\n", "");
    let mut a = Scenario::from_toml_str(src).unwrap().build().unwrap();
    let mut b = Scenario::from_toml_str(&plain_src).unwrap().build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    for i in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "metadata affected simulation at {i}");
    }
}

#[test]
fn collider_ramp_schema_validate_roundtrip_and_extends() {
    use engine_core::{ColliderRamp, RampAxis};
    let src = r#"
seed = 5
half_extent = 4.0
[kinds.bed]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.25, min = 0.05, max = 1.0 } }
[[entities]]
kind = "bed"
position = [0.0, -3.75, 0.0]
collider_ramp = { axis = "z", width = 1.0, length = 2.0, height = 0.8 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let ramp = sc.entities[0].collider_ramp.expect("ramp parsed");
    assert_eq!(ramp.axis, RampAxis::Z);
    assert_eq!(ramp.axis.as_str(), "z");
    assert_eq!((ramp.width, ramp.length, ramp.height), (1.0, 2.0, 0.8));
    assert!(sc.entities[0].collider_boxes.is_empty());
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("collider_ramp"), "{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let schema = engine_core::schema();
    assert!(schema.contains("collider_ramp"), "schema missing collider_ramp");
    for axis in ["x", "-x", "z", "-z"] {
        let s = format!("{src}").replace("axis = \"z\"", &format!("axis = \"{axis}\""));
        let parsed = Scenario::from_toml_str(&s).unwrap();
        assert!(parsed.validate().is_empty());
        assert_eq!(parsed.entities[0].collider_ramp.unwrap().axis.as_str(), axis);
    }
    // Invalid axis is rejected at parse; non-static/zero/negative/NaN ramp rejected at field paths.
    let bad_axis = src.replace("axis = \"z\"", "axis = \"y\"");
    assert!(Scenario::from_toml_str(&bad_axis).is_err());
    let non_static = src.replace("behavior = \"static\"", "behavior = \"physics\"");
    let bad = Scenario::from_toml_str(&non_static).unwrap();
    assert!(bad.validate().iter().any(|e| e.path == "entities[0].collider_ramp"), "{:?}", bad.validate());
    for (field, bad_val) in [("width", 0.0), ("length", -1.0), ("height", f32::NAN)] {
        let mut sc2 = sc.clone();
        let mut r = sc2.entities[0].collider_ramp.unwrap();
        match field {
            "width" => r.width = bad_val,
            "length" => r.length = bad_val,
            _ => r.height = bad_val,
        }
        sc2.entities[0].collider_ramp = Some(r);
        let issues = sc2.validate();
        assert!(issues.iter().any(|e| e.path == format!("entities[0].collider_ramp.{field}")), "{field}: {issues:?}");
    }
    // Extends appends an entity with its ramp unchanged.
    let dir = std::env::temp_dir().join(format!("engine-ramp-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("base.toml"), src).unwrap();
    std::fs::write(
        dir.join("child.toml"),
        "extends = \"base.toml\"\n[[entities]]\nkind = \"bed\"\nposition = [1.0, -3.75, 0.0]\ncollider_ramp = { axis = \"-x\", width = 0.5, length = 1.0, height = 0.3 }\n",
    )
    .unwrap();
    let merged = Scenario::load(dir.join("child.toml")).unwrap();
    assert!(merged.validate().is_empty(), "{:?}", merged.validate());
    assert_eq!(merged.entities.len(), 2);
    assert_eq!(merged.entities[0].collider_ramp, Some(ramp));
    assert_eq!(merged.entities[1].collider_ramp.unwrap().axis, RampAxis::NegX);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = ColliderRamp { axis: RampAxis::X, width: 1.0, length: 1.0, height: 0.5 };
}

#[test]
fn collider_ramp_player_pushes_crate_over_slope() {
    use engine_core::EntityAction;
    let src = r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 3.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.05, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.ramp]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.25, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.6, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -2.76, -1.9]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "crate"
position = [0.0, -2.7, -1.35]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.3 }
[[entities]]
kind = "ramp"
position = [0.0, -2.75, 0.0]
collider_ramp = { axis = "z", width = 1.0, length = 2.0, height = 1.0 }
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let run = || {
        let mut sim = sc.build().unwrap();
        let mut crate_max_y = f32::NEG_INFINITY;
        let mut crate_max_z = f32::NEG_INFINITY;
        let mut player_max_y = f32::NEG_INFINITY;
        let mut passed_tick = None;
        let mut crate_above_ticks = 0usize;
        for tick in 0..220 {
            let py = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity[1];
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, py, 2.0] }).unwrap();
            sim.step();
            let crate_p = sim.view().into_iter().find(|p| p.id == 1).unwrap();
            let player_p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            crate_max_y = crate_max_y.max(crate_p.position[1]);
            crate_max_z = crate_max_z.max(crate_p.position[2]);
            player_max_y = player_max_y.max(player_p.position[1]);
            if crate_p.position[1] > -2.2 { crate_above_ticks += 1; }
            if passed_tick.is_none() && crate_p.position[2] > 1.35 && crate_p.position[1] > -2.1 {
                passed_tick = Some(tick);
            }
        }
        let final_crate = sim.view().into_iter().find(|p| p.id == 1).unwrap();
        let final_player = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        (crate_max_y, crate_max_z, player_max_y, passed_tick, crate_above_ticks, final_crate, final_player, sim.state_hash())
    };
    let (cmax_y, cmax_z, pmax_y, passed, above, fc, fp, hash) = run();
    eprintln!("PUSH crate max_y={cmax_y} max_z={cmax_z} player_max_y={pmax_y} passed={passed:?} above_ticks={above} final_crate={:?} final_player={:?} hash={hash:016x}", fc.position, fp.position);
    assert!(cmax_y > -2.0, "crate climbed ramp: max_y={cmax_y}");
    assert!(passed.is_some(), "crate crossed top of ramp: max_z={cmax_z}");
    assert!(pmax_y > -2.35, "player climbed/entered ramp: max_y={pmax_y}");
    let _ = (cmax_z, above);
}

#[test]
fn collider_ramp_resting_objects_use_slope_friction() {
    let base = r#"
seed = 3
fixed_dt = 0.016666667
half_extent = 3.0
gravity = [0.0, -9.81, 0.0]
damping = 0.0
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.ramp]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.25, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = {rf}, min = 0.0, max = 1.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.9, min = 0.0, max = 1.0 } }
[kinds.ball]
behavior = "physics"
shape = "sphere"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.9, min = 0.0, max = 1.0 } }
"#;
    let body = r#"
[[entities]]
kind = "ramp"
position = [0.0, -2.75, 0.0]
collider_ramp = { axis = "z", width = 1.2, length = 2.0, height = 1.0 }
[[entities]]
kind = "crate"
position = [-0.2, -2.05, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.3 }
[[entities]]
kind = "ball"
position = [0.4, -2.3, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.2 }
"#;
    let run = |ramp_friction: &str| {
        let src = base.replace("{rf}", ramp_friction) + body;
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        let mut sim = sc.build().unwrap();
        for _ in 0..120 { sim.step(); }
        let v = sim.view();
        let crate_p = v.iter().find(|p| p.id == 1).unwrap().position;
        let ball_p = v.iter().find(|p| p.id == 2).unwrap().position;
        (crate_p, ball_p)
    };
    let (crate_hi, ball_hi) = run("0.9");
    let (crate_lo, ball_lo) = run("0.0");
    eprintln!("FRICTION high crate={crate_hi:?} ball={ball_hi:?} low crate={crate_lo:?} ball={ball_lo:?}");
    assert!(crate_hi[2].abs() < 0.08 && ball_hi[2].abs() < 0.08, "high friction holds on slope");
    assert!((crate_hi[0] + 0.2).abs() < 0.02 && (ball_hi[0] - 0.4).abs() < 0.02, "high friction x stable");
    assert!(crate_hi[1] > -2.3 && ball_hi[1] > -2.6, "objects remain on slope height");
    assert!(crate_lo[2] < -0.4 && ball_lo[2] < -0.4, "low friction slides down slope");
}

fn mechanics_player_kind() -> &'static str {
    "[kinds.player]\nbehavior = \"physics\"\nshape = \"capsule\"\nparams = { size = { type = \"f32\", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = \"f32\", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = \"f32\", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = \"f32\", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = \"f32\", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = \"f32\", default = 1.0, min = 0.3, max = 4.0 } }\n"
}

#[test]
fn mechanics_schema_validation_roundtrip_and_extends() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/mechanics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.entities.len(), 11);
    assert!(sc.entities[3].collider_arc.is_some());
    assert!(sc.entities[5].conveyor.is_some());
    assert_eq!(sc.entities[7].trigger_door.as_deref(), Some("gate"));
    assert!(sc.entities[8].door.is_some() && sc.entities[8].name.as_deref() == Some("gate"));
    assert!(sc.entities[9].elevator.is_some());
    let text = sc.to_toml_string().unwrap();
    for k in ["collider_arc", "conveyor", "trigger_door", "door", "elevator"] {
        assert!(text.contains(k), "roundtrip missing {k}");
    }
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let schema = engine_core::schema();
    for k in ["collider_arc", "conveyor", "trigger_door", "door =", "elevator"] {
        assert!(schema.contains(k), "schema missing {k}");
    }
    // Invalid combinations/paths.
    let base = format!("seed=1\nhalf_extent=6.0\n{}", mechanics_player_kind());
    let non_static = format!("{base}[kinds.box]\nbehavior=\"static\"\nparams={{size={{type=\"f32\",default=0.2,min=0.05,max=1.0}}}}\n[[entities]]\nkind=\"player\"\nposition=[0.0,-5.76,0.0]\nconveyor={{dir=\"+z\",speed=1.0}}\n");
    let bad = Scenario::from_toml_str(&non_static).unwrap();
    assert!(bad.validate().iter().any(|e| e.path == "entities[0].conveyor"), "{:?}", bad.validate());
    // Elevator axis accepts x/y/z; unknown axis strings are rejected at parse.
    let el_kind = "[kinds.el]\nbehavior=\"static\"\nparams={size={type=\"f32\",default=0.2,min=0.05,max=1.0}}\n";
    for (axis, want) in [("x", engine_core::scenario::Axis::X), ("y", engine_core::scenario::Axis::Y), ("z", engine_core::scenario::Axis::Z)] {
        let src = format!("{base}{el_kind}[[entities]]\nkind=\"el\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"{axis}\",range=1.0,speed=1.0}}\n");
        let sc2 = Scenario::from_toml_str(&src).unwrap();
        assert!(sc2.validate().is_empty(), "{axis}: {:?}", sc2.validate());
        assert_eq!(sc2.entities[0].elevator.unwrap().axis, want);
        let text2 = sc2.to_toml_string().unwrap();
        assert!(text2.contains(&format!("axis = \"{axis}\"")), "{text2}");
        assert_eq!(Scenario::from_toml_str(&text2).unwrap(), sc2);
    }
    let schema = engine_core::schema();
    assert!(schema.contains("axis = \"x\"|\"y\"|\"z\""), "schema missing elevator axis x/y/z");
    let bad_axis = format!("{base}{el_kind}[[entities]]\nkind=\"el\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"w\",range=1.0,speed=1.0}}\n");
    assert!(Scenario::from_toml_str(&bad_axis).is_err());
    let non_static_el = format!("{base}[kinds.el2]\nbehavior=\"physics\"\nparams={{size={{type=\"f32\",default=0.2,min=0.05,max=1.0}}}}\n[[entities]]\nkind=\"el2\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"x\",range=1.0,speed=1.0}}\n");
    assert!(Scenario::from_toml_str(&non_static_el).unwrap().validate().iter().any(|e| e.path == "entities[0].elevator"));
    let xsrc = format!("{base}{el_kind}[[entities]]\nkind=\"el\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"x\",range=1.0,speed=1.0,phase=0.25}}\n");
    let xsc = Scenario::from_toml_str(&xsrc).unwrap();
    assert!(xsc.validate().is_empty(), "{:?}", xsc.validate());
    for (field, bad_val) in [("range", 0.0), ("speed", -1.0), ("phase", 1.5), ("phase", f32::NAN)] {
        let mut s2 = xsc.clone();
        let mut el2 = s2.entities[0].elevator.unwrap();
        match field {
            "range" => el2.range = bad_val,
            "speed" => el2.speed = bad_val,
            _ => el2.phase = bad_val,
        }
        s2.entities[0].elevator = Some(el2);
        let issues = s2.validate();
        assert!(issues.iter().any(|e| e.path == format!("entities[0].elevator.{field}")), "{field}={bad_val}: {issues:?}");
    }
    // Extends appends x/z horizontal elevator entities and saves a small delta.
    let bsrc = format!("seed = 3\nhalf_extent = 6.0\n{el_kind}[[entities]]\nkind=\"el\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"y\",range=2.0,speed=1.0,mode=\"pingpong\",phase=0.25}}\n");
    let _ = write_tmp("elbase", &bsrc);
    let csrc = format!("extends = \"{}\"\n[[entities]]\nkind=\"el\"\nposition=[0.0,-4.0,0.0]\nelevator={{axis=\"x\",range=1.5,speed=0.5,mode=\"loop\"}}\n[[entities]]\nkind=\"el\"\nposition=[1.0,-4.0,0.0]\nelevator={{axis=\"z\",range=1.0,speed=2.0,phase=0.5}}\n", tmp_name("elbase"));
    let cpath = write_tmp("elchild", &csrc);
    let merged = Scenario::load(&cpath).unwrap();
    assert!(merged.validate().is_empty(), "{:?}", merged.validate());
    assert_eq!(merged.entities.len(), 3);
    assert_eq!(merged.entities[0].elevator.unwrap().axis, engine_core::scenario::Axis::Y);
    assert_eq!(merged.entities[1].elevator.unwrap().axis, engine_core::scenario::Axis::X);
    assert_eq!(merged.entities[2].elevator.unwrap().axis, engine_core::scenario::Axis::Z);
    assert_eq!(merged.entities[2].elevator.unwrap().phase, 0.5);
    let delta = merged.to_toml_string().unwrap();
    assert!(delta.contains("extends = "), "{delta}");
    assert_eq!(delta.matches("[[entities]]").count(), 2, "{delta}");
    assert!(delta.contains("axis = \"x\"") && delta.contains("axis = \"z\""), "{delta}");
    std::fs::write(&cpath, &delta).unwrap();
    let reloaded = Scenario::load(&cpath).unwrap();
    assert_eq!(reloaded, merged);
    let _ = std::fs::remove_file(&cpath);
    let _ = std::fs::remove_file(tmp_path("elbase"));
    let bad_target = format!("{base}[kinds.bt]\nbehavior=\"static\"\nparams={{size={{type=\"f32\",default=0.2,min=0.05,max=1.0}}}}\n[[entities]]\nkind=\"bt\"\nposition=[0.0,-5.0,0.0]\ntrigger_door=\"missing\"\n");
    assert!(Scenario::from_toml_str(&bad_target).unwrap().validate().iter().any(|e| e.path == "entities[0].trigger_door"));
    let bad_arc = format!("{base}[kinds.bx]\nbehavior=\"static\"\nparams={{size={{type=\"f32\",default=0.2,min=0.05,max=1.0}}}}\n[[entities]]\nkind=\"bx\"\nposition=[0.0,-5.0,0.0]\ncollider_arc={{radius=1.0,thickness=0.2,height=1.0,start_angle=0.0,arc_deg=0.0}}\n");
    assert!(Scenario::from_toml_str(&bad_arc).unwrap().validate().iter().any(|e| e.path == "entities[0].collider_arc.arc_deg"));
}

#[test]
fn mechanics_conveyor_button_door_and_elevator_scripted() {
    use engine_core::EntityAction;
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/mechanics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    let mut a = sc.build().unwrap();
    let mut b = sc.build().unwrap();
    for _ in 0..120 {
        a.step();
        b.step();
    }
    assert_eq!(a.state_hash(), b.state_hash(), "mechanics_demo deterministic");
    let va = a.view();
    let crate6 = va.iter().find(|p| p.id == 6).unwrap();
    assert!(crate6.position[2] > -2.8, "conveyor carried crate +Z: {:?}", crate6.position);
    let crate10 = va.iter().find(|p| p.id == 10).unwrap();
    assert!((crate10.position[1] + 3.48).abs() < 0.02, "elevator carried crate: {:?}", crate10.position);

    // Custom pressure-plate -> swing door scenario: a crate on the button holds the door open.
    let door_sc = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.3, min = 0.08, max = 0.5 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.2, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.45, min = 0.0, max = 1.0 }} }}
[kinds.button]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.05, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[kinds.door]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.5, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [0.0, -5.76, 0.8]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "crate"
position = [0.0, -5.59, 0.0]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.3 }}
[[entities]]
kind = "button"
position = [0.0, -5.945, 0.0]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [0.2, 0.055, 0.2] }}]
trigger_door = "gate"
[[entities]]
kind = "door"
name = "gate"
position = [0.0, -5.2, 1.5]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [0.5, 0.8, 0.06] }}]
door = {{ open = "swing" }}
"#, player = mechanics_player_kind());
    let dsc = Scenario::from_toml_str(&door_sc).unwrap();
    assert!(dsc.validate().is_empty(), "{:?}", dsc.validate());
    let mut sim = dsc.build().unwrap();
    assert_eq!(sim.door_open_kind(3), Some(engine_core::DoorOpen::Swing));
    for _ in 0..20 { sim.step(); }
    let p1 = sim.door_progress(3).unwrap();
    assert!(p1 > 0.9, "crate on button opens door: {p1}");
    let cap = sim.capture_state();
    let mut sim2 = sim.clone();
    for _ in 0..30 {
        sim.step();
        sim2.step();
    }
    assert_eq!(sim.door_progress(3), sim2.door_progress(3));
    assert_eq!(sim.state_hash(), sim2.state_hash());
    let mut restored = dsc.build().unwrap();
    restored.restore_state(&cap);
    for _ in 0..10 { restored.step(); }
    assert!((restored.door_progress(3).unwrap() - 1.0).abs() < 1e-4, "restored door state continues");
    // Walk through the open door (door z=1.5, panel front z=1.44).
    for _ in 0..80 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, 1.5] }).unwrap();
        sim.step();
    }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[2] > 1.8, "player walked through open door: {:?}", p.position);

    // Closed door blocks a player not pressing the button.
    let blocked_sc = door_sc
        .replace("position = [0.0, -5.59, 0.0]", "position = [3.5, -5.7, -4.0]")
        .replace("position = [0.0, -5.76, 0.8]", "position = [0.0, -5.76, 0.8]");
    let bsc = Scenario::from_toml_str(&blocked_sc).unwrap();
    let mut sim = bsc.build().unwrap();
    for _ in 0..20 { sim.step(); }
    assert!(sim.door_progress(3).unwrap() < 0.1, "no button press -> closed: {}", sim.door_progress(3).unwrap());
    for _ in 0..80 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, 1.5] }).unwrap();
        sim.step();
    }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[2] < 1.25, "closed door blocks player at side: {:?}", p.position);

    // Elevator carries the player up; stepping off drops back to the floor.
    let el_sc = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
[kinds.el]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.1, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [0.0, -5.54, 0.0]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "el"
position = [0.0, -5.9, 0.0]
collider_boxes = [{{ center = [0.0, 0.06, 0.0], half_extents = [0.6, 0.06, 0.6] }}]
elevator = {{ axis = "y", range = 2.0, speed = 1.0, mode = "pingpong" }}
"#, player = mechanics_player_kind());
    let esc = Scenario::from_toml_str(&el_sc).unwrap();
    assert!(esc.validate().is_empty(), "{:?}", esc.validate());
    let mut sim = esc.build().unwrap();
    for _ in 0..120 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 2.0).abs() < 1e-3, "elevator offset");
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!((p.position[1] - (-3.54)).abs() < 0.03, "player rides elevator up: {:?}", p.position);
    for _ in 0..30 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [2.0, 0.0, 0.0] }).unwrap();
        sim.step();
    }
    for _ in 0..90 { sim.step(); }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[0] > 0.8, "player stepped off platform: {:?}", p.position);
    assert!((p.position[1] - (-5.76)).abs() < 0.04, "player falls to floor after step-off: {:?}", p.position);
}

#[test]
fn mechanics_horizontal_elevator_x_z_motion_carry_phase_modes() {
    let kinds = r#"[kinds.el]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.1, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
"#;
    let make = |axis: &str, range: f32, speed: f32, mode: &str, phase: f32| -> Scenario {
        let src = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
{kinds}
[[entities]]
kind = "player"
position = [0.5, -5.54, 0.4]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "el"
position = [0.0, -5.9, 0.0]
collider_boxes = [{{ center = [0.0, 0.06, 0.0], half_extents = [1.0, 0.06, 1.0] }}]
elevator = {{ axis = "{axis}", range = {range:?}, speed = {speed:?}, mode = "{mode}", phase = {phase:?} }}
[[entities]]
kind = "crate"
position = [-0.4, -5.48, -0.3]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.3 }}
[[entities]]
kind = "crate"
position = [0.0, -5.6, -2.5]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.3 }}
"#, player = mechanics_player_kind(), kinds = kinds);
        Scenario::from_toml_str(&src).unwrap()
    };
    let pos_of = |sim: &Simulation, id: u32| sim.view().into_iter().find(|p| p.id == id).unwrap().position;

    // X pingpong (phase 0): platform rides +X to range and back, carrying player + crate.
    let sc_x = make("x", 2.0, 1.0, "pingpong", 0.0);
    assert!(sc_x.validate().is_empty(), "{:?}", sc_x.validate());
    let mut sim = sc_x.build().unwrap();
    for _ in 0..60 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 1.0).abs() < 1e-3, "x offset: {:?}", sim.elevator_offset(1));
    let el = pos_of(&sim, 1);
    assert!((el[0] - 1.0).abs() < 0.01 && (el[1] + 5.9).abs() < 1e-3 && el[2].abs() < 0.01, "x platform: {el:?}");
    let p = pos_of(&sim, 0);
    assert!((p[0] - 1.5).abs() < 0.03 && (p[2] - 0.4).abs() < 0.03 && (p[1] + 5.54).abs() < 0.05, "x player carried: {p:?}");
    assert!(sim.is_supported(0), "player supported on x platform");
    let crate_p = pos_of(&sim, 2);
    assert!((crate_p[0] - 0.6).abs() < 0.04 && (crate_p[1] + 5.48).abs() < 0.05, "x crate carried: {crate_p:?}");
    let floor_crate = pos_of(&sim, 3);
    assert!(floor_crate[0].abs() < 0.02 && floor_crate[2] + 2.5 < 0.02 && (floor_crate[1] + 5.7).abs() < 0.03, "off-platform crate stays: {floor_crate:?}");
    // Capture/restore + deterministic hashes across horizontal motion.
    let cap = sim.capture_state();
    let h60 = sim.state_hash();
    let mut copy = sim.clone();
    let mut fresh = sc_x.build().unwrap();
    fresh.restore_state(&cap);
    assert_eq!(fresh.state_hash(), h60, "restored horizontal elevator state hash");
    for _ in 0..60 { sim.step(); copy.step(); fresh.step(); }
    assert_eq!(sim.state_hash(), copy.state_hash());
    assert_eq!(sim.state_hash(), fresh.state_hash());
    assert_ne!(sim.state_hash(), h60);
    // Peak at tick 120 (offset 2), then pingpong returns to offset 1 at tick 180.
    assert!((sim.elevator_offset(1).unwrap() - 2.0).abs() < 1e-3);
    assert!((pos_of(&sim, 1)[0] - 2.0).abs() < 0.01);
    assert!((pos_of(&sim, 0)[0] - 2.5).abs() < 0.03, "x peak player: {:?}", pos_of(&sim, 0));
    for _ in 0..60 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 1.0).abs() < 1e-3);
    let el = pos_of(&sim, 1);
    let p = pos_of(&sim, 0);
    assert!((el[0] - 1.0).abs() < 0.01, "x pingpong return: {el:?}");
    assert!((p[0] - 1.5).abs() < 0.03, "x return player: {p:?}");

    // Z loop with phase 0.5: offset starts at 1.0, +Z to 1.5, wraps back (displacement -1.0) at t=1.
    let sc_z = make("z", 2.0, 1.0, "loop", 0.5);
    assert!(sc_z.validate().is_empty(), "{:?}", sc_z.validate());
    let mut sim = sc_z.build().unwrap();
    for _ in 0..30 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 1.5).abs() < 1e-3, "z loop offset: {:?}", sim.elevator_offset(1));
    let el = pos_of(&sim, 1);
    assert!((el[2] - 0.5).abs() < 0.01 && el[0].abs() < 0.01 && (el[1] + 5.9).abs() < 1e-3, "z platform: {el:?}");
    let p = pos_of(&sim, 0);
    assert!((p[2] - 0.9).abs() < 0.03 && (p[0] - 0.5).abs() < 0.03 && (p[1] + 5.54).abs() < 0.05, "z player carried: {p:?}");
    assert!(sim.is_supported(0), "player supported on z platform");
    let crate_p = pos_of(&sim, 2);
    assert!((crate_p[2] - 0.2).abs() < 0.04 && (crate_p[0] + 0.4).abs() < 0.04, "z crate carried: {crate_p:?}");
    let floor_crate = pos_of(&sim, 3);
    assert!(floor_crate[2] + 2.5 < 0.02 && floor_crate[0].abs() < 0.02, "off-platform crate stays in z: {floor_crate:?}");
    for _ in 0..30 { sim.step(); }
    assert!(sim.elevator_offset(1).unwrap().abs() < 1e-3, "z loop wrap offset: {:?}", sim.elevator_offset(1));
    let el = pos_of(&sim, 1);
    assert!((el[2] + 1.0).abs() < 0.01, "z loop wrap platform: {el:?}");
    let p = pos_of(&sim, 0);
    assert!((p[2] + 0.6).abs() < 0.03 && (p[0] - 0.5).abs() < 0.03, "z loop wrap player carried: {p:?}");

    // X pingpong with phase 0.25: starts at offset 1.0, +X then back to base at t=2.
    let sc_phase = make("x", 2.0, 1.0, "pingpong", 0.25);
    let mut sim = sc_phase.build().unwrap();
    for _ in 0..30 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 1.5).abs() < 1e-3, "phase offset: {:?}", sim.elevator_offset(1));
    assert!((pos_of(&sim, 1)[0] - 0.5).abs() < 0.01, "phase platform: {:?}", pos_of(&sim, 1));
    assert!((pos_of(&sim, 0)[0] - 1.0).abs() < 0.03, "phase player: {:?}", pos_of(&sim, 0));
    for _ in 0..30 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 2.0).abs() < 1e-3);
    assert!((pos_of(&sim, 1)[0] - 1.0).abs() < 0.01, "phase peak platform: {:?}", pos_of(&sim, 1));
    for _ in 0..60 { sim.step(); }
    assert!((sim.elevator_offset(1).unwrap() - 1.0).abs() < 1e-3);
    assert!(pos_of(&sim, 1)[0].abs() < 0.01, "phase return platform: {:?}", pos_of(&sim, 1));
    assert!((pos_of(&sim, 0)[0] - 0.5).abs() < 0.03, "phase return player: {:?}", pos_of(&sim, 0));
}

#[test]
fn mechanics_conveyor_carries_player_and_button_pressed_by_player() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/mechanics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    // Move the player onto the conveyor belt top (x=2.5, z=-3.8, top y=-5.72).
    let mut moved = sc.clone();
    moved.entities[0].position = [2.5, -5.48, -3.8];
    moved.entities[0].velocity = Some([0.0, 0.0, 0.0]);
    assert!(moved.validate().is_empty(), "{:?}", moved.validate());
    let mut sim = moved.build().unwrap();
    for _ in 0..120 { sim.step(); }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[2] > -2.8, "conveyor carried player +Z: {:?}", p.position);

    // Player standing on the button cap opens the door too.
    let mut on_button = sc.clone();
    on_button.entities[0].position = [-1.5, -5.65, -2.2];
    on_button.entities[0].velocity = Some([0.0, 0.0, 0.0]);
    assert!(on_button.validate().is_empty(), "{:?}", on_button.validate());
    let mut sim = on_button.build().unwrap();
    for _ in 0..30 { sim.step(); }
    assert!(sim.door_progress(8).unwrap() > 0.9, "player on button opens door: {}", sim.door_progress(8).unwrap());
}

#[test]
fn mechanics_arc_wall_bridge_and_wall_block_scripted() {
    use engine_core::{EntityAction};
    // Curved arc wall blocks capsule from inside and box from outside.
    let arc_sc = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.3, min = 0.08, max = 0.5 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.2, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.45, min = 0.0, max = 1.0 }} }}
[kinds.arc]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.5, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [2.0, -5.76, 3.5]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "crate"
position = [4.5, -5.7, 3.5]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.3 }}
[[entities]]
kind = "arc"
position = [2.5, -5.5, 3.5]
collider_arc = {{ radius = 1.0, thickness = 0.25, height = 1.0, start_angle = 0.0, arc_deg = 90.0 }}
"#, player = mechanics_player_kind());
    let asc = Scenario::from_toml_str(&arc_sc).unwrap();
    assert!(asc.validate().is_empty(), "{:?}", asc.validate());
    let mut sim = asc.build().unwrap();
    for _ in 0..80 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [1.5, 0.0, 0.0] }).unwrap();
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 1, velocity: [-1.5, 0.0, 0.0] }).unwrap();
        sim.step();
    }
    let v = sim.view();
    let p = v.iter().find(|p| p.id == 0).unwrap();
    let c = v.iter().find(|p| p.id == 1).unwrap();
    assert!(p.position[0] <= 3.16, "capsule blocked by inner arc wall: {:?}", p.position);
    assert!(p.position[0] >= 3.0, "capsule stayed near wall: {:?}", p.position);
    assert!(c.position[0] >= 3.85, "box blocked by outer arc wall: {:?}", c.position);
    assert!(c.position[0] < 4.45, "box stayed near wall: {:?}", c.position);

    // Simple wall blocks a player walking +Z; bridge supports a dropped crate above the floor.
    let wall_sc = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.3, min = 0.08, max = 0.5 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.2, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.45, min = 0.0, max = 1.0 }} }}
[kinds.wall]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.5, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[kinds.bridge]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.1, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [0.0, -5.76, 0.0]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "wall"
position = [0.0, -5.5, 1.0]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 0.5, 0.125] }}]
[[entities]]
kind = "bridge"
position = [0.0, -5.85, 4.0]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [1.5, 0.15, 0.4] }}]
[[entities]]
kind = "crate"
position = [0.0, -5.0, 4.0]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.3 }}
"#, player = mechanics_player_kind());
    let wsc = Scenario::from_toml_str(&wall_sc).unwrap();
    assert!(wsc.validate().is_empty(), "{:?}", wsc.validate());
    let mut sim = wsc.build().unwrap();
    for _ in 0..80 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, 1.5] }).unwrap();
        sim.step();
    }
    let v = sim.view();
    let p = v.iter().find(|p| p.id == 0).unwrap();
    let c = v.iter().find(|p| p.id == 3).unwrap();
    assert!(p.position[2] <= 0.64, "wall blocks player: {:?}", p.position);
    assert!((c.position[1] - (-5.4)).abs() < 0.03, "bridge supports dropped crate: {:?}", c.position);
}

#[test]
fn interact_door_toggles_open_shut_and_blocks_while_closed() {
    use engine_core::EntityAction;
    let sc = format!(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 6.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
{player}
[kinds.door]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.5, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [0.0, -5.76, 0.0]
velocity = [0.0, 0.0, 0.0]
params = {{ size = 0.24 }}
[[entities]]
kind = "door"
name = "gate"
position = [0.0, -5.2, 1.5]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [0.5, 0.8, 0.06] }}]
door = {{ open = "swing", interact = true }}
"#, player = mechanics_player_kind());
    let dsc = Scenario::from_toml_str(&sc).unwrap();
    assert!(dsc.validate().is_empty(), "{:?}", dsc.validate());
    let walk = |sim: &mut Simulation, vz: f32| {
        for _ in 0..80 {
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, vz] }).unwrap();
            sim.step();
        }
        sim.view().into_iter().find(|p| p.id == 0).unwrap().position
    };

    // Closed interact door blocks the player before any toggle.
    let mut sim = dsc.build().unwrap();
    assert!(sim.is_interact_door(1));
    assert_eq!(sim.interact_door_ids(), vec![1]);
    assert_eq!(sim.interact_door_target(1), Some(false));
    assert_eq!(sim.door_progress(1), Some(0.0));
    let blocked = walk(&mut sim, 1.5);
    assert!(blocked[2] < 1.25, "closed door blocks player: {:?}", blocked);

    // Non-interactive door kinds reject toggles; non-door entities too.
    let plain = Scenario::from_toml_str(&sc.replace("interact = true", "interact = false")).unwrap();
    let mut plain_sim = plain.build().unwrap();
    assert!(!plain_sim.is_interact_door(1));
    assert_eq!(plain_sim.toggle_interact_door(1), None);
    assert_eq!(plain_sim.interact_door_target(1), None);
    assert_eq!(sim.toggle_interact_door(0), None);
    assert_eq!(sim.toggle_interact_door(99), None);

    // Toggle open: target flips, hash changes immediately, progress animates to 1.
    let mut sim = dsc.build().unwrap();
    let h0 = sim.state_hash();
    assert_eq!(sim.toggle_interact_door(1), Some(true));
    assert_eq!(sim.interact_door_target(1), Some(true));
    sim.step();
    let h_animating = sim.state_hash();
    assert_ne!(h_animating, h0, "hash includes door open progress");
    for _ in 0..15 { sim.step(); }
    assert!(sim.door_progress(1).unwrap() > 0.9, "progress: {:?}", sim.door_progress(1));
    let h_open = sim.state_hash();
    assert_ne!(h_open, h_animating, "hash changes as door opens");
    let passed = walk(&mut sim, 1.5);
    assert!(passed[2] > 1.8, "player walks through open interact door: {:?}", passed);

    // Toggle shut: target flips back, progress animates to 0, collision returns.
    assert_eq!(sim.toggle_interact_door(1), Some(false));
    assert_eq!(sim.interact_door_target(1), Some(false));
    for _ in 0..20 { sim.step(); }
    assert!(sim.door_progress(1).unwrap() < 0.01, "progress: {:?}", sim.door_progress(1));
    let back = walk(&mut sim, -1.5);
    assert!(back[2] > 1.6, "toggled-shut door blocks player from behind: {:?}", back);
}

// --- Named debug/teleport locations -----------------------------------------

#[test]
fn location_parse_validate_schema_and_round_trip() {
    use engine_core::scenario::{LocationDef, MAX_LOCATION_NAME_LEN, MAX_LOCATIONS};
    let src = r#"
seed = 1
half_extent = 2.0
[[entities]]
kind = "particle"
position = [0.0, 0.0, 0.0]
[[locations]]
name = "Lobby"
position = [0.5, 0.0, -1.0]
yaw = 90.0
[[locations]]
name = "lobby"
position = [-2.0, 1.25, 2.0]
"#;
    let sc = Scenario::from_toml_str(src).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.locations().len(), 2);
    assert_eq!(
        sc.locations()[0],
        LocationDef { name: "Lobby".into(), position: [0.5, 0.0, -1.0], yaw: Some(90.0) }
    );
    assert_eq!(
        sc.locations()[1],
        LocationDef { name: "lobby".into(), position: [-2.0, 1.25, 2.0], yaw: None },
        "case-different names are unique; omitted yaw is None"
    );
    assert_eq!(sc.locations, sc.locations().to_vec());

    // TOML round-trip preserves names/positions/yaw; omitted yaw stays omitted.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("[[locations]]"), "{text}");
    assert!(text.contains("name = \"Lobby\""), "{text}");
    assert_eq!(text.matches("yaw =").count(), 1, "only Some(yaw) serialized:\n{text}");
    let back = Scenario::from_toml_str(&text).unwrap();
    assert_eq!(back, sc);
    let path = tmp_path("locations-roundtrip");
    sc.save(&path).unwrap();
    assert_eq!(Scenario::load(&path).unwrap(), sc);
    let _ = std::fs::remove_file(&path);
    let plain = Scenario::from_toml_str(
        "seed = 1\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    assert!(!plain.to_toml_string().unwrap().contains("[[locations]]"));

    // Validation errors carry locations[i] field paths.
    let bad = Scenario::from_toml_str(
        r#"
seed = 1
half_extent = 2.0
[[locations]]
name = "  "
position = [0.0, 0.0, 0.0]
[[locations]]
name = "Dup"
position = [2.01, 0.0, 0.0]
yaw = inf
[[locations]]
name = "Dup"
position = [0.0, nan, 0.0]
yaw = -inf
[[locations]]
name = "Far"
position = [0.0, 0.0, -5.0]
"#,
    )
    .unwrap();
    let issues = bad.validate();
    let paths: Vec<&str> = issues.iter().map(|e| e.path.as_str()).collect();
    for want in [
        "locations[0].name",
        "locations[1].position[0]",
        "locations[1].yaw",
        "locations[2].name",
        "locations[2].position[1]",
        "locations[2].yaw",
        "locations[3].position[2]",
    ] {
        assert!(paths.contains(&want), "missing {want} in {issues:?}");
    }
    assert!(
        issues.iter().any(|e| e.path == "locations[2].name" && e.message.contains("duplicate location name")),
        "{issues:?}"
    );
    assert!(bad.build().is_err());

    // Invalid names (empty, untrimmed, too long, control chars) are rejected.
    for bad_name in [
        "".to_string(),
        " lead".to_string(),
        "trail ".to_string(),
        format!("x{}", "a".repeat(MAX_LOCATION_NAME_LEN)),
        "a\tb".to_string(),
    ] {
        let parsed = Scenario::from_toml_str(&format!(
            "[[locations]]\nname = \"{}\"\nposition = [0.0, 0.0, 0.0]\n",
            bad_name.replace('\t', "\\t")
        ))
        .unwrap();
        let issues = parsed.validate();
        assert!(
            issues.iter().any(|e| e.path == "locations[0].name"),
            "name {bad_name:?}: {issues:?}"
        );
    }

    // Too many locations reports the locations path.
    let mut many = Scenario::default();
    for i in 0..=MAX_LOCATIONS {
        many.locations.push(LocationDef {
            name: format!("spot{i}"),
            position: [0.0, 0.0, 0.0],
            yaw: None,
        });
    }
    let issues = many.validate();
    assert!(
        issues.iter().any(|e| e.path == "locations" && e.message.contains("too many locations")),
        "{issues:?}"
    );

    // Schema documents location fields, limits and semantics.
    let s = scenario::schema();
    for needle in [
        "[[locations]]",
        "name     string required",
        "position [f32; 3] required",
        "yaw      f32 optional",
        "metadata only",
        "not in state hashes",
        "extends: base locations followed by child locations",
        "duplicate names across merged locations",
    ] {
        assert!(s.contains(needle), "schema missing '{needle}':\n{s}");
    }
}

#[test]
fn location_extends_merge_round_trip_and_hash_neutrality() {
    use engine_core::LocationDef;
    let base = r#"
seed = 23
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
substeps = 4
[[entities]]
kind = "ball"
position = [-0.4, 1.0, 0.0]
velocity = [0.5, 0.0, 0.1]
params = { size = 0.08 }
[[entities]]
kind = "obstacle"
position = [0.2, 0.4, 0.0]
params = { size = 0.2 }
[[locations]]
name = "Base Spot"
position = [0.0, 0.0, 0.0]
yaw = 45.0
"#;
    let base_path = write_tmp("locbase", base);
    let child = format!(
        "extends = \"{}\"\n[[entities]]\nkind = \"ball\"\nposition = [0.8, 1.0, 0.0]\nvelocity = [-0.3, 0.0, 0.0]\nparams = {{ size = 0.06 }}\n[[locations]]\nname = \"Child Spot\"\nposition = [1.0, -1.0, 0.5]\n",
        tmp_name("locbase")
    );
    let child_path = write_tmp("locchild", &child);
    let sc = Scenario::load(&child_path).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    assert_eq!(sc.locations().len(), 2, "base + child locations appended");
    assert_eq!(
        sc.locations()[0],
        LocationDef { name: "Base Spot".into(), position: [0.0, 0.0, 0.0], yaw: Some(45.0) }
    );
    assert_eq!(
        sc.locations()[1],
        LocationDef { name: "Child Spot".into(), position: [1.0, -1.0, 0.5], yaw: None }
    );

    // Saving the variant keeps the small extends delta with only the child location.
    let text = sc.to_toml_string().unwrap();
    assert!(text.contains("extends ="), "{text}");
    assert!(text.contains("Child Spot"), "{text}");
    assert!(!text.contains("Base Spot"), "base location stays in base file:\n{text}");
    sc.save(&child_path).unwrap();
    let reloaded = Scenario::load(&child_path).unwrap();
    assert_eq!(reloaded, sc);

    // Duplicate names across merged base+child are rejected at validation
    // (case-sensitive: exact duplicate only).
    let dup_child = format!(
        "extends = \"{}\"\n[[locations]]\nname = \"Base Spot\"\nposition = [0.0, 0.0, 0.0]\n",
        tmp_name("locbase")
    );
    let dup_path = write_tmp("locdup", &dup_child);
    let dup_sc = Scenario::load(&dup_path).unwrap();
    let issues = dup_sc.validate();
    assert!(
        issues.iter().any(|e| e.path == "locations[1].name"
            && e.message.contains("duplicate location name")),
        "{issues:?}"
    );
    assert!(dup_sc.build().is_err());

    // Locations are metadata only: adding/changing them does not affect
    // initial state hashes or stepping.
    let base_no_locs = base.replace(
        "[[locations]]\nname = \"Base Spot\"\nposition = [0.0, 0.0, 0.0]\nyaw = 45.0\n",
        "",
    );
    let mut a = Scenario::from_toml_str(&base_no_locs).unwrap().build().unwrap();
    let mut sc_l = Scenario::from_toml_str(&base_no_locs).unwrap();
    sc_l.locations.push(LocationDef {
        name: "Added".into(),
        position: [1.5, 0.5, -0.5],
        yaw: Some(-30.0),
    });
    assert!(sc_l.validate().is_empty(), "{:?}", sc_l.validate());
    let mut b = sc_l.build().unwrap();
    assert_eq!(a.state_hash(), b.state_hash(), "locations must not affect initial hash");
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.state_hash(), b.state_hash(), "locations must not affect simulation");
    }
    let _ = std::fs::remove_file(&child_path);
    let _ = std::fs::remove_file(&dup_path);
    let _ = std::fs::remove_file(&base_path);
}

#[test]
fn game_demo_bridge_decks_support_and_rails_and_underpass_block() {
    use engine_core::EntityAction;
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml");
    let base = Scenario::load(&path).unwrap();
    assert!(base.validate().is_empty(), "{:?}", base.validate());
    let player_def = base.entities[0].clone();
    let crate_def = base.entities.iter().find(|e| e.kind == "crate").unwrap().clone();
    let bridge_at = |kind: &str, z: f32| -> EntityDef {
        base.entities
            .iter()
            .find(|e| e.kind == kind && (e.position[2] - z).abs() < 1e-6)
            .unwrap_or_else(|| panic!("{kind} at z={z}"))
            .clone()
    };
    let player = |pos: [f32; 3]| -> EntityDef {
        let mut p = player_def.clone();
        p.position = pos;
        p.velocity = Some([0.0, 0.0, 0.0]);
        p
    };
    let mut small_crate = crate_def.clone();
    small_crate.params.insert("size".to_string(), 0.15);
    let iso = |static_def: EntityDef, entities: Vec<EntityDef>| -> Scenario {
        let mut sc = base.clone();
        sc.entities = entities;
        sc.entities.push(static_def);
        sc.spawn_rules.clear();
        sc.asserts.clear();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        sc
    };
    let y_of = |sim: &engine_core::Simulation, id: u32| {
        sim.view().into_iter().find(|p| p.id == id).unwrap()
    };

    // bridge_high at (-8,-15.2,-8): deck top world -14.8 (floor+1.2).
    let high = bridge_at("bridge_high", -8.0);
    let mut sc = iso(high.clone(), vec![player([-8.0, -14.56, -8.0])]);
    let mut sim = sc.build().unwrap();
    for _ in 0..30 { sim.step(); }
    let p = y_of(&sim, 0);
    assert!((p.position[1] - (-14.56)).abs() < 0.03, "player rests on high deck: {:?}", p.position);
    assert!(sim.is_supported(0), "player supported on high deck");
    // Crate on the high deck rests at deck top + its size.
    let mut c = small_crate.clone();
    c.position = [-8.0, -14.65, -8.0];
    c.velocity = Some([0.0, 0.0, 0.0]);
    sc = iso(high.clone(), vec![player([-8.0, -12.0, -12.0]), c]);
    let mut sim = sc.build().unwrap();
    for _ in 0..40 { sim.step(); }
    let cp = y_of(&sim, 1);
    assert!((cp.position[1] - (-14.65)).abs() < 0.04, "crate rests on high deck: {:?}", cp.position);
    // Side rail (+Z inner face at z=-7.7) blocks walking off the high deck.
    sc = iso(high.clone(), vec![player([-8.0, -14.56, -8.0])]);
    let mut sim = sc.build().unwrap();
    for _ in 0..40 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, 2.0] }).unwrap();
        sim.step();
    }
    let p = y_of(&sim, 0);
    assert!((p.position[2] - (-7.94)).abs() < 0.06, "high deck side rail blocks at -7.94: {:?}", p.position);
    assert!(p.position[2] < -7.8, "did not cross rail: {:?}", p.position);
    // Under-deck block prevents walking through below the high bridge.
    sc = iso(high.clone(), vec![player([-8.0, -15.76, -9.2])]);
    let mut sim = sc.build().unwrap();
    for _ in 0..80 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, 2.0] }).unwrap();
        sim.step();
    }
    let p = y_of(&sim, 0);
    assert!((p.position[2] - (-8.64)).abs() < 0.06, "high bridge under-deck block stops at -8.64: {:?}", p.position);
    assert!(p.position[2] < -8.55, "did not pass under high bridge: {:?}", p.position);

    // old bridge at (-8,-15.85,-12.5): deck top world -15.85 (floor+0.15).
    let low = bridge_at("bridge", -12.5);
    let mut sc = iso(low.clone(), vec![player([-8.0, -15.61, -12.5])]);
    let mut sim = sc.build().unwrap();
    for _ in 0..30 { sim.step(); }
    let p = y_of(&sim, 0);
    assert!((p.position[1] - (-15.61)).abs() < 0.03, "player rests on low deck: {:?}", p.position);
    assert!(sim.is_supported(0), "player supported on low deck");
    let mut c = small_crate.clone();
    c.position = [-8.0, -15.70, -12.5];
    c.velocity = Some([0.0, 0.0, 0.0]);
    sc = iso(low.clone(), vec![player([-8.0, -12.0, -12.0]), c]);
    let mut sim = sc.build().unwrap();
    for _ in 0..40 { sim.step(); }
    let cp = y_of(&sim, 1);
    assert!((cp.position[1] - (-15.70)).abs() < 0.04, "crate rests on low deck: {:?}", cp.position);
    // Low bridge rail (+Z inner face at z=-12.2): a box crate rides on the deck
    // and is blocked by the 0.15 m rail at z=-12.35 (the player sphere radius
    // 0.24 can roll over a 0.15 m curb, same as a stair step).
    let mut rail_crate = small_crate.clone();
    rail_crate.position = [-8.0, -15.70, -12.5];
    rail_crate.velocity = Some([0.0, 0.0, 0.0]);
    sc = iso(low.clone(), vec![player([-8.0, -12.0, -12.0]), rail_crate]);
    let mut sim = sc.build().unwrap();
    for _ in 0..40 {
        sim.apply_entity_action(EntityAction::SetVelocity { entity: 1, velocity: [0.0, 0.0, 2.0] }).unwrap();
        sim.step();
    }
    let cp = y_of(&sim, 1);
    assert!((cp.position[2] - (-12.35)).abs() < 0.08, "low bridge rail blocks crate at -12.35: {:?}", cp.position);
    assert!(cp.position[2] < -12.28, "crate did not cross low rail: {:?}", cp.position);
    // Deterministic replay.
    let run = || {
        let sc = iso(low.clone(), vec![player([-8.0, -15.61, -12.5])]);
        let mut sim = sc.build().unwrap();
        for _ in 0..50 { sim.step(); }
        (sim.state_hash(), sim.view())
    };
    assert_eq!(run(), run(), "bridge support deterministic");
}

#[test]
fn game_demo_moving_platform_x_and_sealed_room_doors() {
    use engine_core::EntityAction;
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml");
    let base = Scenario::load(&path).unwrap();
    assert!(base.validate().is_empty(), "{:?}", base.validate());
    // 122 explicit entities + 3 spawned crates = 125; 12 asserts.
    assert_eq!(base.entities.len(), 122);
    assert_eq!(base.asserts.len(), 12);
    let fillers: Vec<_> = base.entities.iter().filter(|e| e.kind == "wall_tall_1m").collect();
    assert_eq!(fillers.len(), 3, "one 1 m filler per sealed doorway");
    for f in &fillers {
        assert_eq!(f.position[1], -15.0);
        assert_eq!(f.collider_boxes.len(), 1);
        assert_eq!(f.collider_boxes[0].half_extents, [0.5, 1.0, 0.125]);
    }
    // Moving platform 21: X pingpong 11 -> 13 (tick 60 x=12, tick 120 x=13), y/z fixed.
    let mp = base.entities.iter().position(|e| e.kind == "moving_platform").unwrap();
    assert_eq!(mp, 21);
    let elev = base.entities[mp].elevator.expect("moving_platform elevator");
    assert_eq!(elev.axis, engine_core::scenario::Axis::X);
    assert_eq!((elev.range, elev.speed, elev.phase), (2.0, 1.0, 0.0));
    assert_eq!(base.entities[mp].collider_boxes[0].center, [0.0, -0.02, 0.0]);
    assert_eq!(base.entities[mp].collider_boxes[0].half_extents, [0.6, 0.08, 0.6]);
    let mut sc = base.clone();
    sc.spawn_rules.clear();
    sc.asserts.clear();
    let mut sim = sc.build().unwrap();
    for _ in 0..60 { sim.step(); }
    let p = sim.view().into_iter().find(|p| p.id == mp as u32).unwrap();
    assert!((p.position[0] - 12.0).abs() < 0.02, "platform tick 60: {:?}", p.position);
    assert!((p.position[1] + 15.9).abs() < 1e-4 && (p.position[2] - 5.0).abs() < 1e-4, "platform y/z: {:?}", p.position);
    assert!((sim.elevator_offset(mp as u32).unwrap() - 1.0).abs() < 1e-3);
    for _ in 0..60 { sim.step(); }
    let p = sim.view().into_iter().find(|p| p.id == mp as u32).unwrap();
    assert!((p.position[0] - 13.0).abs() < 0.02, "platform tick 120: {:?}", p.position);
    assert!((sim.elevator_offset(mp as u32).unwrap() - 2.0).abs() < 1e-3);

    // Sealed 2 m room doorways: 1 m filler + 1 m E-interactive door; closed blocks
    // the player, toggled open lets it leave the room.
    let doors = [
        ("room_door", [-6.5f32, -15.6, 2.7], -2.0f32, 1.0f32),
        ("physics_door", [7.5, -15.6, 2.7], -2.0, 1.0),
        ("mechanics_door", [-7.5, -15.6, -2.7], 2.0, -1.0),
    ];
    for (name, start, vz, inside_sign) in doors {
        let door = base
            .entities
            .iter()
            .position(|e| e.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("door {name}"));
        assert!(base.entities[door].door.is_some_and(|d| d.interact), "{name} interactive");
        assert_eq!(
            base.entities[door].position,
            [start[0], -15.2, 2.0 * inside_sign]
        );
        let mut sc = base.clone();
        sc.entities[0].position = start;
        sc.entities[0].velocity = Some([0.0, 0.0, 0.0]);
        sc.spawn_rules.clear();
        sc.asserts.clear();
        let mut sim = sc.build().unwrap();
        for _ in 0..60 {
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, vz] }).unwrap();
            sim.step();
        }
        let closed_z = sim.view().into_iter().find(|p| p.id == 0).unwrap().position[2];
        assert!((closed_z * inside_sign - 2.3).abs() < 0.05, "{name} closed blocks at z={closed_z}");
        assert_eq!(sim.toggle_interact_door(door as u32), Some(true), "{name} opens");
        for _ in 0..80 {
            sim.apply_entity_action(EntityAction::SetVelocity { entity: 0, velocity: [0.0, 0.0, vz] }).unwrap();
            sim.step();
        }
        let open_z = sim.view().into_iter().find(|p| p.id == 0).unwrap().position[2];
        assert!(open_z * inside_sign < 1.5, "{name} passes after E-open: z={open_z}");
    }
}

#[test]
fn game_demo_walls_all_block_from_both_sides() {
    use engine_core::{ContactEvent, EntityAction};
    // Audit every wall collider in the real 125-entity demo: isolate the player
    // with one wall, drive it into each of the two opposite horizontal faces
    // (thin axis for box walls; radial outside/inside for the curved arc), and
    // require it to stop outside the wall volume after actually approaching.
    let demo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml");
    let base = Scenario::load(&demo).unwrap();
    assert!(base.validate().is_empty(), "{:?}", base.validate());
    let player_def = base.entities[0].clone();
    assert_eq!(player_def.kind, "player");
    let mut tested = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for wall_idx in 0..base.entities.len() {
        let ent = &base.entities[wall_idx];
        if ent.kind != "wall_tall" && ent.kind != "wall_tall_1m" && ent.kind != "wall_curved" {
            continue;
        }
        // Isolated player + this wall only (no props, doors, spawned crates).
        let mut sc = base.clone();
        let player = player_def.clone();
        let wall = ent.clone();
        sc.entities = vec![player, wall.clone()];
        sc.spawn_rules.clear();
        sc.asserts.clear();
        assert!(sc.validate().is_empty(), "wall {wall_idx}: {:?}", sc.validate());
        let pos = wall.position;
        // One approach: dir is the unit direction the player travels.
        let run_approach = |normal: [f32; 2], start_dist: f32, dir: [f32; 2]| -> (f32, f32, bool) {
            let mut cs = sc.clone();
            cs.entities[0].position = [
                pos[0] + normal[0] * start_dist,
                -15.76,
                pos[2] + normal[1] * start_dist,
            ];
            let mut sim = cs.build().unwrap();
            let mut touched = false;
            for _ in 0..100 {
                sim.apply_entity_action(EntityAction::SetVelocity {
                    entity: 0,
                    velocity: [dir[0] * 3.0, 0.0, dir[1] * 3.0],
                })
                .unwrap();
                sim.step();
                touched |= sim
                    .events()
                    .iter()
                    .any(|e| matches!(e, ContactEvent::StaticObstacle { entity: 0, obstacle: 1, .. }));
            }
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            let rx = p.position[0] - pos[0];
            let rz = p.position[2] - pos[2];
            // Signed distance along the approach normal; start = -start_dist.
            let along = rx * normal[0] + rz * normal[1];
            let mut witness = (along, (rx * rx + rz * rz).sqrt(), touched);
            if wall.kind == "wall_curved" {
                let r = (rx * rx + rz * rz).sqrt();
                witness.1 = r;
            }
            witness
        };
        if wall.kind == "wall_tall" || wall.kind == "wall_tall_1m" {
            let b = &wall.collider_boxes[0];
            let hx = b.half_extents[0];
            let hz = b.half_extents[2];
            let (normal, half_tested) = if hz <= hx {
                ([0.0f32, 1.0], hz)
            } else {
                ([1.0f32, 0.0], hx)
            };
            let start_dist = half_tested + 0.9;
            // If the wall sits flush against the world boundary on its thin
            // axis (e.g. front-row walls at z=-14.0), approach the opposite
            // pair of sides along the long axis instead.
            let world_ok = |axis: usize, d: f32, start: f32| {
                let limit = 16.0 - 0.24 - 0.01;
                (pos[axis] + d * start).abs() <= limit
                    && (pos[axis] - d * start).abs() <= limit
            };
            let (normal, half_tested, start_dist) = if world_ok(0, normal[0], start_dist)
                && world_ok(2, normal[1], start_dist)
            {
                (normal, half_tested, start_dist)
            } else {
                let (long_normal, long_half) = if normal[0] == 0.0 {
                    ([1.0f32, 0.0], hx)
                } else {
                    ([0.0f32, 1.0], hz)
                };
                (long_normal, long_half, long_half + 0.9)
            };
            tested += 1;
            for sgn in [-1.0f32, 1.0] {
                let n = [normal[0] * sgn, normal[1] * sgn];
                let d = [-n[0], -n[1]];
                let (along, _r, touched) = run_approach(n, start_dist, d);
                // Blocked: body center stays outside the wall's near face (never
                // penetrates past the face plane); approached: moved at least 0.3.
                let blocked = along >= half_tested - 0.02;
                let approached = along <= start_dist - 0.3;
                if !(blocked && approached) {
                    failures.push(format!(
                        "wall {wall_idx} {} at {pos:?} normal {:?} along={along:.3} half={half_tested} touched={touched}",
                        wall.kind, n
                    ));
                }
            }
        } else {
            let arc = wall.collider_arc.unwrap();
            let mid_ang = (arc.start_angle + arc.arc_deg * 0.5).to_radians();
            let u = [mid_ang.cos(), mid_ang.sin()];
            let half_t = arc.thickness * 0.5;
            let r_in = arc.radius - half_t;
            let r_out = arc.radius + half_t;
            tested += 1;
            // Outside face: approach radially inward from r_out + 0.9.
            let (along_out, r_out_final, touched_out) = run_approach(u, r_out + 0.9, [-u[0], -u[1]]);
            let blocked_out = r_out_final >= r_out - 0.02;
            let approached_out = along_out <= (r_out + 0.9 - 0.3);
            if !(blocked_out && approached_out) {
                failures.push(format!(
                    "arc wall {wall_idx} outer face: final r={r_out_final:.3} r_out={r_out} along={along_out:.3} touched={touched_out}"
                ));
            }
            // Inside face: approach radially outward from r_in - 0.55 (start at r=0.325).
            let start_in = (r_in - 0.55).max(0.05);
            let (along_in, r_in_final, touched_in) = run_approach(u, start_in, u);
            let blocked_in = r_in_final <= r_in + 0.02;
            let approached_in = along_in >= start_in + 0.3;
            if !(blocked_in && approached_in) {
                failures.push(format!(
                    "arc wall {wall_idx} inner face: final r={r_in_final:.3} r_in={r_in} along={along_in:.3} touched={touched_in}"
                ));
            }
        }
    }
    assert_eq!(tested, 77, "73 wall_tall + 3 wall_tall_1m + 1 wall_curved audited");
    assert!(failures.is_empty(), "non-blocking walls:\n{}", failures.join("\n"));
}

#[test]
fn surface_velocity_at_reports_conveyor_belt_and_zero_off_surface() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/mechanics_demo.toml");
    let sc = Scenario::load(&path).unwrap();
    let sim = sc.build().unwrap();
    let close = |a: [f32; 3], b: [f32; 3]| {
        (a[0] - b[0]).abs() < 1.0e-5
            && (a[1] - b[1]).abs() < 1.0e-5
            && (a[2] - b[2]).abs() < 1.0e-5
    };
    // Crate id 6 starts resting on the +Z speed-1.5 belt.
    assert!(close(sim.surface_velocity_at(6), [0.0, 0.0, 1.5]), "{:?}", sim.surface_velocity_at(6));
    // Off-belt static entity and unknown id: zero.
    assert_eq!(sim.surface_velocity_at(1), [0.0; 3]);
    assert_eq!(sim.surface_velocity_at(999), [0.0; 3]);

    // Player (id 0) moved onto the belt top reports the surface and is carried.
    let mut moved = sc.clone();
    moved.entities[0].position = [2.5, -5.48, -3.8];
    moved.entities[0].velocity = Some([0.0, 0.0, 0.0]);
    assert!(moved.validate().is_empty(), "{:?}", moved.validate());
    let mut sim2 = moved.build().unwrap();
    assert!(close(sim2.surface_velocity_at(0), [0.0, 0.0, 1.5]), "{:?}", sim2.surface_velocity_at(0));
    let before = sim2.view().into_iter().find(|p| p.id == 0).unwrap().position[2];
    for _ in 0..10 {
        sim2.step();
    }
    let after = sim2.view().into_iter().find(|p| p.id == 0).unwrap().position[2];
    assert!(after > before + 0.15, "player carried +Z on belt: before={before} after={after}");
    assert!(close(sim2.surface_velocity_at(0), [0.0, 0.0, 1.5]), "still on belt: {:?}", sim2.surface_velocity_at(0));

    // Deterministic: identically configured simulations report identical values.
    let mut a = moved.build().unwrap();
    let mut b = moved.build().unwrap();
    for _ in 0..10 {
        a.step();
        b.step();
    }
    assert_eq!(a.surface_velocity_at(0), b.surface_velocity_at(0));
    assert_eq!(a.state_hash(), b.state_hash());
}
