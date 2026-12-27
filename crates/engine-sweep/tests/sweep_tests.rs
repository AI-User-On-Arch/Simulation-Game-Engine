use std::path::{Path, PathBuf};

use engine_data::RunStore;
use engine_sweep::{
    Experiment, ExperimentStatus, SweepError, VariantOrigin, load_experiment_manifest,
    run_experiment_file,
};

const BASE: &str = r#"
seed = 42
fixed_dt = 0.016666667
half_extent = 1.0

[[entities]]
kind = "particle"
position = [0.1, 0.1, 0.1]
velocity = [0.2, 0.0, 0.0]

[[spawn]]
kind = "particle"
count = 3
distribution = "uniform"
region = { type = "box", min = [-0.4, -0.4, -0.4], max = [0.4, 0.4, 0.4] }
"#;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode").join(format!(
        "engine-sweep-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

fn expect_err(res: Result<impl std::fmt::Debug, SweepError>) -> SweepError {
    match res {
        Ok(v) => panic!("expected error, got {v:?}"),
        Err(e) => e,
    }
}

#[test]
fn seed_sweep_produces_deterministic_runs_with_different_seeds() {
    let dir = scratch("seed-sweep");
    write(&dir.join("base.toml"), BASE);
    let exp_toml = r#"
id = "seed-sweep"
name = "Demo seed sweep"
base = "base.toml"
steps = 10
sample_every = 5
tags = ["demo", "seed"]
notes = "three seeds"

[sweep]
seed = [1, 2, 3]
"#;
    let exp_path = dir.join("experiment.toml");
    write(&exp_path, exp_toml);
    let store_a = dir.join("store-a");
    let store_b = dir.join("store-b");

    let summary = run_experiment_file(&exp_path, &store_a).unwrap();
    assert_eq!(summary.experiment_id, "seed-sweep");
    assert_eq!(summary.name, "Demo seed sweep");
    assert_eq!(summary.status, ExperimentStatus::Completed);
    assert_eq!(summary.variant_count, 3);
    assert_eq!(summary.run_ids.len(), 3);
    assert_eq!(summary.base_scenario_hash.len(), 16);
    assert!(summary.manifest_path.is_file());

    let m = &summary.manifest;
    assert_eq!(m.format_version, engine_sweep::EXPERIMENT_FORMAT_VERSION);
    assert_eq!(m.base_scenario, "base.toml");
    assert_eq!(m.steps, 10);
    assert_eq!(m.sample_every, 5);
    assert_eq!(m.notes, "three seeds");
    assert_eq!(m.variants.len(), 3);

    let mut seeds = Vec::new();
    let mut hashes = Vec::new();
    let mut run_ids = Vec::new();
    for (i, v) in m.variants.iter().enumerate() {
        assert_eq!(v.index, i);
        assert_eq!(v.name, format!("sweep-{i:04}"));
        assert_eq!(v.origin, VariantOrigin::Sweep);
        assert_eq!(v.overrides.seed, Some(i as u64 + 1));
        assert_eq!(v.seed, i as u64 + 1);
        assert_eq!(v.run_id, summary.run_ids[i]);
        assert_eq!(v.sample_count, 3, "step 0, 5, 10 recorded");
        assert_eq!(v.scenario_hash.len(), 16);
        assert_eq!(v.data_hash.len(), 16);
        assert_eq!(v.initial_state_hash.len(), 16);
        assert_eq!(v.final_state_hash.len(), 16);
        seeds.push(v.seed);
        hashes.push(v.final_state_hash.clone());
        run_ids.push(v.run_id.clone());
    }
    assert_eq!(seeds, vec![1, 2, 3]);
    // Different seeds => different runs/hashes.
    assert_ne!(hashes[0], hashes[1]);
    assert_ne!(hashes[1], hashes[2]);
    assert_ne!(hashes[0], hashes[2]);
    assert_ne!(run_ids[0], run_ids[1]);
    assert_eq!(m.run_ids, run_ids);

    // Each produced run is readable from the store and consistent with the manifest.
    let store = RunStore::new(&store_a);
    for v in &m.variants {
        let run = store.load_run(&v.run_id).expect("run loads and data hash verifies");
        assert_eq!(run.manifest.seed, v.seed);
        assert_eq!(run.manifest.steps, 10);
        assert_eq!(run.manifest.sample_every, 5);
        assert_eq!(run.manifest.sample_count, 3);
        assert_eq!(run.records.len(), 3);
        assert_eq!(run.manifest.data_hash, v.data_hash);
        assert_eq!(run.manifest.final_state_hash, v.final_state_hash);
        assert_eq!(run.manifest.source, engine_data::RunSource::Sweep);
        assert!(run.manifest.tags.contains(&"experiment=seed-sweep".to_string()));
        assert!(run.manifest.tags.contains(&format!("variant={}", v.name)));
        assert!(run.manifest.tags.contains(&"demo".to_string()));
    }

    // Manifest survives save + reload unchanged.
    let reloaded = load_experiment_manifest(&store_a, "seed-sweep").unwrap();
    assert_eq!(reloaded, *m);
    let text = m.to_toml_string().unwrap();
    let parsed = engine_sweep::ExperimentManifest::from_toml_str(&text).unwrap();
    assert_eq!(parsed, *m);

    // Deterministic across store roots and idempotent on rerun.
    let summary_b = run_experiment_file(&exp_path, &store_b).unwrap();
    assert_eq!(summary_b.manifest, summary.manifest);
    assert_eq!(summary_b.run_ids, summary.run_ids);
    let summary_again = run_experiment_file(&exp_path, &store_a).unwrap();
    assert_eq!(summary_again.manifest, summary.manifest);
    assert_eq!(
        load_experiment_manifest(&store_a, "seed-sweep").unwrap(),
        reloaded
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn named_variant_overrides_are_respected() {
    let dir = scratch("named-variant");
    write(&dir.join("base.toml"), BASE);
    let exp_toml = r#"
id = "named"
base = "base.toml"
steps = 4

[[variants]]
name = "fast"
seed = 7
fixed_dt = 0.01
half_extent = 2.0
params = { size = 0.08, speed = 1.0 }

[[variants]]
name = "baseline"
"#;
    let exp = Experiment::from_toml_str(exp_toml).unwrap();
    let expanded = exp.expand_variants().unwrap();
    assert_eq!(expanded.len(), 2);
    assert_eq!(expanded[0].name, "fast");
    assert_eq!(expanded[0].origin, VariantOrigin::Named);
    assert_eq!(expanded[0].overrides.seed, Some(7));
    assert_eq!(expanded[0].overrides.fixed_dt, Some(0.01));
    assert_eq!(expanded[0].overrides.half_extent, Some(2.0));
    assert_eq!(expanded[0].overrides.params.get("size"), Some(&0.08));
    assert_eq!(expanded[0].overrides.params.get("speed"), Some(&1.0));
    assert!(expanded[1].overrides.is_empty());

    // Override application on the base scenario produces the expected scenario values.
    let base_scenario = engine_core::Scenario::load(dir.join("base.toml")).unwrap();
    let fast = expanded[0].overrides.apply(&base_scenario).unwrap();
    assert_eq!(fast.seed, 7);
    assert!((fast.fixed_dt - 0.01).abs() < 1.0e-7);
    assert_eq!(fast.half_extent, 2.0);
    assert_eq!(fast.entities[0].params.get("size"), Some(&0.08));
    assert_eq!(fast.entities[0].params.get("speed"), Some(&1.0));
    assert_eq!(
        fast.spawn_rules[0].overrides.get("size"),
        Some(&engine_core::scenario::ParamRange::Fixed(0.08))
    );
    assert_eq!(
        fast.spawn_rules[0].overrides.get("speed"),
        Some(&engine_core::scenario::ParamRange::Fixed(1.0))
    );
    assert!(fast.validate().is_empty(), "{:?}", fast.validate());
    let view = fast.build().unwrap().view();
    assert_eq!(view.len(), 4);
    // Entity 0 has an explicit velocity, so its live speed stays 0.2; its size
    // param override applies. Spawned entities use the fixed speed=1.0 override.
    assert!((view[0].size - 0.08).abs() < 1.0e-6);
    assert!((view[0].speed - 0.2).abs() < 1.0e-6);
    for p in &view[1..] {
        assert!((p.size - 0.08).abs() < 1.0e-6, "size override: {p:?}");
        assert!((p.speed - 1.0).abs() < 1.0e-5, "speed override: {p:?}");
    }

    // Running records both variants with distinct manifests; baseline keeps base values.
    let store = dir.join("store");
    let path = dir.join("experiment.toml");
    write(&path, exp_toml);
    let summary = run_experiment_file(&path, &store).unwrap();
    assert_eq!(summary.variant_count, 2);
    let v0 = &summary.manifest.variants[0];
    let v1 = &summary.manifest.variants[1];
    assert_eq!(v0.name, "fast");
    assert_eq!(v0.seed, 7);
    assert_eq!(v0.origin, VariantOrigin::Named);
    assert_eq!(v0.overrides.params.get("size"), Some(&0.08));
    assert_eq!(v1.name, "baseline");
    assert_eq!(v1.seed, 42);
    assert!(v1.overrides.is_empty());
    assert_ne!(v0.scenario_hash, v1.scenario_hash);
    assert_ne!(v0.final_state_hash, v1.final_state_hash);
    assert_ne!(v0.run_id, v1.run_id);
    let rs = RunStore::new(&store);
    let fast_run = rs.load_run(&v0.run_id).unwrap();
    assert_eq!(fast_run.manifest.seed, 7);
    assert!((fast_run.manifest.fixed_dt - 0.01).abs() < 1.0e-7);
    let base_run = rs.load_run(&v1.run_id).unwrap();
    assert_eq!(base_run.manifest.seed, 42);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_matrix_expands_in_deterministic_cartesian_order() {
    let exp_toml = r#"
id = "matrix"
base = "base.toml"
steps = 2

[sweep]
seed = [1, 2]
fixed_dt = [0.02, 0.01]

[sweep.params]
speed = [0.5, 1.0]
"#;
    let exp = Experiment::from_toml_str(exp_toml).unwrap();
    let expanded = exp.expand_variants().unwrap();
    assert_eq!(expanded.len(), 8);
    // Order: seed outer, fixed_dt, then params (rightmost varies fastest).
    let expected = [
        (1, 0.02, 0.5),
        (1, 0.02, 1.0),
        (1, 0.01, 0.5),
        (1, 0.01, 1.0),
        (2, 0.02, 0.5),
        (2, 0.02, 1.0),
        (2, 0.01, 0.5),
        (2, 0.01, 1.0),
    ];
    for (i, (seed, dt, speed)) in expected.into_iter().enumerate() {
        let ev = &expanded[i];
        assert_eq!(ev.index, i);
        assert_eq!(ev.name, format!("sweep-{i:04}"));
        assert_eq!(ev.overrides.seed, Some(seed));
        assert_eq!(ev.overrides.fixed_dt, Some(dt));
        assert_eq!(ev.overrides.params.get("speed"), Some(&speed));
    }
    // Deterministic expansion on repeated calls.
    assert_eq!(exp.expand_variants().unwrap(), expanded);

    // Run a smaller matrix end-to-end and confirm manifest order mirrors expansion.
    let dir = scratch("matrix");
    write(&dir.join("base.toml"), BASE);
    let small_toml = r#"
id = "matrix-small"
base = "base.toml"
steps = 1

[sweep]
seed = [1, 2]

[sweep.params]
speed = [0.5, 1.0]
"#;
    let path = dir.join("experiment.toml");
    write(&path, small_toml);
    let summary = run_experiment_file(&path, &dir.join("store")).unwrap();
    assert_eq!(summary.variant_count, 4);
    let names: Vec<&str> = summary.manifest.variants.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, vec!["sweep-0000", "sweep-0001", "sweep-0002", "sweep-0003"]);
    assert_eq!(summary.manifest.variants[0].overrides.seed, Some(1));
    assert_eq!(summary.manifest.variants[0].overrides.params.get("speed"), Some(&0.5));
    assert_eq!(summary.manifest.variants[1].overrides.params.get("speed"), Some(&1.0));
    assert_eq!(summary.manifest.variants[2].overrides.seed, Some(2));
    assert_eq!(summary.manifest.variants[2].overrides.params.get("speed"), Some(&0.5));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalid_experiments_and_overrides_are_rejected_with_clear_errors() {
    // Unknown top-level key / bad TOML is rejected at parse time.
    let err = Experiment::from_toml_str("id = \"x\"\nbase = \"b.toml\"\nbogus = 1\n").unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");
    for (toml, expected_path, needle) in [
        ("base = \"b.toml\"\n", "id", "non-empty id"),
        ("id = \"x\"\n", "base", "base"),
        ("id = \"x\"\nbase = \"b.toml\"\nsample_every = 0\n", "sample_every", ">= 1"),
        (
            "id = \"../bad\"\nbase = \"b.toml\"\n",
            "id",
            "invalid experiment id",
        ),
        (
            "id = \"x\"\nbase = \"b.toml\"\n[[variants]]\nseed = 1\n",
            "variants[0].name",
            "non-empty name",
        ),
        (
            "id = \"x\"\nbase = \"b.toml\"\n[[variants]]\nname = \"a\"\n[[variants]]\nname = \"a\"\n",
            "variants[1].name",
            "duplicate variant name",
        ),
        (
            "id = \"x\"\nbase = \"b.toml\"\n[[variants]]\nname = \"a\"\nfixed_dt = -1.0\n",
            "variants[0].fixed_dt",
            "out of range",
        ),
        (
            "id = \"x\"\nbase = \"b.toml\"\n[sweep]\nfixed_dt = [0.0]\n",
            "sweep.fixed_dt[0]",
            "out of range",
        ),
        // Variant name collides with a generated sweep name.
        (
            "id = \"x\"\nbase = \"b.toml\"\n[sweep]\nseed = [1]\n[[variants]]\nname = \"sweep-0000\"\n",
            "variants[0].name",
            "duplicate variant name",
        ),
    ] {
        let exp = Experiment::from_toml_str(toml).unwrap();
        let err = expect_err(exp.expand_variants());
        assert_eq!(err.path, expected_path, "for toml:\n{toml}\nerr: {err}");
        assert!(err.message.contains(needle), "for toml:\n{toml}\nerr: {err}");
    }

    // No sweep axes and no variants => error, not an empty experiment.
    let empty = Experiment::from_toml_str("id = \"x\"\nbase = \"b.toml\"\n").unwrap();
    let err = expect_err(empty.expand_variants());
    assert_eq!(err.path, "variants");
    assert!(err.message.contains("no variants"), "{err}");

    // Dimension guard.
    let too_many = Experiment::from_toml_str("id = \"x\"\nbase = \"b.toml\"\n").unwrap();
    let mut huge = too_many.clone();
    huge.sweep.seed = (0..=engine_sweep::experiment::MAX_SWEEP_VARIANTS as u64).collect();
    let err = expect_err(huge.expand_variants());
    assert!(err.to_string().contains("1024"), "{err}");

    // Errors against a real base scenario: unknown param, out-of-range param, missing base.
    let dir = scratch("invalid");
    write(&dir.join("base.toml"), BASE);
    let store = dir.join("store");

    let exp_unknown = Experiment::from_toml_str(
        r#"
id = "unknown-param"
base = "base.toml"
[sweep.params]
bogus = [1.0]
"#,
    )
    .unwrap();
    let err = expect_err(exp_unknown.run(&dir, &store));
    assert!(err.path.contains("params.bogus"), "path: {err}");
    assert!(err.message.contains("unknown parameter"), "{err}");
    assert!(err.message.contains("size, speed"), "expected parameter list: {err}");

    let exp_range = Experiment::from_toml_str(
        r#"
id = "bad-range"
base = "base.toml"
[[variants]]
name = "too-big"
params = { size = 9.0 }
"#,
    )
    .unwrap();
    let err = expect_err(exp_range.run(&dir, &store));
    assert!(err.path.contains("params.size"), "path: {err}");
    assert!(err.message.contains("out of range"), "{err}");
    assert!(err.message.contains("size"), "{err}");

    let exp_missing = Experiment::from_toml_str(
        "id = \"missing\"\nbase = \"does-not-exist.toml\"\n[sweep]\nseed = [1]\n",
    )
    .unwrap();
    let err = expect_err(exp_missing.run(&dir, &store));
    assert_eq!(err.path, "base");
    assert!(err.to_string().contains("does-not-exist.toml"), "{err}");

    // Failed runs must not write an experiment manifest.
    assert!(!engine_sweep::experiment_manifest_path(&store, "unknown-param").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
