use std::path::PathBuf;

use engine_core::Scenario;
use engine_data::{
    EventRecord, RECORD_SCHEMA, Record,
    DATA_FILE, DatasetKind, DatasetManifest, MANIFEST_FILE, MemberRef, RecorderConfig, RunSource,
    RunStore, Splits, create_dataset, fnv1a64, hex64, latest_version, list_datasets,
    load_dataset, record_in_memory, record_scenario, select_records, export_dataset,
    save_dataset,
};

fn demo() -> Scenario {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/demo.toml");
    Scenario::load(path).expect("demo scenario loads")
}

fn temp_root(tag: &str) -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode").join(format!(
        "engine-data-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cfg(steps: u64, sample_every: u32) -> RecorderConfig {
    RecorderConfig {
        steps,
        sample_every,
        source: RunSource::Experiment,
        tags: vec!["suite=unit".to_string()],
        notes: "test run".to_string(),
        scenario_path: "scenarios/demo.toml".to_string(),
        ..Default::default()
    }
}

#[test]
fn recorder_is_deterministic_byte_for_byte() {
    let sc = demo();
    let (m1, r1, d1) = record_in_memory(&sc, &cfg(30, 5)).unwrap();
    let (m2, r2, d2) = record_in_memory(&sc, &cfg(30, 5)).unwrap();
    assert_eq!(d1, d2, "data.jsonl must be byte-identical");
    assert_eq!(m1, m2);
    assert_eq!(r1, r2);
    assert_eq!(m1.run_id, m2.run_id);
    assert_eq!(m1.data_hash, hex64(fnv1a64(d1.as_bytes())));
    // Samples at steps 0,5,10,15,20,25,30.
    let steps: Vec<u64> = r1.iter().map(|r| r.step).collect();
    assert_eq!(steps, vec![0, 5, 10, 15, 20, 25, 30]);
    assert_eq!(m1.sample_count, 7);
    assert_eq!(r1[0].entity_count, 256);
    assert_ne!(m1.initial_state_hash, m1.final_state_hash);

    // Different seed => different data and different run id.
    let mut other = sc.clone();
    other.seed = 7;
    let (m3, _, d3) = record_in_memory(&other, &cfg(30, 5)).unwrap();
    assert_ne!(d1, d3);
    assert_ne!(m1.run_id, m3.run_id);
    assert_ne!(m1.scenario_hash, m3.scenario_hash);
}

#[test]
fn record_scenario_writes_manifest_and_data() {
    let root = temp_root("write");
    let sc = demo();
    let out = record_scenario(&sc, &cfg(20, 4), &root).unwrap();
    let dir = root.join("runs").join(&out.manifest.run_id);
    assert_eq!(out.dir, dir);
    assert!(dir.join(MANIFEST_FILE).is_file());
    assert!(dir.join(DATA_FILE).is_file());
    assert_eq!(std::fs::read_to_string(dir.join(DATA_FILE)).unwrap(), out.data_jsonl);
    // Idempotent re-record writes the same files.
    let again = record_scenario(&sc, &cfg(20, 4), &root).unwrap();
    assert_eq!(again.manifest, out.manifest);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn manifest_round_trips_through_toml() {
    let sc = demo();
    let (m, _, _) = record_in_memory(&sc, &cfg(5, 1)).unwrap();
    let text = m.to_toml_string().unwrap();
    let back = engine_data::RunManifest::from_toml_str(&text).unwrap();
    assert_eq!(m, back);
    assert!(text.contains("run_id"));
    assert!(text.contains("scenario_hash"));
}

#[test]
fn run_store_lists_and_loads_runs() {
    let root = temp_root("store");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(10, 2), &root).unwrap();
    let b = record_scenario(&sc, &cfg(6, 3), &root).unwrap();
    assert_ne!(a.manifest.run_id, b.manifest.run_id);
    let store = RunStore::new(&root);
    let runs = store.list_runs().unwrap();
    assert_eq!(runs.len(), 2);
    assert!(runs.windows(2).all(|w| w[0].run_id <= w[1].run_id));
    let loaded = store.load_run(&a.manifest.run_id).unwrap();
    assert_eq!(loaded.manifest, a.manifest);
    assert_eq!(loaded.records, a.records);
    assert_eq!(loaded.records.len(), 6); // steps 0,2,4,6,8,10

    // Tampered data is detected via data_hash.
    std::fs::OpenOptions::new()
        .append(true)
        .open(loaded.dir.join(DATA_FILE))
        .unwrap()
        .write_all(b"tamper\n")
        .unwrap();
    assert!(store.load_run(&a.manifest.run_id).is_err());
    assert!(store.load_run("bad/../id").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

use std::io::Write as _;

#[test]
fn dataset_versions_save_load_and_export() {
    let root = temp_root("dataset");
    let sc = demo();
    let run_a = record_scenario(&sc, &cfg(10, 2), &root).unwrap();
    let run_b = record_scenario(&sc, &cfg(6, 2), &root).unwrap();
    let ids = vec![run_a.manifest.run_id.clone(), run_b.manifest.run_id.clone()];

    let v1 = create_dataset(&root, "demo-set", DatasetKind::RlTransitions, &ids[..1], &["tag=a".to_string()], "first").unwrap();
    assert_eq!(v1.version, 1);
    assert_eq!(v1.stats.run_count, 1);
    assert_eq!(v1.stats.record_count, 6); // 0,2,4,6,8,10
    assert_eq!(v1.lineage.run_ids, vec![ids[0].clone()]);
    assert!(v1.lineage.scenario_hashes.contains(&run_a.manifest.scenario_hash));

    let v2 = create_dataset(&root, "demo-set", DatasetKind::RlTransitions, &ids, &[], "second").unwrap();
    assert_eq!(v2.version, 2);
    assert_eq!(v2.stats.run_count, 2);
    assert_eq!(v2.stats.record_count, 6 + 4);
    assert_eq!(latest_version(&root, "demo-set").unwrap(), 2);
    assert_eq!(list_datasets(&root).unwrap(), vec![("demo-set".to_string(), vec![1, 2])]);

    // save/load round-trip of a TOML manifest.
    let loaded = load_dataset(&root, "demo-set", 2).unwrap();
    assert_eq!(loaded, v2);
    let text = v2.to_toml_string().unwrap();
    assert_eq!(DatasetManifest::from_toml_str(&text).unwrap(), v2);

    // JSONL export: one line per selected record.
    let jsonl = root.join("out").join("set.jsonl");
    let sum = export_dataset(&root, "demo-set", 2, &jsonl).unwrap();
    assert_eq!(sum.record_count, 10);
    assert_eq!(sum.line_count, 10);
    let text = std::fs::read_to_string(&jsonl).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len() as u64, sum.record_count);
    for line in &lines {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(v.get("run_id").is_some());
        assert_eq!(v["split"], "train");
        assert!(v["state_hash"].is_string());
        assert!(v["entities"].as_array().unwrap().len() == 256);
        assert_eq!(v["schema"], "engine-data/record/v3");
    }
    // Deterministic export.
    let sum2 = export_dataset(&root, "demo-set", 2, &root.join("out").join("set2.jsonl")).unwrap();
    assert_eq!(sum.content_hash, sum2.content_hash);

    // CSV export: one row per entity (256 per record) + header.
    let csv = root.join("out").join("set.csv");
    let csum = export_dataset(&root, "demo-set", 2, &csv).unwrap();
    assert_eq!(csum.line_count, 10 * 256);
    let ctext = std::fs::read_to_string(&csv).unwrap();
    assert!(ctext.lines().next().unwrap().starts_with("run_id,split,step,sim_tick,time,state_hash"));
    assert_eq!(ctext.lines().count() as u64, 10 * 256 + 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn member_slices_and_splits_limit_export() {
    let root = temp_root("slice");
    let sc = demo();
    let run = record_scenario(&sc, &cfg(10, 1), &root).unwrap(); // steps 0..=10
    let id = run.manifest.run_id.clone();
    let manifest = DatasetManifest {
        format_version: engine_data::DATASET_FORMAT_VERSION,
        name: "sliced".to_string(),
        version: 1,
        kind: DatasetKind::Demonstrations,
        description: "docs".to_string(),
        members: vec![MemberRef::slice(&id, 2, 4)],
        splits: Splits {
            train: vec![MemberRef::slice(&id, 2, 4)],
            val: vec![MemberRef::slice(&id, 8, 9)],
            test: vec![MemberRef::new(&id)],
        },
        tags: vec![],
        notes: String::new(),
        stats: Default::default(),
        lineage: Default::default(),
        created_at: None,
        record_schema: engine_data::RECORD_SCHEMA.to_string(),
    };
    save_dataset(&root, &manifest).unwrap();
    let loaded = load_dataset(&root, "sliced", 1).unwrap();
    let selected = select_records(&root, &loaded).unwrap();
    // train 2..=4 (3) + val 8..=9 (2) + test rest 0,1,5,6,7,10 (6) = 11 unique records.
    assert_eq!(selected.len(), 11);
    assert_eq!(selected.iter().filter(|s| s.split == "train").count(), 3);
    assert_eq!(selected.iter().filter(|s| s.split == "val").count(), 2);
    assert_eq!(selected.iter().filter(|s| s.split == "test").count(), 6);
    let out = root.join("sliced.jsonl");
    let sum = export_dataset(&root, "sliced", 1, &out).unwrap();
    assert_eq!(sum.line_count, 11);
    assert_eq!(sum.run_count, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn empty_store_lists_nothing() {
    let root = temp_root("empty");
    assert!(RunStore::new(&root).list_runs().unwrap().is_empty());
    assert!(list_datasets(&root).unwrap().is_empty());
    assert_eq!(latest_version(&root, "nothing").unwrap(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn analysis_run_stats_match_records_and_attach_dataset_context() {
    let root = temp_root("analysis-run");
    let sc = demo();
    let run = record_scenario(&sc, &cfg(12, 4), &root).unwrap(); // steps 0,4,8,12
    let id = run.manifest.run_id.clone();
    let before = engine_data::run_stats(&root, &id).unwrap();
    assert!(before.sample_count == 4);
    assert_eq!(before.step_min, 0);
    assert_eq!(before.step_max, 12);
    assert_eq!(before.step_span, 12);
    assert_eq!(before.entity_count_min, 256);
    assert_eq!(before.entity_count_max, 256);
    assert_eq!(before.entity_count_last, 256);
    assert_eq!(before.state_hash_distinct, 4);
    assert_eq!(before.state_hash_changes, 3);
    assert!(before.datasets.is_empty());
    // Match values computed directly from the records.
    let all = || run.records.iter().flat_map(|r| r.entities.iter());
    let expect_min = all().map(|e| e.px).fold(f32::INFINITY, f32::min);
    let expect_max = all().map(|e| e.px).fold(f32::NEG_INFINITY, f32::max);
    let px = before.entity_fields.get("px").unwrap();
    assert_eq!(px.count, 4 * 256);
    assert!((px.min - expect_min).abs() < 1e-6);
    assert!((px.max - expect_max).abs() < 1e-6);
    let mean_speed_expect = run.records.iter().map(|r| r.mean_speed as f64).sum::<f64>() / 4.0;
    assert!((before.mean_speed.mean - mean_speed_expect as f32).abs() < 1e-5);
    assert!(before.to_json_pretty().unwrap().contains("\"run_id\""));

    // Put the run in a dataset and check context + coverage.
    let ds = create_dataset(&root, "an-set", DatasetKind::Evaluation, &[id.clone()], &[], "").unwrap();
    let after = engine_data::run_stats(&root, &id).unwrap();
    assert_eq!(after.datasets.len(), 1);
    assert_eq!(after.datasets[0].dataset, "an-set");
    assert_eq!(after.datasets[0].version, ds.version);
    assert_eq!(after.datasets[0].splits, vec!["train".to_string()]);
    assert!(!after.datasets[0].sliced);

    let cov = engine_data::dataset_coverage(&root, "an-set", 1).unwrap();
    assert_eq!(cov.run_count, 1);
    assert_eq!(cov.record_count, 4);
    assert_eq!(cov.runs, vec![id.clone()]);
    assert_eq!(cov.seeds, vec![41]);
    assert_eq!(cov.kind, DatasetKind::Evaluation);
    assert_eq!(cov.run_sources.get("experiment"), Some(&1usize));
    assert_eq!(cov.step_min, Some(0));
    assert_eq!(cov.step_max, Some(12));
    assert_eq!(cov.run_steps_min, Some(12));
    assert_eq!(cov.entity_count_min, 256);
    assert_eq!(cov.entity_count_max, 256);
    assert_eq!(cov.splits["train"].record_count, 4);
    assert_eq!(cov.splits["train"].run_count, 1);
    assert_eq!(cov.scenario_hashes, vec![run.manifest.scenario_hash.clone()]);
    assert!(cov.to_json_pretty().unwrap().contains("\"kind\": \"evaluation\""));

    assert!(engine_data::run_stats(&root, "missing").is_err());
    assert!(engine_data::dataset_coverage(&root, "an-set", 9).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn summarize_runs_combines_stats_across_runs() {
    let root = temp_root("group");
    let mut a = demo();
    a.seed = 1;
    let mut b = demo();
    b.seed = 2;
    let ra = record_scenario(&a, &cfg(8, 4), &root).unwrap(); // steps 0,4,8 => 3 records
    let rb = record_scenario(&b, &cfg(8, 4), &root).unwrap();
    let ids = vec![ra.manifest.run_id.clone(), rb.manifest.run_id.clone()];
    let g = engine_data::summarize_runs(&root, &ids).unwrap();
    assert_eq!(g.run_count, 2);
    assert_eq!(g.run_ids, ids);
    assert_eq!(g.record_count, 6);
    assert_eq!(g.seeds, vec![1, 2]);
    assert_eq!(g.seed_min, Some(1));
    assert_eq!(g.seed_max, Some(2));
    assert_eq!(g.runs.len(), 2);
    assert_eq!(g.distinct_final_state_hashes, 2);
    assert_eq!(g.distinct_scenario_hashes, 2);
    assert_eq!(g.scenario_hashes.len(), 2);
    // Combined distinct-state count is the sum of per-run distinct hashes;
    assert_eq!(g.state_hash_distinct_total, 6);
    assert_eq!(g.state_hash_changes_total, 4);
    assert_eq!(g.entity_count_min, 256);
    assert_eq!(g.entity_count_max, 256);
    assert_eq!(g.mean_speed.count, 6);
    assert!(g.mean_speed.min <= g.mean_speed.mean && g.mean_speed.mean <= g.mean_speed.max);
    assert!(g.to_json_pretty().unwrap().contains("\"distinct_final_state_hashes\": 2"));
    // Unknown run is an error.
    assert!(engine_data::summarize_runs(&root, &["missing".to_string()]).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_versioned_editing_preserves_old_versions() {
    let root = temp_root("edit");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(8, 2), &root).unwrap(); // steps 0,2,4,6,8 = 5 records
    let b = record_scenario(&sc, &cfg(6, 2), &root).unwrap(); // steps 0,2,4,6 = 4 records
    let (aid, bid) = (a.manifest.run_id.clone(), b.manifest.run_id.clone());

    let v1 = create_dataset(&root, "edit", DatasetKind::Demonstrations, &[aid.clone()], &[], "v1").unwrap();
    let v1_bytes = std::fs::read(engine_data::dataset_manifest_path(&root, "edit", 1)).unwrap();
    assert_eq!(v1.version, 1);
    assert_eq!(v1.stats.record_count, 5);

    // add_run (val) => v2
    let v2 = engine_data::add_run_to_dataset(&root, "edit", &bid, "val", None).unwrap();
    assert_eq!(v2.version, 2);
    assert_eq!(v2.stats.run_count, 2);
    assert_eq!(v2.stats.record_count, 9);
    assert_eq!(v2.splits.val.len(), 1);
    assert_eq!(v2.splits.val[0].run_id, bid);
    assert_eq!(v2.lineage.run_ids, vec![aid.clone(), bid.clone()]);
    assert_eq!(v2.tags, Vec::<String>::new());
    // old version untouched on disk and via API
    assert_eq!(std::fs::read(engine_data::dataset_manifest_path(&root, "edit", 1)).unwrap(), v1_bytes);
    assert_eq!(load_dataset(&root, "edit", 1).unwrap(), v1);

    // Errors: duplicate, unknown run, unknown split.
    assert!(engine_data::add_run_to_dataset(&root, "edit", &bid, "train", None).is_err());
    assert!(engine_data::add_run_to_dataset(&root, "edit", "nope", "train", None).is_err());
    assert!(engine_data::add_run_to_dataset(&root, "edit", &aid, "bogus", None).is_err());
    assert!(engine_data::add_run_to_dataset(&root, "missing-ds", &aid, "train", None).is_err());

    // split: move run a to test => v3
    let v3 = engine_data::assign_run_split(&root, "edit", &aid, "test").unwrap();
    assert_eq!(v3.version, 3);
    assert!(v3.splits.train.is_empty());
    assert_eq!(v3.splits.val.len(), 1);
    assert_eq!(v3.splits.test.len(), 1);
    assert_eq!(v3.splits.test[0].run_id, aid);
    assert_eq!(v3.stats.record_count, 9);
    let cov = engine_data::dataset_coverage(&root, "edit", 3).unwrap();
    assert_eq!(cov.splits["test"].record_count, 5);
    assert_eq!(cov.splits["val"].record_count, 4);
    assert_eq!(cov.splits["train"].record_count, 0);
    let sel = select_records(&root, &v3).unwrap();
    assert_eq!(sel.len(), 9);
    assert_eq!(sel.iter().filter(|s| s.split == "test").count(), 5);
    assert_eq!(load_dataset(&root, "edit", 2).unwrap().splits.test.len(), 0);
    assert!(engine_data::assign_run_split(&root, "edit", "nope", "train").is_err());
    assert!(engine_data::assign_run_split(&root, "edit", &aid, "bogus").is_err());

    // set metadata => v4
    let v4 = engine_data::set_dataset_metadata(
        &root,
        "edit",
        Some(&["b".to_string(), "a".to_string(), "a".to_string()]),
        Some("edited notes"),
        None,
    )
    .unwrap();
    assert_eq!(v4.version, 4);
    assert_eq!(v4.tags, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(v4.notes, "edited notes");
    assert_eq!(load_dataset(&root, "edit", 3).unwrap().tags, Vec::<String>::new());
    assert_eq!(load_dataset(&root, "edit", 3).unwrap().notes, "v1");

    // slice run a to steps 2..=4 => v5 (2 records + 4 from b)
    let v5 = engine_data::set_member_slice(&root, "edit", &aid, Some(2), Some(4)).unwrap();
    assert_eq!(v5.version, 5);
    assert_eq!(v5.stats.record_count, 6);
    assert_eq!(load_dataset(&root, "edit", 4).unwrap().stats.record_count, 9);
    assert!(engine_data::set_member_slice(&root, "edit", &aid, Some(5), Some(2)).is_err());
    assert!(engine_data::set_member_slice(&root, "edit", "nope", Some(0), None).is_err());

    // remove run b => v6
    let v6 = engine_data::remove_run_from_dataset(&root, "edit", &bid).unwrap();
    assert_eq!(v6.version, 6);
    assert_eq!(v6.stats.run_count, 1);
    assert_eq!(v6.stats.record_count, 2);
    assert!(v6.members.iter().all(|m| m.run_id == aid));
    assert!(engine_data::remove_run_from_dataset(&root, "edit", &bid).is_err());

    // re-add b with slice 0..=2 => v7 (2 + 2 = 4 records in train)
    let v7 = engine_data::add_run_to_dataset(&root, "edit", &bid, "train", Some((0, 2))).unwrap();
    assert_eq!(v7.version, 7);
    assert_eq!(v7.stats.record_count, 4);
    assert_eq!(load_dataset(&root, "edit", 1).unwrap(), v1);
    assert_eq!(latest_version(&root, "edit").unwrap(), 7);
    assert_eq!(list_datasets(&root).unwrap(), vec![("edit".to_string(), vec![1, 2, 3, 4, 5, 6, 7])]);
    let out = root.join("edit.jsonl");
    let sum = export_dataset(&root, "edit", 7, &out).unwrap();
    assert_eq!(sum.line_count, 4);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn filtered_export_and_timeseries() {
    let root = temp_root("filters");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(8, 2), &root).unwrap(); // steps 0,2,4,6,8 => 5 recs
    let b = record_scenario(&sc, &cfg(6, 2), &root).unwrap(); // steps 0,2,4,6 => 4 recs
    let (aid, bid) = (a.manifest.run_id.clone(), b.manifest.run_id.clone());
    create_dataset(&root, "ds", DatasetKind::Evaluation, &[aid.clone()], &[], "").unwrap();
    engine_data::add_run_to_dataset(&root, "ds", &bid, "val", None).unwrap();
    let v3 = engine_data::assign_run_split(&root, "ds", &aid, "test").unwrap();
    assert_eq!(v3.version, 3);

    // Default export unchanged: all 9 records.
    let all = export_dataset(&root, "ds", 3, &root.join("all.jsonl")).unwrap();
    assert_eq!(all.line_count, 9);

    let ex = |filter: engine_data::ExportFilter, file: &str| {
        engine_data::export_dataset_filtered(&root, "ds", 3, &filter, &root.join(file))
    };
    let split = |s: &str| engine_data::ExportFilter { split: Some(s.to_string()), ..Default::default() };
    let run = |r: &str| engine_data::ExportFilter { run_id: Some(r.to_string()), ..Default::default() };

    let val = ex(split("val"), "val.jsonl").unwrap();
    assert_eq!(val.line_count, 4);
    assert_eq!(val.record_count, 4);
    let text = std::fs::read_to_string(root.join("val.jsonl")).unwrap();
    assert!(text.lines().all(|l| l.contains("\"split\":\"val\"")));
    assert_eq!(ex(split("test"), "test.jsonl").unwrap().line_count, 5);
    // Empty split is a clear error.
    let err = ex(split("train"), "train.jsonl").unwrap_err();
    assert!(err.message.contains("split=train"), "{err}");
    assert!(err.message.contains("no records"), "{err}");
    // Unknown split rejected.
    assert!(ex(split("bogus"), "bogus.jsonl").unwrap_err().message.contains("unknown split"));
    // Filter by run (and combined with split).
    assert_eq!(ex(run(&aid), "run_a.jsonl").unwrap().line_count, 5);
    assert_eq!(ex(run(&bid), "run_b.jsonl").unwrap().line_count, 4);
    let combo = engine_data::ExportFilter { split: Some("val".into()), run_id: Some(bid.clone()), ..Default::default() };
    assert_eq!(ex(combo, "venv.jsonl").unwrap().line_count, 4);
    let empty = engine_data::ExportFilter { split: Some("val".into()), run_id: Some(aid.clone()), ..Default::default() };
    let err = ex(empty, "empty.jsonl").unwrap_err();
    assert!(err.message.contains("split=val") && err.message.contains(&format!("run={aid}")), "{err}");

    // Time series for one run matches its records.
    let ts = engine_data::run_timeseries(&root, &aid).unwrap();
    assert_eq!(ts.steps, vec![0, 2, 4, 6, 8]);
    assert_eq!(ts.entity_count, vec![256; 5]);
    assert_eq!(ts.mean_speed.len(), 5);
    assert_eq!(ts.max_speed.len(), 5);
    assert_eq!(ts.state_hashes.len(), 5);
    for (i, r) in a.records.iter().enumerate() {
        assert_eq!(ts.steps[i], r.step);
        assert_eq!(ts.times[i], r.time);
        assert_eq!(ts.mean_speed[i], r.mean_speed);
        assert_eq!(ts.state_hashes[i], r.state_hash);
    }
    assert!(ts.to_json_pretty().unwrap().contains("\"steps\""));
    // Dataset time series: selected records in split order (val b, test a).
    let g = engine_data::dataset_timeseries(&root, "ds", 3).unwrap();
    assert_eq!(g.steps.len(), 9);
    assert_eq!(g.splits.iter().filter(|s| *s == "val").count(), 4);
    assert_eq!(g.splits.iter().filter(|s| *s == "test").count(), 5);
    assert_eq!(g.runs.len(), 9);
    // Group time series across explicit runs (experiment-like).
    let grp = engine_data::runs_group_timeseries(&root, &[aid.clone(), bid.clone()]).unwrap();
    assert_eq!(grp.steps.len(), 9);
    assert!(grp.splits.is_empty());
    assert_eq!(grp.runs[0], aid);
    assert_eq!(grp.runs[5], bid);
    assert!(engine_data::run_timeseries(&root, "missing").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn records_capture_contact_events_deterministically() {
    let root = temp_root("events");
    let two_balls = Scenario::from_toml_str(
        r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -9.81, 0.0]
damping = 0.0
restitution = 0.8
friction = 0.1

[[entities]]
kind = "ball"
position = [0.0, 0.5, 0.0]
velocity = [0.0, -1.5, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "ball"
position = [0.0, 0.2, 0.0]
velocity = [0.0, 1.0, 0.0]
params = { size = 0.08 }
"#,
    )
    .unwrap();
    let (m, recs, jsonl) = record_in_memory(&two_balls, &cfg(90, 1)).unwrap();
    assert_eq!(m.record_schema, "engine-data/record/v3");
    assert_eq!(RECORD_SCHEMA, "engine-data/record/v3");
    assert_eq!(recs.len(), 91);
    assert!(recs[0].events.is_empty(), "step 0 has no events yet");
    assert!(jsonl.contains("\"events\":"));
    let all: Vec<EventRecord> = recs.iter().flat_map(|r| r.events.iter().cloned()).collect();
    assert!(!all.is_empty());
    // Pair collision between the two balls (ids 0 and 1).
    let pair = all.iter().find(|e| e.kind == "dynamic_pair").expect("dynamic pair event");
    assert_eq!((pair.a, pair.b), (0, Some(1)));
    assert!(pair.speed > 0.0 && pair.speed.is_finite());
    // Wall hit (floor is y-, side -1 on axis y).
    let wall = all.iter().find(|e| e.kind == "wall").expect("wall event");
    assert!(wall.b.is_none());
    assert_eq!(wall.axis.as_deref(), Some("y"));
    assert_eq!(wall.side, Some(-1));
    assert!(wall.speed > 0.0);
    // Deterministic: identical bytes on repeat and across store writes.
    let (m2, _, jsonl2) = record_in_memory(&two_balls, &cfg(90, 1)).unwrap();
    assert_eq!(m, m2);
    assert_eq!(jsonl, jsonl2);
    let out_a = record_scenario(&two_balls, &cfg(90, 1), &root.join("a")).unwrap();
    let out_b = record_scenario(&two_balls, &cfg(90, 1), &root.join("b")).unwrap();
    assert_eq!(out_a.data_jsonl, out_b.data_jsonl);
    assert_eq!(
        std::fs::read(root.join("a/runs").join(&out_a.manifest.run_id).join("data.jsonl")).unwrap(),
        std::fs::read(root.join("b/runs").join(&out_b.manifest.run_id).join("data.jsonl")).unwrap()
    );

    // Events accumulate across sampled steps when sample_every > 1.
    let (_, sparse, _) = record_in_memory(&two_balls, &cfg(20, 2)).unwrap();
    assert_eq!(sparse.len(), 11); // 0,2,...,20
    for rec in &sparse[1..] {
        let prev = &recs[(rec.step - 1) as usize];
        let cur = &recs[rec.step as usize];
        let mut expected = prev.events.clone();
        expected.extend(cur.events.iter().cloned());
        assert_eq!(rec.events, expected, "window at step {}", rec.step);
    }
    assert!(sparse[1..].iter().any(|r| !r.events.is_empty()));

    // Mixed scenario (static obstacle + two approaching balls): all three kinds appear.
    let phys = Scenario::from_toml_str(
        r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 1.0
gravity = [0.0, -9.81, 0.0]
damping = 0.0
restitution = 0.8
friction = 0.1

[[entities]]
kind = "ball"
position = [0.0, 0.55, 0.0]
velocity = [0.0, -1.5, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "ball"
position = [0.5, 0.5, 0.0]
velocity = [0.0, -1.0, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "ball"
position = [0.5, 0.25, 0.0]
velocity = [0.0, 1.2, 0.0]
params = { size = 0.08 }

[[entities]]
kind = "obstacle"
position = [0.0, 0.25, 0.0]
params = { size = 0.12 }
"#,
    )
    .unwrap();
    let (pm, precs, _) = record_in_memory(&phys, &cfg(120, 1)).unwrap();
    let kinds: std::collections::BTreeSet<String> = precs
        .iter()
        .flat_map(|r| r.events.iter().map(|e| e.kind.clone()))
        .collect();
    for k in ["wall", "static_obstacle", "dynamic_pair"] {
        assert!(kinds.contains(k), "missing event kind {k}: {kinds:?}");
    }
    let obstacle = precs
        .iter()
        .flat_map(|r| r.events.iter())
        .find(|e| e.kind == "static_obstacle")
        .unwrap();
    assert!(obstacle.b.is_some() && obstacle.speed > 0.0 && obstacle.point.is_some() && obstacle.normal.is_some());

    // Stats + export handle events.
    let store = root.join("store");
    let rec_out = record_scenario(&phys, &cfg(120, 1), &store).unwrap();
    let rid = rec_out.manifest.run_id.clone();
    let total: usize = precs.iter().map(|r| r.events.len()).sum();
    let rs = engine_data::run_stats(&store, &rid).unwrap();
    assert_eq!(rs.event_count as usize, total);
    assert_eq!(rs.event_counts.get("wall").copied().unwrap_or(0) as usize, precs.iter().flat_map(|r| &r.events).filter(|e| e.kind == "wall").count());
    assert_eq!(pm.record_schema, "engine-data/record/v3");
    create_dataset(&store, "ev", DatasetKind::Other, &[rid.clone()], &[], "").unwrap();
    let out = root.join("ev.jsonl");
    export_dataset(&store, "ev", 1, &out).unwrap();
    let exported = std::fs::read_to_string(&out).unwrap();
    let first: serde_json::Value = serde_json::from_str(exported.lines().next().unwrap()).unwrap();
    assert!(first.get("events").is_some_and(|e| e.is_array()));
    assert!(exported.contains("\"kind\":\"dynamic_pair\"") || exported.contains("\"kind\":\"wall\""));
    let csv = root.join("ev.csv");
    export_dataset(&store, "ev", 1, &csv).unwrap();
    let csv_text = std::fs::read_to_string(&csv).unwrap();
    assert!(csv_text.lines().next().unwrap().ends_with(",events_count"));
    let first_row = csv_text.lines().nth(1).unwrap();
    assert_eq!(first_row.rsplit(',').next().unwrap(), precs[0].events.len().to_string());

    // Particle bounce demo has no contact events, and old v1 lines still parse.
    let demo = demo();
    let (_, drecs, _) = record_in_memory(&demo, &cfg(30, 5)).unwrap();
    assert!(drecs.iter().all(|r| r.events_dropped == 0));
    // Bounce particles emit only wall events (no pairs/obstacles) when hitting box walls.
    assert!(drecs
        .iter()
        .flat_map(|r| &r.events)
        .all(|e| e.kind == "wall"
            && e.b.is_none()
            && e.axis.is_some()
            && matches!(e.side, Some(1) | Some(-1))
            && e.speed > 0.0));
    assert!(drecs.iter().any(|r| !r.events.is_empty()), "bouncing particles should report wall hits");
    let line = drecs[1].to_json_line().unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&line).unwrap();
    v.as_object_mut().unwrap().remove("events");
    let old = Record::from_json_line(&v.to_string()).unwrap();
    assert!(old.events.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn action_script_records_and_schema_v3() {
    use engine_core::EntityAction;
    use engine_data::{ActionRecord, parse_action_script};
    let root = temp_root("actions");
    let sc = Scenario::from_toml_str(
        "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.1, 0.0, 0.0]\nparams = { size = 0.05 }\n",
    )
    .unwrap();
    let script_text = r#"
# comment line
{"step": 0, "action": {"kind": "impulse", "entity": 0, "delta": [0.5, 0.2, 0.0]}}

{"step": 4, "action": {"kind": "set_speed", "entity": 0, "speed": 0.9}}
{"step": 6, "action": {"kind": "set_velocity_component", "entity": 0, "axis": "x", "value": -0.5}}
"#;
    let entries = parse_action_script(script_text).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].action.kind(), "impulse");

    let (m, recs, jsonl) = engine_data::record_in_memory_with_actions(&sc, &cfg(8, 2), &entries).unwrap();
    assert_eq!(m.record_schema, "engine-data/record/v3");
    assert!(m.action_script_hash.is_some());
    let steps: Vec<u64> = recs.iter().map(|r| r.step).collect();
    assert_eq!(steps, vec![0, 2, 4, 6, 8]);
    assert_eq!(recs[0].actions.len(), 1);
    assert_eq!(recs[0].actions[0].kind(), "impulse"); // step-0 action before initial snapshot
    assert!(recs[1].actions.is_empty());
    assert_eq!(recs[2].actions[0].kind(), "set_speed");
    assert_eq!(recs[3].actions[0].kind(), "set_velocity_component");
    assert!(recs[4].actions.is_empty());
    assert!(jsonl.contains("\"actions\":"));
    let total_actions: usize = recs.iter().map(|r| r.actions.len()).sum();
    assert_eq!(total_actions, 3);

    // Without actions the trajectory/hash and run id differ; no action hash recorded.
    let (m0, _, _) = record_in_memory(&sc, &cfg(8, 2)).unwrap();
    assert_ne!(m.final_state_hash, m0.final_state_hash);
    assert_ne!(m.run_id, m0.run_id);
    assert!(m0.action_script_hash.is_none());
    // Deterministic with actions.
    let (m2, _, jsonl2) = engine_data::record_in_memory_with_actions(&sc, &cfg(8, 2), &entries).unwrap();
    assert_eq!(m, m2);
    assert_eq!(jsonl, jsonl2);
    let oa = engine_data::record_scenario_with_actions(&sc, &cfg(8, 2), &entries, root.join("a")).unwrap();
    let ob = engine_data::record_scenario_with_actions(&sc, &cfg(8, 2), &entries, root.join("b")).unwrap();
    assert_eq!(oa.data_jsonl, ob.data_jsonl);
    assert_eq!(oa.manifest.run_id, m.run_id);

    // Actions accumulate over sample windows (sample_every = 4).
    let sparse_entries = parse_action_script(
        "{\"step\": 1, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.1, 0.0, 0.0]}}\n\
         {\"step\": 3, \"action\": {\"kind\": \"set_size\", \"entity\": 0, \"size\": 0.04}}\n",
    )
    .unwrap();
    let (_, sparse, _) = engine_data::record_in_memory_with_actions(&sc, &cfg(8, 4), &sparse_entries).unwrap();
    assert_eq!(sparse.iter().map(|r| r.step).collect::<Vec<_>>(), vec![0, 4, 8]);
    assert!(sparse[0].actions.is_empty());
    assert_eq!(sparse[1].actions.len(), 2);
    assert_eq!(sparse[1].actions[0].kind(), "impulse");
    assert_eq!(sparse[1].actions[1].kind(), "set_size");
    assert!(sparse[2].actions.is_empty());

    // ActionRecord <-> EntityAction conversion and validation.
    let acts = [
        EntityAction::Impulse { entity: 1, delta: [1.0, 2.0, 3.0] },
        EntityAction::SetVelocity { entity: 2, velocity: [0.5, 0.0, -0.5] },
        EntityAction::SetVelocityComponent { entity: 3, axis: engine_core::Axis::Z, value: 1.5 },
        EntityAction::SetSize { entity: 4, size: 0.1 },
        EntityAction::SetSpeed { entity: 5, speed: 2.0 },
    ];
    for a in &acts {
        let r = ActionRecord::from_entity_action(a);
        assert_eq!(r.to_entity_action().unwrap(), *a);
    }
    assert!(ActionRecord::SetVelocityComponent { entity: 0, axis: "w".into(), value: 1.0 }
        .to_entity_action()
        .unwrap_err()
        .contains("axis"));
    // Parse errors name the line number.
    let e = parse_action_script("{\"step\":0,\"action\":{\"kind\":\"impulse\",\"entity\":0,\"delta\":[1,0,0]}}\n{\"step\":1,\"action\":{\"kind\":\"impulse\",\"entity\":0,\"delta\":bad}}\n").unwrap_err();
    assert!(e.message.contains("line 2"), "{e}");
    let e = parse_action_script("{\"step\":0,\"action\":{\"kind\":\"set_velocity_component\",\"entity\":0,\"axis\":\"q\",\"value\":1}}\n").unwrap_err();
    assert!(e.message.contains("line 1") && e.message.contains("axis"), "{e}");

    // Invalid entity at apply time is an error and writes nothing.
    let bad = parse_action_script("{\"step\": 1, \"action\": {\"kind\": \"impulse\", \"entity\": 9, \"delta\": [1, 0, 0]}}\n").unwrap();
    let err = engine_data::record_in_memory_with_actions(&sc, &cfg(4, 1), &bad).unwrap_err();
    assert!(err.message.contains("step 1") && err.message.contains("unknown entity"), "{err}");
    assert!(engine_data::record_scenario_with_actions(&sc, &cfg(4, 1), &bad, root.join("bad")).is_err());
    assert!(!root.join("bad").join("runs").exists());
    // Step beyond --steps is rejected.
    let late = parse_action_script("{\"step\": 10, \"action\": {\"kind\": \"set_speed\", \"entity\": 0, \"speed\": 1.0}}\n").unwrap();
    let err = engine_data::record_in_memory_with_actions(&sc, &cfg(4, 1), &late).unwrap_err();
    assert!(err.message.contains("beyond --steps 4"), "{err}");

    // Old v2 record (no actions field) still parses with empty actions.
    let line = recs[2].to_json_line().unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&line).unwrap();
    v.as_object_mut().unwrap().remove("actions");
    let old = Record::from_json_line(&v.to_string()).unwrap();
    assert!(old.actions.is_empty());
    assert_eq!(old.events, recs[2].events);

    // Stats count applied actions.
    let store = root.join("store");
    engine_data::record_scenario_with_actions(&sc, &cfg(8, 2), &entries, &store).unwrap();
    let rs = engine_data::run_stats(&store, &m.run_id).unwrap();
    assert_eq!(rs.action_count, 3);
    assert_eq!(rs.action_counts.get("impulse"), Some(&1));
    assert_eq!(rs.action_counts.get("set_speed"), Some(&1));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn verify_run_and_dataset_integrity() {
    let root = temp_root("verify");
    let sc = demo();
    let run = record_scenario(&sc, &cfg(12, 2), &root).unwrap(); // 0,2,..12 = 7 records
    let rid = run.manifest.run_id.clone();
    let rep = engine_data::verify_run(&root, &rid).unwrap();
    assert!(rep.ok, "{:?}", rep.problems);
    assert_eq!(rep.kind, "run");
    assert_eq!(rep.records, Some(7));
    assert_eq!(rep.samples, Some(7));
    assert_eq!(rep.data_hash.as_deref(), Some(run.manifest.data_hash.as_str()));
    assert!(rep.checks.iter().all(|c| c.ok));
    assert!(rep.to_json_pretty().unwrap().contains("\"ok\": true"));
    assert!(engine_data::verify_run(&root, "missing-run").is_err());

    // Dataset verify OK.
    let ds = create_dataset(&root, "vset", DatasetKind::Evaluation, &[rid.clone()], &[], "ok").unwrap();
    let drep = engine_data::verify_dataset(&root, "vset", ds.version).unwrap();
    assert!(drep.ok, "{:?}", drep.problems);
    assert_eq!(drep.records, Some(7));
    assert!(drep.checks.iter().all(|c| c.ok));
    assert!(engine_data::verify_dataset(&root, "vset", 99).is_err());

    // Replay with matching scenario/actions.
    let action_text = "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.5, 0.2, 0.0]}}\n";
    let actions = engine_data::parse_action_script(action_text).unwrap();
    let run_a = engine_data::record_scenario_with_actions(&sc, &cfg(12, 2), &actions, &root).unwrap();
    let rrep = engine_data::replay_run(&run_a.manifest, &sc, &actions).unwrap();
    assert!(rrep.final_hash_matched && rrep.script_hash_matched, "{rrep:?}");
    assert_eq!(rrep.actual_final_hash, run_a.manifest.final_state_hash);
    // Wrong script => both hashes mismatch.
    let other = engine_data::parse_action_script(
        "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [-0.5, 0.0, 0.0]}}\n",
    )
    .unwrap();
    let bad = engine_data::replay_run(&run_a.manifest, &sc, &other).unwrap();
    assert!(!bad.final_hash_matched && !bad.script_hash_matched);
    // Missing script when manifest recorded one => script mismatch.
    let none = engine_data::replay_run(&run_a.manifest, &sc, &[]).unwrap();
    assert!(!none.script_hash_matched);
    // Run without script replaying with empty actions matches script hash (both none).
    let plain = engine_data::replay_run(&run.manifest, &sc, &[]).unwrap();
    assert!(plain.final_hash_matched && plain.script_hash_matched);
    // Different scenario => final hash mismatch.
    let mut other_sc = demo();
    other_sc.seed = 7;
    let wrong_sc = engine_data::replay_run(&run.manifest, &other_sc, &[]).unwrap();
    assert!(!wrong_sc.final_hash_matched);

    // Corrupt data: append garbage line => hash + count + parse problems.
    let data_path = root.join("runs").join(&rid).join("data.jsonl");
    let original = std::fs::read_to_string(&data_path).unwrap();
    let mut corrupted = original.clone();
    corrupted.push_str("garbage\n");
    std::fs::write(&data_path, &corrupted).unwrap();
    let rep = engine_data::verify_run(&root, &rid).unwrap();
    assert!(!rep.ok);
    let codes: Vec<&str> = rep.problems.iter().map(|p| p.code.as_str()).collect();
    assert!(codes.contains(&"data_hash"), "{codes:?}");
    assert!(codes.iter().any(|c| *c == "sample_count" || *c == "record_parse"), "{codes:?}");
    let hash_p = rep.problems.iter().find(|p| p.code == "data_hash").unwrap();
    assert!(hash_p.message.contains("data hash mismatch"), "{hash_p:?}");
    // Dataset verify also reports the corrupt member run.
    let drep = engine_data::verify_dataset(&root, "vset", 1).unwrap();
    assert!(!drep.ok);
    assert!(drep.problems.iter().any(|p| p.code == "run:data_hash"), "{:?}", drep.problems);
    std::fs::write(&data_path, &original).unwrap();

    // Missing member run => verification problem.
    let store = root.join("runs");
    let moved = root.join("moved-run");
    std::fs::rename(store.join(&rid), &moved).unwrap();
    let drep = engine_data::verify_dataset(&root, "vset", 1).unwrap();
    assert!(!drep.ok);
    let missing = drep.problems.iter().find(|p| p.code == "missing_run").unwrap();
    assert!(missing.message.contains("does not exist"), "{missing:?}");
    std::fs::rename(&moved, store.join(&rid)).unwrap();

    // Stats/lineage tampering is detected.
    let mut bad_ds = load_dataset(&root, "vset", 1).unwrap();
    bad_ds.version = 2;
    bad_ds.stats.record_count = 999;
    bad_ds.lineage.run_ids = vec!["bogus".to_string()];
    engine_data::save_dataset(&root, &bad_ds).unwrap();
    let drep = engine_data::verify_dataset(&root, "vset", 2).unwrap();
    assert!(!drep.ok);
    let codes: Vec<&str> = drep.problems.iter().map(|p| p.code.as_str()).collect();
    assert!(codes.contains(&"stats_mismatch") && codes.contains(&"lineage_mismatch"), "{codes:?}");

    // Malformed manifest sample_every / sample_count.
    let mut mrep = run.manifest.clone();
    mrep.run_id = "manual".to_string();
    mrep.sample_every = 0;
    let r = engine_data::verify_run_manifest(&root, &mrep);
    assert!(!r.ok);
    assert!(r.problems.iter().any(|p| p.code == "manifest_sample_every"), "{:?}", r.problems);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn game_metadata_in_manifest_stats_and_coverage() {
    use engine_data::{GameRunMeta, RunManifest};
    let root = temp_root("game-meta");
    let sc = demo();
    let win_meta = GameRunMeta { objective: true, status: "Won".to_string(), ticks: 7 };
    let lose_meta = GameRunMeta { objective: true, status: "Lost".to_string(), ticks: 120 };

    // Plain run (no game metadata) in its own root.
    let plain_root = root.join("plain");
    let plain = record_scenario(&sc, &cfg(4, 2), &plain_root).unwrap();
    assert!(plain.manifest.game.is_none());
    let ptoml = plain.manifest.to_toml_string().unwrap();
    assert!(!ptoml.contains("game"), "plain manifest must not mention game:\n{ptoml}");
    assert_eq!(RunManifest::from_toml_str(&ptoml).unwrap(), plain.manifest);

    // Winning run with game metadata (same scenario/config => same run id).
    let win = engine_data::record_scenario_with_actions_game(&sc, &cfg(4, 2), &[], Some(win_meta.clone()), &root).unwrap();
    assert_eq!(win.manifest.game.as_ref(), Some(&win_meta));
    assert_eq!(win.manifest.run_id, plain.manifest.run_id, "game meta must not change run id");
    let wtoml = win.manifest.to_toml_string().unwrap();
    assert!(wtoml.contains("[game]") && wtoml.contains("status = \"Won\"") && wtoml.contains("ticks = 7"), "{wtoml}");
    assert_eq!(RunManifest::from_toml_str(&wtoml).unwrap().game, Some(win_meta.clone()));
    assert_eq!(engine_data::RunStore::new(&root).load_manifest(&win.manifest.run_id).unwrap().game, Some(win_meta.clone()));
    let vrep = engine_data::verify_run(&root, &win.manifest.run_id).unwrap();
    assert!(vrep.ok, "{:?}", vrep.problems);

    // Stats expose game fields; plain runs omit them.
    let rs = engine_data::run_stats(&root, &win.manifest.run_id).unwrap();
    assert_eq!(rs.game.as_ref(), Some(&win_meta));
    assert!(rs.to_json_pretty().unwrap().contains("\"game\""));
    let rs_plain = engine_data::run_stats(&plain_root, &plain.manifest.run_id).unwrap();
    assert!(rs_plain.game.is_none());
    assert!(!rs_plain.to_json_pretty().unwrap().contains("\"game\""));

    // A plain run with a different config in the same root (no game metadata).
    let plain2 = record_scenario(&sc, &cfg(6, 2), &root).unwrap();
    assert!(plain2.manifest.game.is_none());
    create_dataset(&root, "gmix", DatasetKind::Evaluation, &[win.manifest.run_id.clone(), plain2.manifest.run_id.clone()], &[], "").unwrap();
    let cov = engine_data::dataset_coverage(&root, "gmix", 1).unwrap();
    let games = cov.games.as_ref().expect("games summary");
    assert_eq!((games.runs, games.won, games.lost, games.running), (1, 1, 0, 0));
    assert!((games.win_rate - 1.0).abs() < 1e-6);
    assert!((games.avg_ticks - 7.0).abs() < 1e-6);
    // Dataset with only a plain run has no games summary and JSON omits it.
    create_dataset(&root, "gplain", DatasetKind::Other, &[plain2.manifest.run_id.clone()], &[], "").unwrap();
    let cov_plain = engine_data::dataset_coverage(&root, "gplain", 1).unwrap();
    assert!(cov_plain.games.is_none());
    assert!(!cov_plain.to_json_pretty().unwrap().contains("\"games\""));

    // Lost-only dataset coverage in a separate root (same run id as win is fine there).
    let lose_root = root.join("lose");
    let lose = engine_data::record_scenario_with_actions_game(&sc, &cfg(4, 2), &[], Some(lose_meta.clone()), &lose_root).unwrap();
    assert_eq!(lose.manifest.run_id, win.manifest.run_id);
    create_dataset(&lose_root, "glose", DatasetKind::Evaluation, &[lose.manifest.run_id.clone()], &[], "").unwrap();
    let cov_lose = engine_data::dataset_coverage(&lose_root, "glose", 1).unwrap();
    let g = cov_lose.games.as_ref().unwrap();
    assert_eq!((g.won, g.lost, g.running), (0, 1, 0));
    assert!((g.win_rate - 0.0).abs() < 1e-6 && (g.avg_ticks - 120.0).abs() < 1e-6);

    // Combined outcome summary over win + lose metadata.
    let direct = engine_data::summarize_games([&win_meta, &lose_meta]).unwrap();
    assert_eq!((direct.runs, direct.won, direct.lost, direct.running), (2, 1, 1, 0));
    assert!((direct.win_rate - 0.5).abs() < 1e-6);
    assert!((direct.avg_ticks - 63.5).abs() < 1e-6);
    assert_eq!(direct.total_ticks, 127);
    let no_obj = GameRunMeta { objective: false, status: "Running".to_string(), ticks: 10 };
    assert!(engine_data::summarize_games([&no_obj]).is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn run_filter_and_list_runs_filtered() {
    use engine_data::{GameRunMeta, RunFilter};
    let root = temp_root("run-filter");
    let sc = demo();
    let plain = record_scenario(&sc, &cfg(4, 2), &root).unwrap();
    let win = engine_data::record_scenario_with_actions_game(
        &sc,
        &cfg(6, 2),
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 7 }),
        &root,
    )
    .unwrap();
    let lose = engine_data::record_scenario_with_actions_game(
        &sc,
        &cfg(8, 2),
        &[],
        Some(GameRunMeta { objective: true, status: "Lost".into(), ticks: 120 }),
        &root,
    )
    .unwrap();
    let store = engine_data::RunStore::new(&root);
    let ids = |f: &RunFilter| -> Vec<String> {
        store.list_runs_filtered(f).unwrap().into_iter().map(|m| m.run_id).collect()
    };
    assert_eq!(ids(&RunFilter::default()).len(), 3);
    assert_eq!(ids(&RunFilter { game_status: Some("Won".into()), ..Default::default() }), vec![win.manifest.run_id.clone()]);
    // Case-insensitive status.
    assert_eq!(ids(&RunFilter { game_status: Some("won".into()), ..Default::default() }), vec![win.manifest.run_id.clone()]);
    assert_eq!(ids(&RunFilter { game_status: Some("Running".into()), ..Default::default() }).len(), 0);
    let obj = ids(&RunFilter { objective_only: true, ..Default::default() });
    assert_eq!(obj.len(), 2);
    assert!(obj.contains(&win.manifest.run_id) && obj.contains(&lose.manifest.run_id));
    assert_eq!(ids(&RunFilter { min_ticks: Some(60), ..Default::default() }), vec![lose.manifest.run_id.clone()]);
    assert_eq!(ids(&RunFilter { max_ticks: Some(50), ..Default::default() }), vec![win.manifest.run_id.clone()]);
    assert_eq!(
        ids(&RunFilter { objective_only: true, max_ticks: Some(50), ..Default::default() }),
        vec![win.manifest.run_id.clone()]
    );
    assert!(ids(&RunFilter { min_ticks: Some(500), ..Default::default() }).is_empty());
    // Existing filters still work through the struct.
    let src = ids(&RunFilter { source: Some(engine_data::RunSource::Experiment), seed: Some(sc.seed), ..Default::default() });
    assert_eq!(src.len(), 3);
    assert!(!RunFilter::default().has_game_filters());
    assert!(RunFilter { objective_only: true, ..Default::default() }.has_game_filters());
    assert!(RunFilter::default().is_empty());
    let desc = RunFilter { game_status: Some("Lost".into()), min_ticks: Some(60), ..Default::default() }.describe();
    assert!(desc.contains("game_status=lost") && desc.contains("min_ticks=60"), "{desc}");
    let _ = plain;
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn store_overview_totals_breakdowns_and_games() {
    use engine_data::{GameRunMeta, RunSource};
    let root = temp_root("overview");
    let sc = demo();
    let plain_a = record_scenario(&sc, &cfg(4, 2), &root).unwrap(); // 3 records, experiment, tag suite=unit
    let mut manual = cfg(6, 2);
    manual.source = RunSource::Manual;
    manual.tags = vec!["b=2".to_string()];
    let plain_b = record_scenario(&sc, &manual, &root).unwrap(); // 4 records, manual
    let mut game_cfg = cfg(12, 2);
    game_cfg.source = RunSource::Policy;
    game_cfg.tags = vec!["suite=game".to_string()];
    let win = engine_data::record_scenario_with_actions_game(
        &sc,
        &game_cfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 7 }),
        &root,
    )
    .unwrap(); // 7 records
    let mut lose_cfg = cfg(14, 2);
    lose_cfg.source = RunSource::Policy;
    lose_cfg.tags = vec!["suite=game".to_string()];
    let lose = engine_data::record_scenario_with_actions_game(
        &sc,
        &lose_cfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Lost".into(), ticks: 120 }),
        &root,
    )
    .unwrap(); // 8 records
    create_dataset(&root, "ds", DatasetKind::Evaluation, &[win.manifest.run_id.clone(), lose.manifest.run_id.clone()], &[], "").unwrap();
    create_dataset(&root, "ds2", DatasetKind::Other, &[plain_a.manifest.run_id.clone()], &[], "").unwrap();
    // Minimal experiment manifest (as written by engine-sweep).
    let exp_dir = root.join("experiments").join("ov-exp");
    std::fs::create_dir_all(&exp_dir).unwrap();
    std::fs::write(
        exp_dir.join("manifest.toml"),
        "format_version = 1\nexperiment_id = \"ov-exp\"\nname = \"Overview exp\"\nbase_scenario = \"x\"\nbase_scenario_hash = \"0\"\nsteps = 10\nsample_every = 1\nstatus = \"completed\"\nvariant_count = 2\nvariants = []\nrun_ids = [\"a\", \"b\"]\n",
    )
    .unwrap();

    let o = engine_data::store_overview(&root).unwrap();
    assert!(!o.is_empty());
    assert_eq!(o.run_count, 4);
    assert_eq!(o.record_count_estimated, 3 + 4 + 7 + 8);
    assert_eq!(o.dataset_count, 2);
    assert_eq!(o.dataset_version_count, 2);
    assert_eq!(o.experiment_count, 1);
    assert_eq!(o.by_source.get("experiment"), Some(&1));
    assert_eq!(o.by_source.get("manual"), Some(&1));
    assert_eq!(o.by_source.get("policy"), Some(&2));
    assert_eq!(o.by_scenario.get("scenarios/demo.toml"), Some(&4));
    assert_eq!(o.distinct_seeds, 1);
    assert_eq!((o.seed_min, o.seed_max), (Some(sc.seed), Some(sc.seed)));
    assert_eq!((o.steps_min, o.steps_max), (Some(4), Some(14)));
    assert!((o.steps_median.unwrap() - 9.0).abs() < 1e-9);
    assert_eq!((o.entity_count_min, o.entity_count_max), (256, 256));
    assert_eq!(o.tags.get("suite=unit"), Some(&1));
    assert_eq!(o.tags.get("b=2"), Some(&1));
    assert_eq!(o.tags.get("suite=game"), Some(&2));
    let g = o.games.as_ref().expect("games summary");
    assert_eq!((g.runs, g.won, g.lost, g.running), (2, 1, 1, 0));
    assert!((g.win_rate - 0.5).abs() < 1e-6);
    assert!((g.avg_ticks - 63.5).abs() < 1e-6);
    assert_eq!(g.total_ticks, 127);
    assert_eq!(o.runs_with_game_meta, 2);
    assert_eq!(o.runs_with_action_script, 0);
    let ds = o.datasets.iter().find(|d| d.name == "ds").unwrap();
    assert_eq!((ds.latest_version, ds.run_count, ds.record_count), (1, 2, 15));
    assert_eq!(ds.versions, vec![1]);
    let ds2 = o.datasets.iter().find(|d| d.name == "ds2").unwrap();
    assert_eq!((ds2.latest_version, ds2.run_count, ds2.record_count), (1, 1, 3));
    assert_eq!(o.experiments.len(), 1);
    let e = &o.experiments[0];
    assert_eq!((e.experiment_id.as_str(), e.name.as_str(), e.status.as_str()), ("ov-exp", "Overview exp", "completed"));
    assert_eq!((e.variant_count, e.run_count), (2, 2));
    let json = o.to_json_pretty().unwrap();
    assert!(json.contains("\"run_count\": 4") && json.contains("\"games\"") && json.contains("\"datasets\""));

    // Empty store => zeros, no games, empty lists.
    let empty_root = root.join("empty");
    std::fs::create_dir_all(&empty_root).unwrap();
    let empty = engine_data::store_overview(&empty_root).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.run_count, 0);
    assert_eq!(empty.record_count_estimated, 0);
    assert_eq!(empty.dataset_count, 0);
    assert_eq!(empty.experiment_count, 0);
    assert!(empty.games.is_none());
    assert!(empty.datasets.is_empty() && empty.experiments.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn export_filtered_by_game_outcome() {
    use engine_data::{ExportFilter, GameRunMeta};
    let root = temp_root("export-game");
    let sc = demo();
    let plain = record_scenario(&sc, &cfg(4, 2), &root).unwrap(); // 3 records
    let mut wcfg = cfg(6, 2);
    wcfg.source = RunSource::Policy;
    let win = engine_data::record_scenario_with_actions_game(
        &sc,
        &wcfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 7 }),
        &root,
    )
    .unwrap(); // 4 records
    let mut lcfg = cfg(8, 2);
    lcfg.source = RunSource::Policy;
    let lose = engine_data::record_scenario_with_actions_game(
        &sc,
        &lcfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Lost".into(), ticks: 120 }),
        &root,
    )
    .unwrap(); // 5 records
    let (pid, wid, lid) = (
        plain.manifest.run_id.clone(),
        win.manifest.run_id.clone(),
        lose.manifest.run_id.clone(),
    );
    create_dataset(&root, "gm", DatasetKind::Evaluation, &[wid.clone(), lid.clone(), pid.clone()], &[], "").unwrap();

    let run_export = |filter: ExportFilter, file: &str| -> Result<engine_data::ExportSummary, engine_data::DataError> {
        engine_data::export_dataset_filtered(&root, "gm", 1, &filter, &root.join(file))
    };
    let check = |filter: ExportFilter, file: &str, expected: u64, only: &str| {
        let sum = run_export(filter, file).unwrap();
        assert_eq!(sum.line_count, expected, "{file}");
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert_eq!(text.lines().count() as u64, expected);
        assert!(text.lines().all(|l| l.contains(&format!("\"run_id\":\"{only}\""))), "{file}");
    };
    // Default export unchanged: all 12 records.
    let def = export_dataset(&root, "gm", 1, &root.join("all.jsonl")).unwrap();
    assert_eq!(def.line_count, 12);
    assert_eq!(
        engine_data::export_dataset_filtered(&root, "gm", 1, &ExportFilter::default(), &root.join("all2.jsonl")).unwrap().content_hash,
        def.content_hash
    );

    check(ExportFilter { game_status: Some("Won".into()), ..Default::default() }, "won.jsonl", 4, &wid);
    check(ExportFilter { game_status: Some("won".into()), ..Default::default() }, "won2.jsonl", 4, &wid);
    check(ExportFilter { game_status: Some("Lost".into()), ..Default::default() }, "lost.jsonl", 5, &lid);
    // objective_only => win + lose (9); plain (no game meta) excluded.
    let sum = run_export(ExportFilter { objective_only: true, ..Default::default() }, "obj.jsonl").unwrap();
    assert_eq!(sum.line_count, 9);
    // Combined game filters + split.
    let sum = engine_data::export_dataset_filtered(
        &root,
        "gm",
        1,
        &ExportFilter { split: Some("train".into()), game_status: Some("Won".into()), ..Default::default() },
        &root.join("train-won.jsonl"),
    )
    .unwrap();
    assert_eq!(sum.line_count, 4);
    check(ExportFilter { objective_only: true, max_ticks: Some(50), ..Default::default() }, "fast.jsonl", 4, &wid);
    check(ExportFilter { min_ticks: Some(60), ..Default::default() }, "slow.jsonl", 5, &lid);
    // No match / combined-empty errors are clear and name active filters.
    let err = run_export(ExportFilter { game_status: Some("Running".into()), ..Default::default() }, "none.jsonl").unwrap_err();
    assert!(err.message.contains("no records match") && err.message.contains("game_status=running"), "{err}");
    let err = run_export(
        ExportFilter { split: Some("val".into()), game_status: Some("Won".into()), ..Default::default() },
        "empty.jsonl",
    )
    .unwrap_err();
    assert!(err.message.contains("split=val") && err.message.contains("game_status=won"), "{err}");
    let err = run_export(ExportFilter { objective_only: true, min_ticks: Some(500), ..Default::default() }, "empty2.jsonl").unwrap_err();
    assert!(err.message.contains("objective_only") && err.message.contains("min_ticks=500"), "{err}");
    // AND with --run: lose run + game_status won => no records.
    let err = run_export(ExportFilter { run_id: Some(lid.clone()), game_status: Some("Won".into()), ..Default::default() }, "and.jsonl").unwrap_err();
    assert!(err.message.contains("no records match"), "{err}");
    // Invalid status rejected by the API too.
    let err = run_export(ExportFilter { game_status: Some("bogus".into()), ..Default::default() }, "bad.jsonl").unwrap_err();
    assert!(err.message.contains("unknown game status"), "{err}");
    // CSV honors game filters too (4 records * 256 entities + header).
    let csv = root.join("won.csv");
    let csum = engine_data::export_dataset_filtered(&root, "gm", 1, &ExportFilter { game_status: Some("Won".into()), ..Default::default() }, &csv).unwrap();
    assert_eq!(csum.line_count, 4 * 256);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn export_filtered_by_run_metadata() {
    use engine_data::{ExportFilter, GameRunMeta, RunSource};
    let root = temp_root("export-meta");
    let sc = demo();
    let mut c1 = cfg(4, 2);
    c1.source = RunSource::Experiment;
    c1.tags = vec!["suite=a".into(), "env=ci".into()];
    c1.scenario_path = "scenes/alpha.toml".into();
    let r1 = record_scenario(&sc, &c1, &root).unwrap(); // 3
    let mut c2 = cfg(6, 2);
    c2.source = RunSource::Manual;
    c2.tags = vec!["suite=b".into(), "env=ci".into()];
    c2.scenario_path = "scenes/beta.toml".into();
    let r2 = record_scenario(&sc, &c2, &root).unwrap(); // 4
    let mut sc7 = sc.clone();
    sc7.seed = 7;
    let mut c3 = cfg(4, 2);
    c3.source = RunSource::Experiment;
    c3.tags = vec!["suite=a".into()];
    c3.scenario_path = "scenes/alpha.toml".into();
    let r3 = record_scenario(&sc7, &c3, &root).unwrap(); // 3 (seed 7)
    let mut c4 = cfg(6, 2);
    c4.source = RunSource::Policy;
    c4.tags = vec!["suite=game".into()];
    c4.scenario_path = "scenes/alpha.toml".into();
    let r4 = engine_data::record_scenario_with_actions_game(
        &sc,
        &c4,
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 7 }),
        &root,
    )
    .unwrap(); // 4
    let ids = [&r1, &r2, &r3, &r4].map(|r| r.manifest.run_id.clone());
    create_dataset(&root, "md", DatasetKind::Evaluation, &ids, &[], "ok").unwrap();

    let ex = |f: ExportFilter, file: &str| engine_data::export_dataset_filtered(&root, "md", 1, &f, &root.join(file));
    let lines = |file: &str| std::fs::read_to_string(root.join(file)).unwrap().lines().count() as u64;
    assert_eq!(export_dataset(&root, "md", 1, &root.join("all.jsonl")).unwrap().line_count, 14);
    assert!(ExportFilter::default().is_default());

    // --source
    ex(ExportFilter { source: Some(RunSource::Experiment), ..Default::default() }, "src.jsonl").unwrap();
    assert_eq!(lines("src.jsonl"), 6);
    let text = std::fs::read_to_string(root.join("src.jsonl")).unwrap();
    assert!(text.lines().all(|l| l.contains(&format!("\"run_id\":\"{}\"", ids[0])) || l.contains(&format!("\"run_id\":\"{}\"", ids[2]))));
    // --tag (AND)
    ex(ExportFilter { tags: vec!["env=ci".into()], ..Default::default() }, "tag.jsonl").unwrap();
    assert_eq!(lines("tag.jsonl"), 7);
    ex(ExportFilter { tags: vec!["suite=a".into(), "env=ci".into()], ..Default::default() }, "tag2.jsonl").unwrap();
    assert_eq!(lines("tag2.jsonl"), 3);
    // --scenario substring
    ex(ExportFilter { scenario_substr: Some("alpha".into()), ..Default::default() }, "scen.jsonl").unwrap();
    assert_eq!(lines("scen.jsonl"), 10);
    // --seed
    ex(ExportFilter { seed: Some(7), ..Default::default() }, "seed.jsonl").unwrap();
    assert_eq!(lines("seed.jsonl"), 3);
    // Combinations with source/seed/game/split.
    ex(ExportFilter { source: Some(RunSource::Experiment), seed: Some(7), ..Default::default() }, "combo.jsonl").unwrap();
    assert_eq!(lines("combo.jsonl"), 3);
    ex(ExportFilter { source: Some(RunSource::Policy), game_status: Some("Won".into()), ..Default::default() }, "game.jsonl").unwrap();
    assert_eq!(lines("game.jsonl"), 4);
    engine_data::assign_run_split(&root, "md", &ids[1], "val").unwrap(); // v2
    let ex2 = |f: ExportFilter, file: &str| engine_data::export_dataset_filtered(&root, "md", 2, &f, &root.join(file));
    ex2(ExportFilter { split: Some("val".into()), source: Some(RunSource::Manual), ..Default::default() }, "splitval.jsonl").unwrap();
    assert_eq!(lines("splitval.jsonl"), 4);
    ex(ExportFilter { split: Some("val".into()), source: Some(RunSource::Sweep), ..Default::default() }, "empty1.jsonl").unwrap_err();
    // Error messages name filters; no split suffix for metadata-only empties.
    let err = ex(ExportFilter { tags: vec!["suite=zzz".into()], ..Default::default() }, "none.jsonl").unwrap_err();
    assert!(err.message.contains("tags=suite=zzz") && !err.message.contains("that split"), "{err}");
    let err = ex(ExportFilter { source: Some(RunSource::Experiment), game_status: Some("Won".into()), ..Default::default() }, "none2.jsonl").unwrap_err();
    assert!(err.message.contains("source=experiment") && err.message.contains("game_status=won"), "{err}");
    let err = ex2(ExportFilter { split: Some("val".into()), source: Some(RunSource::Sweep), ..Default::default() }, "none3.jsonl").unwrap_err();
    assert!(err.message.contains("split=val") && err.message.contains("source=sweep"), "{err}");
    // CSV honors metadata filters too: 4 records * 256 entities + header.
    let csv = root.join("manual.csv");
    ex(ExportFilter { source: Some(RunSource::Manual), ..Default::default() }, "manual.csv").unwrap();
    assert_eq!(std::fs::read_to_string(&csv).unwrap().lines().count() as u64, 4 * 256 + 1);
    // Source enum invalid values are not representable in the API; tag filters just match literally.
    assert!(ExportFilter { split: Some("train".into()), source: Some(RunSource::Experiment), ..Default::default() }.has_manifest_filters());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn diff_datasets_versions() {
    use engine_data::{GameRunMeta, RunSource, SliceRange};
    let root = temp_root("diff");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(4, 2), &root).unwrap(); // 3 recs
    let b = record_scenario(&sc, &cfg(6, 2), &root).unwrap(); // 4 recs
    let c = record_scenario(&sc, &cfg(8, 2), &root).unwrap(); // 5 recs
    let (aid, bid, cid) = (
        a.manifest.run_id.clone(),
        b.manifest.run_id.clone(),
        c.manifest.run_id.clone(),
    );
    create_dataset(&root, "ds", DatasetKind::Evaluation, &[aid.clone(), bid.clone()], &["x=1".into()], "n1").unwrap();
    engine_data::add_run_to_dataset(&root, "ds", &cid, "val", None).unwrap(); // v2
    engine_data::assign_run_split(&root, "ds", &aid, "test").unwrap(); // v3
    engine_data::set_member_slice(&root, "ds", &cid, Some(0), Some(2)).unwrap(); // v4
    engine_data::remove_run_from_dataset(&root, "ds", &bid).unwrap(); // v5
    engine_data::set_dataset_metadata(&root, "ds", Some(&["y=2".into()]), Some("n2"), Some("desc")).unwrap(); // v6

    let d = engine_data::diff_datasets(&root, "ds", 1, 2).unwrap();
    assert!(!d.identical);
    assert_eq!(d.runs_added, vec![cid.clone()]);
    assert!(d.runs_removed.is_empty() && d.split_changes.is_empty() && d.slice_changes.is_empty());
    assert!(!d.notes.changed && !d.description.changed && !d.kind_changed);
    assert_eq!((d.runs.from, d.runs.to, d.runs.delta), (2, 3, 1));
    assert_eq!((d.records.from, d.records.to, d.records.delta), (7, 12, 5));
    assert!(d.games.from.is_none() && d.games.to.is_none() && d.games.won_delta == 0);

    let d = engine_data::diff_datasets(&root, "ds", 2, 3).unwrap();
    assert_eq!(d.split_changes.len(), 1);
    assert_eq!(d.split_changes[0].run_id, aid);
    assert_eq!(d.split_changes[0].from, vec!["train".to_string()]);
    assert_eq!(d.split_changes[0].to, vec!["test".to_string()]);
    assert!(d.runs_added.is_empty() && d.runs_removed.is_empty() && d.slice_changes.is_empty());
    assert_eq!(d.records.delta, 0);

    let d = engine_data::diff_datasets(&root, "ds", 3, 4).unwrap();
    assert_eq!(d.slice_changes.len(), 1);
    assert_eq!(d.slice_changes[0].run_id, cid);
    assert_eq!(d.slice_changes[0].from, None);
    assert_eq!(
        d.slice_changes[0].to,
        Some(SliceRange { step_start: Some(0), step_end: Some(2) })
    );
    assert_eq!(d.records.delta, -3); // c: 5 records -> 2 (steps 0,2)
    assert!(d.split_changes.is_empty());

    let d = engine_data::diff_datasets(&root, "ds", 4, 5).unwrap();
    assert_eq!(d.runs_removed, vec![bid.clone()]);
    assert!(d.runs_added.is_empty() && d.split_changes.is_empty());
    assert_eq!((d.runs.from, d.runs.to, d.runs.delta), (3, 2, -1));
    assert_eq!(d.records.delta, -4);

    let d = engine_data::diff_datasets(&root, "ds", 5, 6).unwrap();
    assert_eq!(d.tag_diff.added, vec!["y=2".to_string()]);
    assert_eq!(d.tag_diff.removed, vec!["x=1".to_string()]);
    assert!(d.notes.changed && d.notes.from == "n1" && d.notes.to == "n2");
    assert!(d.description.changed && d.description.from.is_empty() && d.description.to == "desc");
    assert_eq!(d.runs.delta, 0);
    assert_eq!(d.records.delta, 0);

    let d = engine_data::diff_datasets(&root, "ds", 1, 6).unwrap();
    assert_eq!(d.runs_added, vec![cid.clone()]);
    assert_eq!(d.runs_removed, vec![bid.clone()]);
    assert_eq!(d.split_changes.len(), 1);
    assert_eq!(d.split_changes[0].run_id, aid);
    // c was added in v2 and sliced in v4, so it is not in the common set (no slice change).
    assert!(d.slice_changes.is_empty());
    assert_eq!(d.tag_diff.added, vec!["y=2".to_string()]);
    assert_eq!(d.tag_diff.removed, vec!["x=1".to_string()]);
    assert!(d.notes.changed && d.description.changed);
    assert_eq!(d.records.from, 7);
    assert_eq!(d.records.to, 3 + 2); // a + sliced c
    assert!(d.to_json_pretty().unwrap().contains("\"runs_added\""));

    // Identical: same version diffed against itself.
    let same = engine_data::diff_datasets(&root, "ds", 1, 1).unwrap();
    assert!(same.identical);
    assert!(same.runs_added.is_empty() && same.runs_removed.is_empty());
    assert!(same.split_changes.is_empty() && same.slice_changes.is_empty());
    assert!(same.tag_diff.added.is_empty() && !same.notes.changed);
    assert_eq!((same.runs.delta, same.records.delta), (0, 0));
    let same3 = engine_data::diff_datasets(&root, "ds", 3, 3).unwrap();
    assert!(same3.identical);

    // Game summary delta (none -> won run).
    let groot = temp_root("diff-game");
    let plain = record_scenario(&sc, &cfg(4, 2), &groot).unwrap();
    let mut wcfg = cfg(6, 2);
    wcfg.source = RunSource::Policy;
    let win = engine_data::record_scenario_with_actions_game(
        &sc,
        &wcfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 7 }),
        &groot,
    )
    .unwrap();
    create_dataset(&groot, "gd", DatasetKind::Evaluation, &[plain.manifest.run_id.clone()], &[], "").unwrap();
    engine_data::add_run_to_dataset(&groot, "gd", &win.manifest.run_id, "train", None).unwrap();
    let d = engine_data::diff_datasets(&groot, "gd", 1, 2).unwrap();
    assert!(d.games.from.is_none());
    assert_eq!(d.games.to.as_ref().map(|g| g.won), Some(1));
    assert_eq!((d.games.won_delta, d.games.lost_delta, d.games.running_delta), (1, 0, 0));
    assert!((d.games.win_rate_delta - 1.0).abs() < 1e-6);
    assert!((d.games.avg_ticks_delta - 7.0).abs() < 1e-6);
    assert!(!d.identical);

    // Unknown dataset / versions are errors.
    assert!(engine_data::diff_datasets(&root, "ds", 1, 99).is_err());
    assert!(engine_data::diff_datasets(&root, "missing", 1, 2).is_err());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&groot);
}

#[test]
fn export_step_range_filter() {
    use engine_data::{ExportFilter, GameRunMeta, RunSource};
    let root = temp_root("export-step");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(10, 1), &root).unwrap(); // steps 0..=10 => 11 recs
    let mut bcfg = cfg(10, 1);
    bcfg.source = RunSource::Policy;
    let b = engine_data::record_scenario_with_actions_game(
        &sc,
        &bcfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 5 }),
        &root,
    )
    .unwrap(); // steps 0..=10 => 11 recs
    let (aid, bid) = (a.manifest.run_id.clone(), b.manifest.run_id.clone());
    create_dataset(&root, "range", DatasetKind::Evaluation, &[aid.clone(), bid.clone()], &[], "").unwrap();
    engine_data::assign_run_split(&root, "range", &aid, "val").unwrap(); // v2: a in val, b in train

    let ex = |f: ExportFilter, file: &str| engine_data::export_dataset_filtered(&root, "range", 2, &f, &root.join(file));
    let steps_in = |file: &str| -> Vec<u64> {
        std::fs::read_to_string(root.join(file))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["step"].as_u64().unwrap())
            .collect()
    };
    // Default export unchanged: 22 records with all steps 0..=10.
    let all = export_dataset(&root, "range", 2, &root.join("all.jsonl")).unwrap();
    assert_eq!(all.line_count, 22);
    let base = ExportFilter::default();
    assert!(base.is_default() && !base.has_step_range());
    let rng = ExportFilter { start_step: Some(2), end_step: Some(4), ..Default::default() };
    assert!(!rng.is_default() && rng.has_step_range());

    // Inclusive step range 2..=4 on both runs => 6 records, all steps within range.
    let sum = ex(rng, "r2_4.jsonl").unwrap();
    assert_eq!(sum.line_count, 6);
    let steps = steps_in("r2_4.jsonl");
    assert_eq!(steps, vec![2, 3, 4, 2, 3, 4]);
    assert!(steps.iter().all(|s| (2..=4).contains(s)));

    // Boundaries: start only / end only.
    ex(ExportFilter { start_step: Some(10), ..Default::default() }, "start10.jsonl").unwrap();
    assert_eq!(steps_in("start10.jsonl"), vec![10, 10]);
    ex(ExportFilter { end_step: Some(0), ..Default::default() }, "end0.jsonl").unwrap();
    assert_eq!(steps_in("end0.jsonl"), vec![0, 0]);

    // Combined with split, game and source filters.
    ex(ExportFilter { split: Some("val".into()), start_step: Some(8), end_step: Some(10), ..Default::default() }, "val8_10.jsonl").unwrap();
    let steps = steps_in("val8_10.jsonl");
    assert_eq!(steps, vec![8, 9, 10]);
    let text = std::fs::read_to_string(root.join("val8_10.jsonl")).unwrap();
    assert!(text.lines().all(|l| l.contains(&aid)));
    ex(ExportFilter { game_status: Some("Won".into()), start_step: Some(0), end_step: Some(2), ..Default::default() }, "won0_2.jsonl").unwrap();
    let text = std::fs::read_to_string(root.join("won0_2.jsonl")).unwrap();
    assert_eq!(steps_in("won0_2.jsonl"), vec![0, 1, 2]);
    assert!(text.lines().all(|l| l.contains(&bid)));
    ex(ExportFilter { split: Some("train".into()), source: Some(RunSource::Policy), end_step: Some(0), ..Default::default() }, "train0.jsonl").unwrap();
    assert_eq!(steps_in("train0.jsonl"), vec![0]);

    // CSV honors the range: 6 records * 256 entities + header.
    let csv = root.join("range.csv");
    ex(ExportFilter { start_step: Some(2), end_step: Some(4), ..Default::default() }, "range.csv").unwrap();
    assert_eq!(std::fs::read_to_string(&csv).unwrap().lines().count() as u64, 6 * 256 + 1);

    // Empty range => clear error naming the step range.
    let err = ex(ExportFilter { start_step: Some(50), ..Default::default() }, "none.jsonl").unwrap_err();
    assert!(err.message.contains("no records match") && err.message.contains("start_step=50"), "{err}");
    let err = ex(ExportFilter { start_step: Some(11), end_step: Some(20), ..Default::default() }, "none2.jsonl").unwrap_err();
    assert!(err.message.contains("start_step=11") && err.message.contains("end_step=20"), "{err}");
    // start > end is rejected by the API too.
    let err = ex(ExportFilter { start_step: Some(9), end_step: Some(2), ..Default::default() }, "bad.jsonl").unwrap_err();
    assert!(err.message.contains("invalid step range"), "{err}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn verify_store_all() {
    let root = temp_root("verify-store");
    let sc = demo();
    let a = record_scenario(&sc, &cfg(4, 2), &root).unwrap();
    let b = record_scenario(&sc, &cfg(6, 2), &root).unwrap();
    let (aid, bid) = (a.manifest.run_id.clone(), b.manifest.run_id.clone());
    create_dataset(&root, "ds", DatasetKind::Evaluation, &[aid.clone(), bid.clone()], &[], "ok").unwrap();

    let rep = engine_data::verify_store(&root).unwrap();
    assert!(rep.ok, "{:?}", rep.runs.iter().chain(rep.datasets.iter()).map(|r| &r.problems).collect::<Vec<_>>());
    assert_eq!((rep.run_count, rep.run_ok, rep.run_failed), (2, 2, 0));
    assert_eq!((rep.dataset_count, rep.dataset_ok, rep.dataset_failed), (1, 1, 0));
    assert_eq!((rep.ok_count, rep.failed_count, rep.problem_count), (3, 0, 0));
    assert_eq!(rep.runs.len(), 2);
    assert_eq!(rep.datasets.len(), 1);
    assert!(rep.runs.iter().all(|r| r.ok) && rep.datasets[0].ok);
    assert!(rep.to_json_pretty().unwrap().contains("\"ok_count\": 3"));

    // Corrupt run A's data => run A fails and the dataset referencing it fails too.
    let data_a = root.join("runs").join(&aid).join("data.jsonl");
    let original = std::fs::read_to_string(&data_a).unwrap();
    std::fs::write(&data_a, format!("{original}garbage\n")).unwrap();
    let rep = engine_data::verify_store(&root).unwrap();
    assert!(!rep.ok);
    assert_eq!((rep.run_ok, rep.run_failed), (1, 1));
    assert_eq!((rep.dataset_ok, rep.dataset_failed), (0, 1));
    assert_eq!((rep.ok_count, rep.failed_count), (1, 2));
    let bad_run = rep.runs.iter().find(|r| r.run_id.as_deref() == Some(aid.as_str())).unwrap();
    assert!(!bad_run.ok);
    assert!(bad_run.problems.iter().any(|p| p.code == "data_hash"), "{:?}", bad_run.problems);
    assert!(rep.datasets[0].problems.iter().any(|p| p.code.starts_with("run:data_hash")), "{:?}", rep.datasets[0].problems);
    std::fs::write(&data_a, &original).unwrap();
    assert!(engine_data::verify_store(&root).unwrap().ok);

    // Malformed dataset manifest => failed item named for that dataset/version.
    let bad_dir = root.join("datasets").join("broken").join("v1");
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(bad_dir.join("manifest.toml"), "not = [ valid toml").unwrap();
    // Version dir without manifest.toml => failed item too.
    std::fs::create_dir_all(root.join("datasets").join("ds").join("v2")).unwrap();
    let rep = engine_data::verify_store(&root).unwrap();
    assert!(!rep.ok);
    assert_eq!(rep.dataset_count, 3);
    assert_eq!((rep.dataset_ok, rep.dataset_failed), (1, 2));
    let broken = rep.datasets.iter().find(|r| r.dataset.as_deref() == Some("broken")).unwrap();
    assert!(!broken.ok && broken.version == Some(1));
    assert!(broken.problems.iter().any(|p| p.code == "manifest"), "{:?}", broken.problems);
    let missing_manifest = rep.datasets.iter().find(|r| r.dataset.as_deref() == Some("ds") && r.version == Some(2)).unwrap();
    assert!(!missing_manifest.ok);
    assert!(missing_manifest.problems[0].message.contains("no manifest.toml"), "{:?}", missing_manifest.problems);

    // Empty store => OK with zero counts.
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let rep = engine_data::verify_store(&empty).unwrap();
    assert!(rep.ok);
    assert_eq!((rep.run_count, rep.dataset_count, rep.ok_count, rep.failed_count), (0, 0, 0, 0));
    assert_eq!(rep.problem_count, 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn manifest_event_action_totals_and_overview() {
    use engine_data::RunManifest;
    let root = temp_root("manifest-totals");
    // Events-only run: physics_demo.
    let phys_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/physics_demo.toml");
    let phys_sc = Scenario::load(phys_path).unwrap();
    let phys = record_scenario(&phys_sc, &cfg(120, 1), &root).unwrap();
    let phys_stats = engine_data::run_stats(&root, &phys.manifest.run_id).unwrap();
    assert!(phys_stats.event_count > 0);
    assert_eq!(phys.manifest.events_total, Some(phys_stats.event_count));
    assert_eq!(phys.manifest.events_by_kind, phys_stats.event_counts);
    assert!(phys.manifest.actions_total.is_none() && phys.manifest.actions_by_kind.is_empty());
    let ptoml = phys.manifest.to_toml_string().unwrap();
    assert!(ptoml.contains(&format!("events_total = {}", phys_stats.event_count)), "{ptoml}");
    assert!(ptoml.contains("events_by_kind"), "{ptoml}");
    assert!(!ptoml.contains("actions_total"), "{ptoml}");
    assert!(engine_data::verify_run(&root, &phys.manifest.run_id).unwrap().ok);

    // Actions-only run: static particle + 3 scripted actions (no wall events).
    let act_sc = Scenario::from_toml_str(
        "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.0, 0.0, 0.0]\nparams = { size = 0.05 }\n",
    )
    .unwrap();
    let actions = engine_data::parse_action_script(
        "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.5, 0.2, 0.0]}}\n\
         {\"step\": 2, \"action\": {\"kind\": \"set_speed\", \"entity\": 0, \"speed\": 0.3}}\n\
         {\"step\": 4, \"action\": {\"kind\": \"set_velocity_component\", \"entity\": 0, \"axis\": \"x\", \"value\": -0.5}}\n",
    )
    .unwrap();
    let act = engine_data::record_scenario_with_actions(&act_sc, &cfg(6, 2), &actions, &root).unwrap();
    let act_stats = engine_data::run_stats(&root, &act.manifest.run_id).unwrap();
    assert_eq!(act_stats.event_count, 0, "short slow run should have no wall events");
    assert_eq!(act.manifest.events_total, None);
    assert!(act.manifest.events_by_kind.is_empty());
    assert_eq!(act.manifest.actions_total, Some(act_stats.action_count));
    assert_eq!(act.manifest.actions_by_kind, act_stats.action_counts);
    assert_eq!(act.manifest.actions_total, Some(3));
    let atoml = act.manifest.to_toml_string().unwrap();
    assert!(atoml.contains("actions_total = 3") && atoml.contains("actions_by_kind"), "{atoml}");
    assert!(!atoml.contains("events_total"), "{atoml}");
    assert!(engine_data::verify_run(&root, &act.manifest.run_id).unwrap().ok);

    // Plain run with no events/actions: no total fields at all, manifest round-trips.
    let plain = record_scenario(&act_sc, &cfg(4, 1), &root).unwrap();
    assert!(plain.manifest.events_total.is_none() && plain.manifest.actions_total.is_none());
    assert!(plain.manifest.events_by_kind.is_empty() && plain.manifest.actions_by_kind.is_empty());
    let pltoml = plain.manifest.to_toml_string().unwrap();
    for k in ["events_total", "actions_total", "events_by_kind", "actions_by_kind"] {
        assert!(!pltoml.contains(k), "zero-total manifest must omit {k}:\n{pltoml}");
    }
    assert_eq!(RunManifest::from_toml_str(&pltoml).unwrap(), plain.manifest);

    // Overview sums manifest totals without record scans.
    let ov = engine_data::store_overview(&root).unwrap();
    assert_eq!(ov.run_count, 3);
    assert_eq!(ov.events_total, phys_stats.event_count);
    assert_eq!(ov.events_by_kind, phys_stats.event_counts);
    assert_eq!(ov.actions_total, act_stats.action_count);
    assert_eq!(ov.actions_by_kind, act_stats.action_counts);
    assert_eq!(ov.runs_without_totals, 1);
    assert!(ov.to_json_pretty().unwrap().contains("\"events_total\""));

    // Old manifest without summary fields parses and overview handles it.
    let old_root = root.join("old");
    let old_run = record_scenario(&phys_sc, &cfg(120, 1), &old_root).unwrap();
    let mut old_manifest = old_run.manifest.clone();
    old_manifest.events_total = None;
    old_manifest.events_by_kind.clear();
    old_manifest.actions_total = None;
    old_manifest.actions_by_kind.clear();
    let old_toml = old_manifest.to_toml_string().unwrap();
    assert!(!old_toml.contains("events_total") && !old_toml.contains("actions_total"));
    std::fs::write(
        old_root.join("runs").join(&old_manifest.run_id).join("manifest.toml"),
        &old_toml,
    )
    .unwrap();
    let reparsed = RunManifest::from_toml_str(&old_toml).unwrap();
    assert_eq!(reparsed.events_total, None);
    assert!(engine_data::verify_run(&old_root, &old_manifest.run_id).unwrap().ok);
    let old_ov = engine_data::store_overview(&old_root).unwrap();
    assert_eq!(old_ov.run_count, 1);
    assert_eq!(old_ov.events_total, 0);
    assert!(old_ov.events_by_kind.is_empty());
    assert_eq!(old_ov.actions_total, 0);
    assert_eq!(old_ov.runs_without_totals, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn run_type_serialization_recorder_and_manifest_bytes() {
    use engine_data::{
        GameRunMeta, RunManifest, RunType, record_in_memory_with_actions,
        record_in_memory_with_actions_game, record_scenario_with_actions_game,
    };

    assert_eq!(RunType::default(), RunType::Simulation);
    assert_eq!(RunType::parse("simulation"), Some(RunType::Simulation));
    assert_eq!(RunType::parse("sim"), Some(RunType::Simulation));
    assert_eq!(RunType::parse("game"), Some(RunType::Game));
    assert_eq!(RunType::parse("bogus"), None);
    assert!(RunType::Simulation.is_simulation());
    assert!(!RunType::Game.is_simulation());

    let sc = demo();
    let config = cfg(4, 2);
    let (sim_m, sim_recs, sim_data) = record_in_memory(&sc, &config).unwrap();
    let (sim_a, _, _) = record_in_memory_with_actions(&sc, &config, &[]).unwrap();
    assert_eq!(sim_m.run_type, RunType::Simulation);
    assert_eq!(sim_m, sim_a);
    // Default simulation serialization omits run_type entirely and round-trips.
    let sim_toml = sim_m.to_toml_string().unwrap();
    assert!(!sim_toml.contains("run_type"), "simulation manifest must omit run_type:\n{sim_toml}");
    let sim_back = RunManifest::from_toml_str(&sim_toml).unwrap();
    assert_eq!(sim_back, sim_m);
    assert_eq!(sim_back.run_type, RunType::Simulation);
    assert_eq!(sim_m.to_toml_string().unwrap(), sim_toml, "manifest bytes deterministic");

    // Game recorder wrapper marks the manifest game; metadata/type do not alter data or run id.
    let meta = GameRunMeta { objective: true, status: "Running".into(), ticks: 4 };
    let (game_m, game_recs, game_data) =
        record_in_memory_with_actions_game(&sc, &config, &[], Some(meta.clone())).unwrap();
    assert_eq!(game_m.run_type, RunType::Game);
    assert_eq!(game_m.run_id, sim_m.run_id, "run_type must not change run id");
    assert_eq!(game_data, sim_data, "run_type must not change data bytes");
    assert_eq!(game_recs, sim_recs);
    let game_toml = game_m.to_toml_string().unwrap();
    assert!(game_toml.contains("run_type = \"game\""), "{game_toml}");
    let game_back = RunManifest::from_toml_str(&game_toml).unwrap();
    assert_eq!(game_back, game_m);
    assert_eq!(game_back.run_type, RunType::Game);
    assert_eq!(game_m.to_toml_string().unwrap(), game_toml, "game manifest bytes deterministic");
    // Stripping run_type reproduces the default-simulation parse path.
    let stripped = game_toml.replace("run_type = \"game\"\n", "");
    let stripped_back = RunManifest::from_toml_str(&stripped).unwrap();
    assert_eq!(stripped_back.run_type, RunType::Simulation);

    // On-disk wrappers persist the same types.
    let root = temp_root("run-type");
    let sim = record_scenario(&sc, &cfg(4, 2), &root).unwrap();
    let mut gcfg = cfg(6, 2);
    gcfg.source = RunSource::Policy;
    let game = record_scenario_with_actions_game(&sc, &gcfg, &[], Some(meta), &root).unwrap();
    let store = RunStore::new(&root);
    assert_eq!(store.load_manifest(&sim.manifest.run_id).unwrap().run_type, RunType::Simulation);
    assert_eq!(store.load_manifest(&game.manifest.run_id).unwrap().run_type, RunType::Game);
    let sim_disk = std::fs::read_to_string(root.join("runs").join(&sim.manifest.run_id).join(MANIFEST_FILE)).unwrap();
    let game_disk = std::fs::read_to_string(root.join("runs").join(&game.manifest.run_id).join(MANIFEST_FILE)).unwrap();
    assert!(!sim_disk.contains("run_type"), "{sim_disk}");
    assert!(game_disk.contains("run_type = \"game\""), "{game_disk}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn run_type_filters_dataset_coverage_and_overview() {
    use engine_data::{
        ExportFilter, GameRunMeta, RunFilter, RunType, dataset_coverage, record_scenario_with_actions_game,
        run_stats, store_overview,
    };

    let root = temp_root("run-type-filters");
    let sc = demo();
    let sim = record_scenario(&sc, &cfg(4, 2), &root).unwrap(); // 3 records
    let mut gcfg = cfg(6, 2);
    gcfg.source = RunSource::Policy;
    let game = record_scenario_with_actions_game(
        &sc,
        &gcfg,
        &[],
        Some(GameRunMeta { objective: true, status: "Running".into(), ticks: 6 }),
        &root,
    )
    .unwrap(); // 4 records
    let (sim_id, game_id) = (sim.manifest.run_id.clone(), game.manifest.run_id.clone());
    assert_ne!(sim_id, game_id);

    // RunFilter type matching + describe/is_empty semantics.
    let store = RunStore::new(&root);
    let ids = |f: &RunFilter| -> Vec<String> {
        store.list_runs_filtered(f).unwrap().into_iter().map(|m| m.run_id).collect()
    };
    assert_eq!(ids(&RunFilter::default()).len(), 2);
    let f_game = RunFilter { run_type: Some(RunType::Game), ..Default::default() };
    let f_sim = RunFilter { run_type: Some(RunType::Simulation), ..Default::default() };
    assert_eq!(ids(&f_game), vec![game_id.clone()]);
    assert_eq!(ids(&f_sim), vec![sim_id.clone()]);
    assert!(!f_game.is_empty() && !f_sim.is_empty());
    assert!(!f_game.has_game_filters(), "type is run metadata, not outcome metadata");
    assert!(f_game.describe().contains("type=game"), "{}", f_game.describe());
    assert!(f_sim.describe().contains("type=simulation"), "{}", f_sim.describe());

    // Dataset over both runs: coverage and stats expose run types.
    create_dataset(&root, "mix", DatasetKind::Evaluation, &[sim_id.clone(), game_id.clone()], &[], "").unwrap();
    let cov = dataset_coverage(&root, "mix", 1).unwrap();
    assert_eq!(cov.run_types.get("simulation"), Some(&1));
    assert_eq!(cov.run_types.get("game"), Some(&1));
    assert!(cov.to_json_pretty().unwrap().contains("\"run_types\""));
    assert_eq!(run_stats(&root, &sim_id).unwrap().run_type, RunType::Simulation);
    assert_eq!(run_stats(&root, &game_id).unwrap().run_type, RunType::Game);

    // ExportFilter type matching + describe/is_default/has_manifest_filters.
    let ex = |f: ExportFilter, file: &str| engine_data::export_dataset_filtered(&root, "mix", 1, &f, &root.join(file));
    let lines = |file: &str| std::fs::read_to_string(root.join(file)).unwrap().lines().count() as u64;
    let eg = ExportFilter { run_type: Some(RunType::Game), ..Default::default() };
    let es = ExportFilter { run_type: Some(RunType::Simulation), ..Default::default() };
    assert!(!eg.is_default() && eg.has_manifest_filters() && !eg.has_game_filters());
    assert!(eg.describe().contains("type=game"), "{}", eg.describe());
    assert!(es.describe().contains("type=simulation"), "{}", es.describe());
    ex(eg, "game.jsonl").unwrap();
    assert_eq!(lines("game.jsonl"), 4);
    let gtext = std::fs::read_to_string(root.join("game.jsonl")).unwrap();
    assert!(gtext.lines().all(|l| l.contains(&format!("\"run_id\":\"{game_id}\""))));
    ex(es, "sim.jsonl").unwrap();
    assert_eq!(lines("sim.jsonl"), 3);
    let stext = std::fs::read_to_string(root.join("sim.jsonl")).unwrap();
    assert!(stext.lines().all(|l| l.contains(&format!("\"run_id\":\"{sim_id}\""))));
    // Combined type + source filter.
    ex(ExportFilter { run_type: Some(RunType::Game), source: Some(RunSource::Policy), ..Default::default() }, "combo.jsonl").unwrap();
    assert_eq!(lines("combo.jsonl"), 4);
    let err = ex(
        ExportFilter { run_type: Some(RunType::Game), source: Some(RunSource::Experiment), ..Default::default() },
        "none.jsonl",
    )
    .unwrap_err();
    assert!(err.message.contains("type=game") && err.message.contains("source=experiment"), "{err}");

    // Overview counts by run_type (text + JSON).
    let ov = store_overview(&root).unwrap();
    assert_eq!(ov.runs_by_type.get("simulation"), Some(&1));
    assert_eq!(ov.runs_by_type.get("game"), Some(&1));
    assert_eq!(ov.runs_by_type.len(), 2);
    let json = ov.to_json_pretty().unwrap();
    assert!(json.contains("\"runs_by_type\""), "{json}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn analysis_export_snapshot_fields_files_and_lifecycle() {
    use engine_data::{
        GameRunMeta, RunSource, analysis_export_dir, analysis_exports_root,
        assign_run_split, export_for_analysis, export_for_analysis_at,
        list_analysis_exports, remove_analysis_export,
    };
    let root = temp_root("analysis-export");
    let sc = demo();
    let win_meta = GameRunMeta { objective: true, status: "Won".to_string(), ticks: 7 };
    let win = engine_data::record_scenario_with_actions_game(&sc, &cfg(6, 2), &[], Some(win_meta), &root).unwrap();
    let mut lose_cfg = cfg(10, 2);
    lose_cfg.source = RunSource::Policy;
    let lose_meta = GameRunMeta { objective: true, status: "Lost".to_string(), ticks: 120 };
    let lose = engine_data::record_scenario_with_actions_game(&sc, &lose_cfg, &[], Some(lose_meta), &root).unwrap();
    create_dataset(
        &root,
        "game-eval",
        DatasetKind::Evaluation,
        &[win.manifest.run_id.clone(), lose.manifest.run_id.clone()],
        &["domain=game".to_string()],
        "eval",
    )
    .unwrap();
    let v2 = assign_run_split(&root, "game-eval", &lose.manifest.run_id, "val").unwrap();
    assert_eq!(v2.version, 2);
    assert_eq!(v2.stats.split_record_counts.get("train"), Some(&4)); // steps 0,2,4,6
    assert_eq!(v2.stats.split_record_counts.get("val"), Some(&6)); // steps 0,2,4,6,8,10

    // Missing dataset / version errors are clear.
    let err = export_for_analysis_at(&root, "missing", 1, 0).unwrap_err();
    assert!(err.message.contains("missing"), "{err}");
    let err = export_for_analysis_at(&root, "game-eval", 99, 0).unwrap_err();
    assert!(err.message.contains("v99") || err.message.contains("version"), "{err}");

    // Deterministic export writes ONLY the small reference marker.
    let res = export_for_analysis_at(&root, "game-eval", 2, 0).unwrap();
    assert!(!res.replaced);
    assert_eq!(res.dir, analysis_export_dir(&root, "game-eval", 2));
    assert_eq!(res.dir, analysis_exports_root(&root).join("game-eval/v2"));
    let entries: Vec<String> = std::fs::read_dir(&res.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["manifest.json".to_string()]);
    for legacy in ["coverage.json", "stats.json", "records.jsonl"] {
        assert!(!res.dir.join(legacy).exists(), "legacy {legacy} copied");
    }
    let marker_text = std::fs::read_to_string(res.dir.join("manifest.json")).unwrap();
    let marker: engine_data::AnalysisRef = serde_json::from_str(&marker_text).unwrap();
    assert_eq!(marker.schema, engine_data::ANALYSIS_REF_SCHEMA);
    assert_eq!(marker.schema, "engine-analysis-ref/v1");
    assert_eq!(marker.name, "game-eval");
    assert_eq!(marker.version, 2);
    assert_eq!(marker.exported_unix, 0);
    assert!(marker_text.contains("\"schema\": \"engine-analysis-ref/v1\""), "{marker_text}");
    let s = &res.snapshot;
    assert_eq!((s.name.as_str(), s.version, s.kind.as_str()), ("game-eval", 2, "evaluation"));
    assert_eq!(s.runs, 2);
    assert_eq!(s.records, 10);
    assert!(s.bytes > 0);
    let recs = engine_data::analysis_export_records(&root, "game-eval", 2).unwrap();
    assert_eq!(recs.len() as u64, s.records);
    assert_eq!(s.exported_unix, 0);
    assert_eq!(s.outcome.get("Won"), Some(&1));
    assert_eq!(s.outcome.get("Lost"), Some(&1));
    assert_eq!(s.win_rate, Some(0.5));
    assert_eq!(s.sources.get("experiment"), Some(&1));
    assert_eq!(s.sources.get("policy"), Some(&1));
    assert_eq!(s.splits.get("train"), Some(&4));
    assert_eq!(s.splits.get("val"), Some(&6));
    assert_eq!(s.run_types.get("game"), Some(&2));
    assert_eq!(s.field_ranges.len(), 7);
    let (px_lo, px_hi) = s.field_ranges["px"];
    assert!(px_lo <= px_hi && px_hi > px_lo, "px range {px_lo}..{px_hi}");
    let (sp_lo, sp_hi) = s.field_ranges["speed"];
    assert!(sp_lo >= 0.0 && sp_hi > sp_lo, "speed range {sp_lo}..{sp_hi}");
    // AnalysisSnapshot keeps its stable JSON field names for the app.
    let snap_json = serde_json::to_string(s).unwrap();
    let parsed: engine_data::AnalysisSnapshot = serde_json::from_str(&snap_json).unwrap();
    assert_eq!(&parsed, s);
    for key in ["\"name\"", "\"version\"", "\"kind\"", "\"runs\"", "\"records\"", "\"bytes\"",
                "\"exported_unix\"", "\"outcome\"", "\"win_rate\"", "\"sources\"", "\"splits\"",
                "\"run_types\"", "\"field_ranges\""] {
        assert!(snap_json.contains(key), "missing {key} in {snap_json}");
    }
    // Missing export/records errors are clear.
    let err = engine_data::analysis_export_records(&root, "game-eval", 1).unwrap_err();
    assert!(err.message.contains("reference marker"), "{err}");
    let err = engine_data::analysis_export_records(&root, "nope", 1).unwrap_err();
    assert!(err.message.contains("nope"), "{err}");

    // Re-export is byte-identical at exported_unix=0 and removes legacy copies.
    let legacy_dir = analysis_export_dir(&root, "game-eval", 2);
    std::fs::write(legacy_dir.join("records.jsonl"), "old\n").unwrap();
    std::fs::write(legacy_dir.join("stats.json"), "{}").unwrap();
    let res2 = export_for_analysis_at(&root, "game-eval", 2, 0).unwrap();
    assert!(res2.replaced);
    assert!(!legacy_dir.join("records.jsonl").exists());
    assert!(!legacy_dir.join("stats.json").exists());
    assert_eq!(std::fs::read_to_string(legacy_dir.join("manifest.json")).unwrap(), marker_text);

    // Wall-clock variant stamps a real unix time and still writes marker only.
    let res3 = export_for_analysis(&root, "game-eval", 2).unwrap();
    assert!(res3.replaced && res3.snapshot.exported_unix > 1_000_000_000);
    let entries: Vec<String> = std::fs::read_dir(&res3.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["manifest.json".to_string()]);

    // Listing resolves markers against stored datasets; filters are caller-side.
    let listed = list_analysis_exports(&root);
    assert_eq!(listed, vec![res3.snapshot.clone()]);
    let v1 = export_for_analysis_at(&root, "game-eval", 1, 0).unwrap();
    let listed = list_analysis_exports(&root);
    assert_eq!(listed.iter().map(|x| x.version).collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(listed[0], v1.snapshot);

    // A marker whose referenced dataset version is gone is skipped on list and
    // errors clearly when records are requested.
    let ds_v2 = engine_data::dataset_manifest_path(&root, "game-eval", 2);
    std::fs::remove_dir_all(ds_v2.parent().unwrap()).unwrap();
    let listed = list_analysis_exports(&root);
    assert_eq!(listed, vec![v1.snapshot.clone()]);
    let err = engine_data::analysis_export_records(&root, "game-eval", 2).unwrap_err();
    assert!(err.message.contains("game-eval") && err.message.contains("v2"), "{err}");
    std::fs::remove_dir_all(analysis_export_dir(&root, "game-eval", 2)).unwrap();

    // Remove deletes the marker dir; listing updates.
    remove_analysis_export(&root, "game-eval", 1).unwrap();
    assert!(!analysis_export_dir(&root, "game-eval", 1).exists());
    assert!(list_analysis_exports(&root).is_empty());
    remove_analysis_export(&root, "game-eval", 99).unwrap(); // absent is a no-op
    let _ = std::fs::remove_dir_all(&root);
}
