use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_headless"))
}

fn demo_path() -> String {
    format!("{}/../../scenarios/demo.toml", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn schema_subcommand_prints_schema() {
    let out = bin().arg("schema").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("kinds.particle"), "{text}");
    assert!(text.contains("spawn"), "{text}");
}

#[test]
fn check_accepts_demo_and_rejects_bad_file() {
    let ok = bin().arg("check").arg(demo_path()).output().unwrap();
    assert!(ok.status.success(), "{:?}", String::from_utf8(ok.stdout));
    let text = String::from_utf8(ok.stdout).unwrap();
    assert!(text.contains("OK") && text.contains("256 entities"), "{text}");

    let bad = std::env::temp_dir().join(format!("headless-bad-{}.toml", std::process::id()));
    std::fs::write(
        &bad,
        "seed = 1\n[[entities]]\nkind = \"ghost\"\nposition = [0, 0, 0]\n",
    )
    .unwrap();
    let out = bin().arg("check").arg(&bad).output().unwrap();
    assert!(!out.status.success(), "invalid scenario must exit non-zero");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("entities[0].kind"), "{text}");
    let _ = std::fs::remove_file(&bad);
}

#[test]
fn run_is_deterministic_and_legacy_flags_still_work() {
    let a = bin().arg("run").arg(demo_path()).args(["--steps", "30"]).output().unwrap();
    let b = bin().arg("run").arg(demo_path()).args(["--steps", "30"]).output().unwrap();
    assert!(a.status.success());
    let ta = String::from_utf8(a.stdout).unwrap();
    let tb = String::from_utf8(b.stdout).unwrap();
    let hash = |s: &str| s.split("\"final_state_hash\":\"").nth(1).unwrap()[..16].to_string();
    assert_eq!(hash(&ta), hash(&tb));
    assert!(ta.contains("\"sim_tick\":30"), "{ta}");

    let legacy = bin().args(["--seed", "42", "--steps", "10", "--policy", "none"]).output().unwrap();
    assert!(legacy.status.success());
    assert!(String::from_utf8(legacy.stdout).unwrap().contains("\"final_state_hash\""));
}

#[test]
fn data_record_runs_dataset_cli_flow() {
    let root = std::env::temp_dir().join(format!("headless-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let rec = bin()
        .arg("record")
        .arg(demo_path())
        .arg("--out")
        .arg(&root)
        .args(["--steps", "12", "--sample", "4", "--source", "experiment", "--tag", "suite=cli"])
        .output()
        .unwrap();
    assert!(rec.status.success(), "{:?}", String::from_utf8_lossy(&rec.stdout));
    let rec_text = String::from_utf8(rec.stdout).unwrap();
    assert!(rec_text.contains("\"samples\":4"), "{rec_text}");
    assert!(rec_text.contains("\"entity_count\":256"), "{rec_text}");
    let run_id = rec_text
        .split("\"run_id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    assert!(run_id.starts_with("run-"), "{run_id}");

    // Deterministic re-record yields the same run id.
    let rec2 = bin()
        .arg("record")
        .arg(demo_path())
        .arg("--out")
        .arg(&root)
        .args(["--steps", "12", "--sample", "4", "--source", "experiment", "--tag", "suite=cli"])
        .output()
        .unwrap();
    assert!(rec2.status.success());
    assert!(String::from_utf8(rec2.stdout).unwrap().contains(&run_id));

    let runs = bin().arg("runs").arg(&root).output().unwrap();
    assert!(runs.status.success());
    let runs_text = String::from_utf8(runs.stdout).unwrap();
    assert_eq!(runs_text.lines().count(), 1, "{runs_text}");
    assert!(runs_text.contains(&run_id) && runs_text.contains("steps=12"), "{runs_text}");

    let create = bin()
        .args(["dataset", "create"])
        .arg(&root)
        .args(["--name", "cli-set", "--kind", "rl_transitions", "--from-run", &run_id])
        .output()
        .unwrap();
    assert!(create.status.success(), "{:?}", String::from_utf8_lossy(&create.stdout));
    let create_text = String::from_utf8(create.stdout).unwrap();
    assert!(create_text.contains("created cli-set v1"), "{create_text}");
    assert!(create_text.contains("4 records"), "{create_text}");

    let out = root.join("cli-set.jsonl");
    let export = bin()
        .args(["dataset", "export"])
        .arg(&root)
        .args(["--name", "cli-set", "--version", "1", "--out"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(export.status.success(), "{:?}", String::from_utf8_lossy(&export.stdout));
    let export_text = String::from_utf8(export.stdout).unwrap();
    assert!(export_text.contains("4 lines"), "{export_text}");
    assert_eq!(std::fs::read_to_string(&out).unwrap().lines().count(), 4);

    // Invalid scenario in record exits non-zero.
    let bad = root.join("bad.toml");
    std::fs::write(&bad, "seed = 1\n[[entities]]\nkind = \"ghost\"\nposition = [0,0,0]\n").unwrap();
    let bad_rec = bin().arg("record").arg(&bad).arg("--out").arg(&root).output().unwrap();
    assert!(!bad_rec.status.success());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn run_evaluates_asserts_with_exit_codes() {
    let dir = std::env::temp_dir().join(format!("headless-asserts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = "seed = 42\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n";

    let ok = dir.join("ok.toml");
    std::fs::write(
        &ok,
        format!("{base}[[asserts]]\nstep = 20\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1\n"),
    )
    .unwrap();
    let out = bin().arg("run").arg(&ok).args(["--steps", "5"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("assert[0] PASS step=20 entity_count eq"), "{text}");
    assert!(text.contains("asserts: 1/1 passed"), "{text}");
    assert!(text.contains("\"asserts_passed\":true"), "{text}");
    // Assert beyond --steps is stepped to and evaluated at its declared step.
    assert!(text.contains("evaluated to tick 20"), "{text}");
    // Existing JSON hash fields still present.
    assert!(text.contains("\"final_state_hash\":\"") && text.contains("\"sim_tick\":5"), "{text}");

    let bad = dir.join("bad.toml");
    std::fs::write(
        &bad,
        format!("{base}[[asserts]]\nstep = 5\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 5\n"),
    )
    .unwrap();
    let out = bin().arg("run").arg(&bad).args(["--steps", "5"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("assert[0] FAIL step=5 entity_count eq"), "{text}");
    assert!(text.contains("expected=5.000000 actual=1.000000"), "{text}");
    assert!(text.contains("\"asserts_failed\":1"), "{text}");

    let out = bin()
        .arg("run")
        .arg(&bad)
        .args(["--steps", "5", "--no-asserts"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("assert[0]"), "{text}");
    assert!(text.contains("\"asserts_skipped\":true"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stats_subcommand_reports_run_and_dataset() {
    let root = std::env::temp_dir().join(format!("headless-stats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let rec = bin()
        .arg("record")
        .arg(demo_path())
        .arg("--out")
        .arg(&root)
        .args(["--steps", "8", "--sample", "2", "--source", "experiment"])
        .output()
        .unwrap();
    assert!(rec.status.success());
    let rec_text = String::from_utf8(rec.stdout).unwrap();
    let run_id = rec_text.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();

    let out = bin().arg("stats").arg(&root).args(["--run", &run_id]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(&format!("run {run_id}")), "{text}");
    assert!(text.contains("entity_count min=256 max=256"), "{text}");
    let json_part = text.split("\njson:\n").nth(1).expect("json section");
    let v: serde_json::Value = serde_json::from_str(json_part).unwrap();
    assert_eq!(v["run_id"], run_id.as_str());
    assert_eq!(v["sample_count"], 5);
    assert_eq!(v["step_min"], 0);
    assert_eq!(v["step_max"], 8);
    assert_eq!(v["entity_count_min"], 256);
    assert!(v["entity_fields"]["px"]["min"].is_number());
    assert_eq!(v["mean_speed"]["count"], 5);

    let create = bin()
        .args(["dataset", "create"])
        .arg(&root)
        .args(["--name", "st", "--kind", "rl_transitions", "--from-run", &run_id])
        .output()
        .unwrap();
    assert!(create.status.success());
    let out = bin()
        .arg("stats")
        .arg(&root)
        .args(["--dataset", "st", "--version", "1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("dataset st v1"), "{text}");
    let json_part = text.split("\njson:\n").nth(1).expect("json section");
    let v: serde_json::Value = serde_json::from_str(json_part).unwrap();
    assert_eq!(v["name"], "st");
    assert_eq!(v["kind"], "rl_transitions");
    assert_eq!(v["record_count"], 5);
    assert_eq!(v["run_count"], 1);
    assert_eq!(v["splits"]["train"]["record_count"], 5);
    assert_eq!(v["seeds"][0], 41);

    // After dataset creation, run stats attaches dataset context.
    let out = bin().arg("stats").arg(&root).args(["--run", &run_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("dataset st v1 [train]"), "{text}");

    // Clear errors / exit codes.
    let bad = bin().arg("stats").arg(&root).args(["--run", "nope"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8(bad.stdout).unwrap().contains("STATS FAILED: unknown run"));
    let bad = bin().arg("stats").arg(&root).args(["--dataset", "nope"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    let bad = bin().arg("stats").arg(&root).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sweep_subcommand_runs_experiment_deterministically() {
    let root = std::env::temp_dir().join(format!("headless-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(
        &exp,
        "id = \"cli-sweep\"\nname = \"CLI sweep\"\nbase = \"demo.toml\"\nsteps = 12\nsample_every = 4\ntags = [\"cli\"]\n[sweep]\nseed = [1, 2]\n",
    )
    .unwrap();
    let store = root.join("store");
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let manifest_path = store.join("experiments").join("cli-sweep").join("manifest.toml");
    assert!(manifest_path.is_file(), "manifest at {}", manifest_path.display());
    assert!(text.contains("experiment cli-sweep"), "{text}");
    assert!(text.contains("status=completed"), "{text}");
    assert!(text.contains("variants=2"), "{text}");
    assert!(text.contains(&format!("manifest={}", manifest_path.display())), "{text}");
    assert_eq!(text.lines().filter(|l| l.contains("variant[")).count(), 2, "{text}");
    assert!(text.contains("seed=1") && text.contains("seed=2"), "{text}");
    let run_lines: Vec<&str> = text.lines().filter(|l| l.contains("run=run-")).collect();
    assert_eq!(run_lines.len(), 2);
    let run_id = |l: &str| l.split("run=").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let final_h = |l: &str| l.split("final=").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let ids: Vec<String> = run_lines.iter().map(|l| run_id(l)).collect();
    let finals: Vec<String> = run_lines.iter().map(|l| final_h(l)).collect();
    assert_ne!(ids[0], ids[1]);
    assert_ne!(finals[0], finals[1]);
    for id in &ids {
        assert!(store.join("runs").join(id).join("data.jsonl").is_file(), "{id}");
    }
    let manifest_text = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(manifest_text.contains("experiment_id = \"cli-sweep\""));
    for id in &ids {
        assert!(manifest_text.contains(id), "manifest missing {id}");
    }

    // Deterministic rerun: same run ids, hashes, manifest bytes.
    let out2 = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out2.status.success());
    assert_eq!(String::from_utf8(out2.stdout).unwrap(), text);
    assert_eq!(std::fs::read_to_string(&manifest_path).unwrap(), manifest_text);

    // Invalid experiment => exit 1 with a clear message.
    let bad = root.join("bad.toml");
    std::fs::write(&bad, "id = \"bad\"\nbase = \"demo.toml\"\n[sweep]\nseed = []\n").unwrap();
    let out = bin().arg("sweep").arg(&bad).arg("--out").arg(store.join("bad")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("INVALID") && text.contains("bad.toml"), "{text}");

    // Missing base scenario => exit 1.
    let no_base = root.join("nobase.toml");
    std::fs::write(&no_base, "id = \"nb\"\nbase = \"missing.toml\"\n[sweep]\nseed = [1]\n").unwrap();
    let out = bin().arg("sweep").arg(&no_base).arg("--out").arg(store.join("nb")).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{:?}", String::from_utf8_lossy(&out.stdout));

    // Bad flags => exit 2.
    let out = bin().arg("sweep").arg(&exp).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).arg("--bogus").arg("x").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn experiment_flows_for_runs_dataset_and_stats() {
    let root = std::env::temp_dir().join(format!("headless-exp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(
        &exp,
        "id = \"exp-flow\"\nbase = \"demo.toml\"\nsteps = 8\nsample_every = 4\n[sweep]\nseed = [1, 2]\n",
    )
    .unwrap();
    let store = root.join("store");
    let sweep = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(sweep.status.success());

    // experiments
    let out = bin().arg("experiments").arg(&store).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("exp-flow  status=completed  variants=2  run_count=2"), "{text}");
    assert!(text.contains("runs=[run-") && text.contains("manifest="), "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");

    // runs --experiment filters to the 2 experiment runs
    let out = bin().arg("runs").arg(&store).args(["--experiment", "exp-flow"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.lines().all(|l| l.contains("source=sweep") && l.contains("experiment=exp-flow")), "{text}");
    let run_ids: Vec<String> = text.lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect();

    // dataset create --from-experiment (combined with --from-run dedup)
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "exp-set", "--kind", "evaluation", "--from-experiment", "exp-flow", "--from-run", &run_ids[0]])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("created exp-set v1") && text.contains("6 records from 2 run(s)"), "{text}");

    // stats --experiment
    let out = bin().arg("stats").arg(&store).args(["--experiment", "exp-flow"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("experiment exp-flow  runs=2  records=6  seeds=[1, 2]"), "{text}");
    assert!(text.contains("distinct_final_hashes=2"), "{text}");
    let json_part = text.split("\njson:\n").nth(1).expect("json section");
    let v: serde_json::Value = serde_json::from_str(json_part).unwrap();
    assert_eq!(v["run_count"], 2);
    assert_eq!(v["record_count"], 6);
    assert_eq!(v["distinct_final_state_hashes"], 2);
    assert_eq!(v["runs"].as_array().unwrap().len(), 2);
    assert_eq!(v["seeds"], serde_json::json!([1, 2]));

    // Invalid ids => exit 1 with clear message.
    for args in [
        vec!["runs", root.to_str().unwrap(), "--experiment", "nope"],
        vec!["stats", store.to_str().unwrap(), "--experiment", "nope"],
        vec!["runs", store.to_str().unwrap(), "--experiment", "../x"],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8(out.stdout).unwrap().contains("unknown experiment"), "{args:?}");
    }
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "bad", "--kind", "other", "--from-experiment", "nope"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("unknown experiment"));

    // Bad flags => exit 2.
    let out = bin().arg("stats").arg(&store).args(["--experiment", "exp-flow", "--run", "x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("stats").arg(&store).args(["--experiment"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("experiments").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("runs").arg(&store).args(["--experiment"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_versioned_editing_cli() {
    let root = std::env::temp_dir().join(format!("headless-dsed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let record = |steps: &str| -> String {
        let out = bin()
            .arg("record")
            .arg(demo_path())
            .arg("--out")
            .arg(&root)
            .args(["--steps", steps, "--sample", "2", "--source", "experiment"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        text.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string()
    };
    let a = record("4"); // 3 records
    let b = record("6"); // 4 records
    let create = bin()
        .args(["dataset", "create"])
        .arg(&root)
        .args(["--name", "ds", "--kind", "demonstrations", "--from-run", &a])
        .output()
        .unwrap();
    assert!(create.status.success());
    let v1_path = root.join("datasets/ds/v1/manifest.toml");
    let v1_bytes = std::fs::read(&v1_path).unwrap();

    // add-run => v2
    let out = bin()
        .args(["dataset", "add-run"])
        .arg(&root)
        .args(["--name", "ds", "--run", &b, "--split", "val"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("dataset ds v2  add-run"), "{text}");
    assert!(text.contains("records=7 runs=2"), "{text}");
    assert_eq!(std::fs::read(&v1_path).unwrap(), v1_bytes, "v1 must stay untouched");

    // split move a -> test => v3
    let out = bin()
        .args(["dataset", "split"])
        .arg(&root)
        .args(["--name", "ds", "--run", &a, "--split", "test"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("dataset ds v3"), "{text}");
    assert!(text.contains(&format!("split {a} -> test")), "{text}");

    // coverage shows reassignment
    let out = bin().arg("stats").arg(&root).args(["--dataset", "ds", "--version", "3"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["splits"]["test"]["record_count"], 3);
    assert_eq!(v["splits"]["val"]["record_count"], 4);
    assert_eq!(v["splits"]["train"]["record_count"], 0);

    // export respects split reassignment
    let out_jsonl = root.join("ds3.jsonl");
    let out = bin()
        .args(["dataset", "export"])
        .arg(&root)
        .args(["--name", "ds", "--version", "3", "--out"])
        .arg(&out_jsonl)
        .output()
        .unwrap();
    assert!(out.status.success());
    let data = std::fs::read_to_string(&out_jsonl).unwrap();
    assert_eq!(data.lines().count(), 7);
    assert_eq!(data.lines().filter(|l| l.contains("\"split\":\"test\"")).count(), 3);
    assert_eq!(data.lines().filter(|l| l.contains("\"split\":\"val\"")).count(), 4);

    // slice a to step 0..=0 => v4 (1 + 4 = 5 records)
    let out = bin()
        .args(["dataset", "slice"])
        .arg(&root)
        .args(["--name", "ds", "--run", &a, "--start", "0", "--end", "0"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("dataset ds v4") && text.contains("records=5"), "{text}");

    // set tags/notes => v5
    let out = bin()
        .args(["dataset", "set"])
        .arg(&root)
        .args(["--name", "ds", "--tag", "curated=yes", "--notes", "edited"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("dataset ds v5"), "{text}");
    let out = bin().arg("stats").arg(&root).args(["--dataset", "ds"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["version"], 5);
    assert_eq!(v["tags"], serde_json::json!(["curated=yes"]));
    assert_eq!(v["notes"], "edited");
    assert_eq!(std::fs::read(&v1_path).unwrap(), v1_bytes, "v1 still untouched");

    // remove-run b => v6
    let out = bin()
        .args(["dataset", "remove-run"])
        .arg(&root)
        .args(["--name", "ds", "--run", &b])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("dataset ds v6") && text.contains("runs=1"), "{text}");

    // Invalid ids => exit 1.
    for args in [
        vec!["dataset", "add-run", root.to_str().unwrap(), "--name", "ds", "--run", "nope"],
        vec!["dataset", "add-run", root.to_str().unwrap(), "--name", "nope", "--run", &a],
        vec!["dataset", "split", root.to_str().unwrap(), "--name", "ds", "--run", "nope", "--split", "train"],
        vec!["dataset", "remove-run", root.to_str().unwrap(), "--name", "ds", "--run", &b],
        vec!["dataset", "slice", root.to_str().unwrap(), "--name", "ds", "--run", "nope"],
        vec!["dataset", "set", root.to_str().unwrap(), "--name", "nope", "--tag", "a=b"],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8(out.stdout).unwrap().contains("DATASET FAILED"), "{args:?}");
    }

    // Bad flags / values => exit 2.
    for args in [
        vec!["dataset", "add-run", root.to_str().unwrap(), "--name", "ds", "--run", &a, "--bogus", "x"],
        vec!["dataset", "split", root.to_str().unwrap(), "--name", "ds", "--run", &a, "--split", "bogus"],
        vec!["dataset", "split", root.to_str().unwrap(), "--name", "ds", "--run", &a],
        vec!["dataset", "add-run", root.to_str().unwrap(), "--name", "ds", "--run", &a, "--start", "2"],
        vec!["dataset", "set", root.to_str().unwrap(), "--name", "ds"],
        vec!["dataset", "remove-run", root.to_str().unwrap(), "--name", "ds"],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn export_filters_and_timeseries_cli() {
    let root = std::env::temp_dir().join(format!("headless-ts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let record = |steps: &str| -> String {
        let out = bin()
            .arg("record")
            .arg(demo_path())
            .arg("--out")
            .arg(&store)
            .args(["--steps", steps, "--sample", "2", "--source", "experiment"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        text.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string()
    };
    let a = record("4"); // 0,2,4 => 3 records
    let b = record("6"); // 0,2,4,6 => 4 records
    for args in [
        vec!["dataset", "create", store.to_str().unwrap(), "--name", "ds", "--kind", "demonstrations", "--from-run", &a],
        vec!["dataset", "add-run", store.to_str().unwrap(), "--name", "ds", "--run", &b, "--split", "val"],
        vec!["dataset", "split", store.to_str().unwrap(), "--name", "ds", "--run", &a, "--split", "test"],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    // Default export unchanged: all 7 records.
    let all = root.join("all.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--version", "3", "--out"]).arg(&all).output().unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&all).unwrap().lines().count(), 7);

    // --split val => 4 records.
    let val = root.join("val.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--version", "3", "--split", "val", "--out"]).arg(&val).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("ds v3 [split=val]") && text.contains("4 lines"), "{text}");
    let val_text = std::fs::read_to_string(&val).unwrap();
    assert_eq!(val_text.lines().count(), 4);
    assert!(val_text.lines().all(|l| l.contains("\"split\":\"val\"")));

    // --split test => 3 records; --run a (combined) => 3.
    let t = root.join("test.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--split", "test", "--out"]).arg(&t).output().unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&t).unwrap().lines().count(), 3);
    let ra = root.join("ra.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--run", &a, "--out"]).arg(&ra).output().unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&ra).unwrap().lines().count(), 3);
    let rb = root.join("rb.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--run", &b, "--out"]).arg(&rb).output().unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read_to_string(&rb).unwrap().lines().count(), 4);

    // Empty split => exit 1 with clear message; bad split value => exit 2.
    let tr = root.join("train.jsonl");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--split", "train", "--out"]).arg(&tr).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("EXPORT FAILED") && text.contains("split=train") && text.contains("no records"), "{text}");
    let out = bin().args(["dataset", "export", store.to_str().unwrap(), "--name", "ds", "--split", "bogus", "--out"]).arg(&tr).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // --timeseries for run.
    let out = bin().arg("stats").arg(&store).args(["--run", &a, "--timeseries"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("timeseries run") && text.contains("samples=3"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["steps"], serde_json::json!([0, 2, 4]));
    assert_eq!(v["times"].as_array().unwrap().len(), 3);
    assert_eq!(v["entity_count"], serde_json::json!([256, 256, 256]));
    assert_eq!(v["mean_speed"].as_array().unwrap().len(), 3);
    assert_eq!(v["max_speed"].as_array().unwrap().len(), 3);
    assert_eq!(v["state_hashes"].as_array().unwrap().len(), 3);

    // --timeseries for dataset (splits/runs labels).
    let out = bin().arg("stats").arg(&store).args(["--dataset", "ds", "--version", "3", "--timeseries"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["steps"].as_array().unwrap().len(), 7);
    assert_eq!(v["splits"].as_array().unwrap().iter().filter(|s| **s == "val").count(), 4);
    assert_eq!(v["splits"].as_array().unwrap().iter().filter(|s| **s == "test").count(), 3);

    // --timeseries for experiment.
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"ts-exp\"\nbase = \"demo.toml\"\nsteps = 4\nsample_every = 2\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let out = bin().arg("stats").arg(&store).args(["--experiment", "ts-exp", "--timeseries"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("timeseries experiment ts-exp  samples=6"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["steps"].as_array().unwrap().len(), 6);
    assert_eq!(v["runs"].as_array().unwrap().len(), 6);
    assert!(v.get("splits").is_none(), "experiment series should omit splits");
    assert_eq!(v["steps"], serde_json::json!([0, 2, 4, 0, 2, 4]));

    // Non-timeseries stats JSON unchanged (still has run_id/sample_count).
    let out = bin().arg("stats").arg(&store).args(["--run", &a]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["sample_count"], 3);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn record_evaluates_asserts_and_keeps_run_written() {
    let root = std::env::temp_dir().join(format!("headless-rec-assert-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let base = "seed = 42\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n";
    let ok = root.join("ok.toml");
    std::fs::write(
        &ok,
        format!("{base}[[asserts]]\nstep = 5\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 1\n"),
    )
    .unwrap();
    let bad = root.join("bad.toml");
    std::fs::write(
        &bad,
        format!("{base}[[asserts]]\nstep = 5\ntarget = \"entity_count\"\nop = \"eq\"\nvalue = 5\n"),
    )
    .unwrap();

    let store = root.join("store");
    let out = bin().arg("record").arg(&ok).arg("--out").arg(&store).args(["--steps", "4", "--sample", "2", "--source", "experiment"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("assert[0] PASS step=5 entity_count eq"), "{text}");
    assert!(text.contains("asserts: 1/1 passed"), "{text}");
    let first_line = text.lines().next().unwrap();
    let run_id = first_line.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let data = std::fs::read(store.join("runs").join(&run_id).join("data.jsonl")).unwrap();
    let manifest = std::fs::read(store.join("runs").join(&run_id).join("manifest.toml")).unwrap();

    // Same scenario with --no-asserts into another store: identical manifest + data bytes.
    let store_no = root.join("store_no");
    let out = bin().arg("record").arg(&ok).arg("--out").arg(&store_no).args(["--steps", "4", "--sample", "2", "--source", "experiment", "--no-asserts"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(!text.contains("assert[0]"), "{text}");
    assert!(text.contains("\"asserts_skipped\":true"), "{text}");
    assert_eq!(std::fs::read(store_no.join("runs").join(&run_id).join("data.jsonl")).unwrap(), data);
    assert_eq!(std::fs::read(store_no.join("runs").join(&run_id).join("manifest.toml")).unwrap(), manifest);

    // Failing assert => exit 1 with detail, but the run is still written intact.
    let out = bin().arg("record").arg(&bad).arg("--out").arg(&store).args(["--steps", "4", "--sample", "2", "--source", "experiment"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("assert[0] FAIL step=5 entity_count eq expected=5.000000 actual=1.000000"), "{text}");
    assert!(text.contains("asserts: 0/1 passed, 1 failed"), "{text}");
    assert!(text.contains("\"asserts_failed\":1"), "{text}");
    let bad_id = text.lines().next().unwrap().split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    assert!(store.join("runs").join(&bad_id).join("data.jsonl").is_file(), "run must still be written");
    let runs = bin().arg("runs").arg(&store).output().unwrap();
    assert!(String::from_utf8(runs.stdout).unwrap().contains(&bad_id));

    // --no-asserts skips evaluation => exit 0 even for the failing scenario.
    let out = bin().arg("record").arg(&bad).arg("--out").arg(&root.join("store2")).args(["--steps", "4", "--no-asserts"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("assert[0]"), "{text}");

    // Bad flag => exit 2.
    let out = bin().arg("record").arg(&ok).arg("--out").arg(&store).arg("--bogus").arg("x").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn runs_filters_and_json_output() {
    let root = std::env::temp_dir().join(format!("headless-runsf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let rec = |args: &[&str]| -> String {
        let out = bin()
            .arg("record")
            .arg(demo_path())
            .arg("--out")
            .arg(&store)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
        let text = String::from_utf8(out.stdout).unwrap();
        text.lines().next().unwrap().split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string()
    };
    let a = rec(&["--steps", "4", "--sample", "2", "--source", "experiment", "--tag", "suite=alpha", "--tag", "env=ci"]);
    let b = rec(&["--steps", "6", "--sample", "2", "--source", "policy", "--tag", "suite=alpha", "--tag", "env=prod"]);
    let c = rec(&["--steps", "2", "--sample", "2", "--source", "manual", "--tag", "suite=beta"]);
    // Sweep experiment with seeds 1 and 2 (source=sweep, tags experiment=variant).
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"f-exp\"\nbase = \"demo.toml\"\nsteps = 2\nsample_every = 2\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let sweep_lines: Vec<&str> = text.lines().filter(|l| l.contains("run=run-")).collect();
    let sweep_ids: Vec<String> = sweep_lines.iter().map(|l| l.split("run=").nth(1).unwrap().split_whitespace().next().unwrap().to_string()).collect();
    assert_eq!(sweep_ids.len(), 2);

    let runs = |args: &[&str]| -> (Option<i32>, String) {
        let mut cmd = bin();
        cmd.arg("runs").arg(&store).args(args);
        let out = cmd.output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let ids = |text: &str| -> Vec<String> {
        text.lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect()
    };

    // --source
    let (code, text) = runs(&["--source", "experiment"]);
    assert_eq!(code, Some(0));
    assert_eq!(ids(&text), vec![a.clone()]);
    let (_, text) = runs(&["--source", "sweep"]);
    assert_eq!(ids(&text).len(), 2);
    // --tag repeatable AND
    let (_, text) = runs(&["--tag", "suite=alpha"]);
    assert_eq!(ids(&text).len(), 2);
    let (_, text) = runs(&["--tag", "suite=alpha", "--tag", "env=prod"]);
    assert_eq!(ids(&text), vec![b.clone()]);
    let (_, text) = runs(&["--tag", "experiment=f-exp"]);
    assert_eq!(ids(&text).len(), 2);
    // --scenario substring
    let (_, text) = runs(&["--scenario", "demo.toml"]);
    assert_eq!(ids(&text).len(), 5);
    let (code, text) = runs(&["--scenario", "no-such-scenario"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("no runs") && text.contains("matching filters"), "{text}");
    // --seed
    let (_, text) = runs(&["--seed", "1"]);
    assert_eq!(ids(&text).len(), 1);
    assert!(text.contains("source=sweep"));
    assert_eq!(ids(&text)[0], sweep_ids[0]);
    let (_, text) = runs(&["--seed", "41"]);
    assert_eq!(ids(&text).len(), 3); // demo.toml now has seed 41
    // Combined filters
    let (code, text) = runs(&["--source", "experiment", "--tag", "env=ci", "--seed", "41"]);
    assert_eq!(code, Some(0));
    assert_eq!(ids(&text), vec![a.clone()]);
    let (code, text) = runs(&["--source", "policy", "--tag", "env=ci"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("no runs") && text.contains("matching filters"), "{text}");
    // --experiment still works and composes with filters
    let (_, text) = runs(&["--experiment", "f-exp"]);
    assert_eq!(ids(&text), sweep_ids);
    let (code, text) = runs(&["--experiment", "f-exp", "--seed", "2"]);
    assert_eq!(code, Some(0));
    assert_eq!(ids(&text), vec![sweep_ids[1].clone()]);
    // --json output is a parseable array of filtered manifests
    let (code, text) = runs(&["--json"]);
    assert_eq!(code, Some(0));
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 5);
    assert!(arr[0].get("run_id").is_some() && arr[0].get("seed").is_some());
    let (_, text) = runs(&["--source", "experiment", "--json"]);
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["run_id"], a.as_str());
    assert_eq!(arr[0]["source"], "experiment");
    let (code, text) = runs(&["--seed", "99999", "--json"]);
    assert_eq!(code, Some(0));
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 0);
    let _ = c;

    // Bad flags / values => exit 2.
    for args in [
        vec!["--bogus", "x"],
        vec!["--source", "nope"],
        vec!["--seed", "abc"],
        vec!["--tag", "noequals"],
        vec!["--experiment"],
    ] {
        let (code, _) = runs(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn record_captures_contact_events_in_cli() {
    let root = std::env::temp_dir().join(format!("headless-events-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let phys = format!("{}/../../scenarios/physics_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let mut run_ids = Vec::new();
    let mut bytes = Vec::new();
    for i in 0..2 {
        let out = bin()
            .arg("record")
            .arg(&phys)
            .arg("--out")
            .arg(root.join(format!("store{i}")))
            .args(["--steps", "120", "--sample", "1", "--source", "experiment"])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        // physics_demo has passing asserts; exit 0 expected (or 1 only if asserts fail).
        assert!(out.status.success(), "{text}");
        let first = text.lines().next().unwrap();
        let rid = first.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        bytes.push(std::fs::read(root.join(format!("store{i}/runs/{rid}/data.jsonl"))).unwrap());
        run_ids.push(rid);
    }
    assert_eq!(run_ids[0], run_ids[1], "deterministic run id");
    assert_eq!(bytes[0], bytes[1], "deterministic data.jsonl bytes");
    let data = String::from_utf8(bytes[0].clone()).unwrap();
    let first: serde_json::Value = serde_json::from_str(data.lines().next().unwrap()).unwrap();
    assert_eq!(first["schema"], "engine-data/record/v3");
    assert_eq!(first["events"].as_array().unwrap().len(), 0);
    let mut kinds = std::collections::BTreeSet::new();
    let mut event_records = 0usize;
    for line in data.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        for e in v["events"].as_array().unwrap() {
            kinds.insert(e["kind"].as_str().unwrap().to_string());
            assert!(e["a"].is_number() && e["speed"].as_f64().unwrap() > 0.0);
            event_records += 1;
        }
    }
    for k in ["wall", "dynamic_pair"] {
        assert!(kinds.contains(k), "missing {k} in {kinds:?}");
    }
    assert!(event_records > 0);

    // stats shows event totals in text + JSON.
    let store = root.join("store0");
    let out = bin().arg("stats").arg(&store).args(["--run", &run_ids[0]]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("events total=") && text.contains("wall="), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["event_count"].as_u64().unwrap() as usize, event_records);
    assert!(v["event_counts"]["dynamic_pair"].as_u64().unwrap() > 0);

    // Export JSONL carries events; CSV has events_count column.
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "ev", "--kind", "other", "--from-run", &run_ids[0]])
        .output()
        .unwrap();
    assert!(out.status.success());
    let jsonl = root.join("ev.jsonl");
    let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "ev", "--out"]).arg(&jsonl).output().unwrap();
    assert!(out.status.success());
    let exported = std::fs::read_to_string(&jsonl).unwrap();
    assert!(exported.contains("\"events\":"), "export must carry events");
    assert!(exported.contains("\"kind\":\"wall\"") || exported.contains("\"kind\":\"dynamic_pair\""));
    let csv = root.join("ev.csv");
    let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "ev", "--out"]).arg(&csv).output().unwrap();
    assert!(out.status.success());
    let csv_text = std::fs::read_to_string(&csv).unwrap();
    assert!(csv_text.lines().next().unwrap().ends_with(",events_count"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn record_action_script_cli() {
    let root = std::env::temp_dir().join(format!("headless-actions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let sc = root.join("sc.toml");
    std::fs::write(
        &sc,
        "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.1, 0.0, 0.0]\nparams = { size = 0.05 }\n",
    )
    .unwrap();
    let script = root.join("actions.jsonl");
    std::fs::write(
        &script,
        "# smoke script\n{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.5, 0.2, 0.0]}}\n{\"step\": 4, \"action\": {\"kind\": \"set_speed\", \"entity\": 0, \"speed\": 0.9}}\n{\"step\": 6, \"action\": {\"kind\": \"set_velocity_component\", \"entity\": 0, \"axis\": \"x\", \"value\": -0.5}}\n",
    )
    .unwrap();

    // Baseline without script.
    let out = bin().arg("run").arg(&sc).args(["--steps", "8"]).output().unwrap();
    assert!(out.status.success());
    let base = String::from_utf8(out.stdout).unwrap();
    let base_hash = base.split("\"final_state_hash\":\"").nth(1).unwrap()[..16].to_string();

    // Record with action script (sample 2, 8 steps).
    let store = root.join("store");
    let out = bin().arg("record").arg(&sc).arg("--out").arg(&store).args(["--steps", "8", "--sample", "2", "--source", "experiment", "--action-script"]).arg(&script).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let first = text.lines().next().unwrap();
    assert!(first.contains("\"actions_applied\":3"), "{first}");
    let rid = first.split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let final_hash = first.split("\"final_state_hash\":\"").nth(1).unwrap()[..16].to_string();
    assert_ne!(final_hash, base_hash, "actions must change trajectory/hash");
    let data_path = store.join("runs").join(&rid).join("data.jsonl");
    let data = std::fs::read_to_string(&data_path).unwrap();
    let mut per_step: Vec<(u64, Vec<String>)> = Vec::new();
    for line in data.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["schema"], "engine-data/record/v3");
        let kinds: Vec<String> = v["actions"].as_array().unwrap().iter().map(|a| a["kind"].as_str().unwrap().to_string()).collect();
        per_step.push((v["step"].as_u64().unwrap(), kinds));
    }
    assert_eq!(per_step.len(), 5);
    assert_eq!(per_step[0], (0, vec!["impulse".to_string()]));
    assert_eq!(per_step[1], (2, vec![]));
    assert_eq!(per_step[2], (4, vec!["set_speed".to_string()]));
    assert_eq!(per_step[3], (6, vec!["set_velocity_component".to_string()]));
    assert_eq!(per_step[4], (8, vec![]));
    let manifest = std::fs::read_to_string(store.join("runs").join(&rid).join("manifest.toml")).unwrap();
    assert!(manifest.contains("action_script_hash = \""));
    assert!(manifest.contains("record_schema = \"engine-data/record/v3\""));
    // Deterministic second recording into another store: identical data.jsonl.
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("store2")).args(["--steps", "8", "--sample", "2", "--source", "experiment", "--action-script"]).arg(&script).output().unwrap();
    assert!(out.status.success());
    assert_eq!(std::fs::read(root.join("store2/runs").join(&rid).join("data.jsonl")).unwrap(), data.as_bytes());

    // Stats reports action counts.
    let out = bin().arg("stats").arg(&store).args(["--run", &rid]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("actions total=3 (impulse=1"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["action_count"], 3);
    assert_eq!(v["action_counts"]["set_speed"], 1);

    // --no-asserts and other flags still work with a script.
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("store3")).args(["--steps", "8", "--sample", "4", "--no-asserts", "--action-script"]).arg(&script).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));

    // Invalid scripts => exit 1 with clear error, nothing written.
    let bad = root.join("bad.jsonl");
    std::fs::write(&bad, "{\"step\": 1, \"action\": {\"kind\": \"impulse\", \"entity\": 9, \"delta\": [1, 0, 0]}}\n").unwrap();
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("badstore")).args(["--steps", "4", "--action-script"]).arg(&bad).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("RECORD FAILED") && text.contains("unknown entity"), "{text}");
    assert!(!root.join("badstore").join("runs").exists(), "no partial run written");
    let bad_json = root.join("bad.jsonl");
    std::fs::write(&bad_json, "{\"step\": 1, \"action\": {\"kind\": \"bogus\"}}\n").unwrap();
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("badstore")).args(["--steps", "4", "--action-script"]).arg(&bad_json).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("action script line 1"));
    let late = root.join("late.jsonl");
    std::fs::write(&late, "{\"step\": 9, \"action\": {\"kind\": \"set_speed\", \"entity\": 0, \"speed\": 1.0}}\n").unwrap();
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("badstore")).args(["--steps", "4", "--action-script"]).arg(&late).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("beyond --steps 4"));
    // Missing script file => exit 1; missing value / unknown flag => exit 2.
    let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join("badstore")).args(["--steps", "4", "--action-script"]).arg(root.join("nope.jsonl")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let out = bin().arg("record").arg(&sc).arg("--out").arg(&root).arg("--action-script").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("record").arg(&sc).arg("--out").arg(&root).arg("--bogus").arg("x").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn verify_run_dataset_replay_cli() {
    let root = std::env::temp_dir().join(format!("headless-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    // Scenario with an action script so replay can be exercised.
    let sc = root.join("sc.toml");
    std::fs::write(
        &sc,
        "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.1, 0.0, 0.0]\nparams = { size = 0.05 }\n",
    )
    .unwrap();
    let script = root.join("a.jsonl");
    std::fs::write(
        &script,
        "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.5, 0.2, 0.0]}}\n{\"step\": 3, \"action\": {\"kind\": \"set_speed\", \"entity\": 0, \"speed\": 0.9}}\n",
    )
    .unwrap();
    let rec = bin().arg("record").arg(&sc).arg("--out").arg(&store).args(["--steps", "8", "--sample", "2", "--source", "experiment", "--action-script"]).arg(&script).output().unwrap();
    assert!(rec.status.success());
    let rec_text = String::from_utf8(rec.stdout).unwrap();
    let rid = rec_text.lines().next().unwrap().split("\"run_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();

    // verify run OK
    let out = bin().arg("verify").arg(&store).args(["--run", &rid]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("verify run {rid}: OK")), "{text}");
    assert!(text.contains("5 record(s)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["records"], 5);
    assert_eq!(v["kind"], "run");

    // dataset create + verify OK
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "vs", "--kind", "evaluation", "--from-run", &rid]).output().unwrap();
    assert!(out.status.success());
    let out = bin().arg("verify").arg(&store).args(["--dataset", "vs"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("verify dataset vs v1: OK"), "{text}");
    let out = bin().arg("verify").arg(&store).args(["--dataset", "vs", "--version", "1"]).output().unwrap();
    assert!(out.status.success());

    // replay: matching scenario + script => OK; wrong script => exit 1.
    let out = bin().arg("verify").arg(&store).args(["--run", &rid, "--replay", "--action-script"]).arg(&script).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("match=true") && text.contains("script_match=true"), "{text}");
    let wrong_script = root.join("wrong.jsonl");
    std::fs::write(&wrong_script, "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [-0.5, 0.0, 0.0]}}\n").unwrap();
    let out = bin().arg("verify").arg(&store).args(["--run", &rid, "--replay", "--action-script"]).arg(&wrong_script).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("match=false"), "{text}");
    assert!(text.contains("replay_final_hash") && text.contains("replay_action_script_hash"), "{text}");
    // replay with wrong scenario override => final hash mismatch.
    let other_sc = root.join("other.toml");
    std::fs::write(&other_sc, "seed = 99\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.2, 0.0, 0.0]\nparams = { size = 0.05 }\n").unwrap();
    let out = bin().arg("verify").arg(&store).args(["--run", &rid, "--replay", "--action-script"]).arg(&script).arg("--scenario").arg(&other_sc).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("replay_final_hash"));
    // replay with missing scenario file => clear error exit 1.
    let out = bin().arg("verify").arg(&store).args(["--run", &rid, "--replay", "--scenario"]).arg(root.join("nope.toml")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("cannot resolve scenario"));

    // corrupt data.jsonl => verify run fails with hash/count messages, exit 1.
    let data_path = store.join("runs").join(&rid).join("data.jsonl");
    let original = std::fs::read_to_string(&data_path).unwrap();
    std::fs::write(&data_path, format!("{original}{{\"bogus\":1}}\n")).unwrap();
    let out = bin().arg("verify").arg(&store).args(["--run", &rid]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("FAILED") && text.contains("data hash mismatch"), "{text}");
    assert!(text.contains("record count mismatch") || text.contains("record_parse"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], false);
    // dataset verify also reports the corrupt run.
    let out = bin().arg("verify").arg(&store).args(["--dataset", "vs"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("run:data_hash"), "{text}");
    std::fs::write(&data_path, &original).unwrap();

    // missing member run => dataset verify fails exit 1.
    let moved = root.join("moved");
    std::fs::rename(store.join("runs").join(&rid), &moved).unwrap();
    let out = bin().arg("verify").arg(&store).args(["--dataset", "vs"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("missing_run") && text.contains("does not exist"), "{text}");
    std::fs::rename(&moved, store.join("runs").join(&rid)).unwrap();

    // unknown ids => exit 1.
    let out = bin().arg("verify").arg(&store).args(["--run", "nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("VERIFY FAILED"));
    let out = bin().arg("verify").arg(&store).args(["--dataset", "nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let out = bin().arg("verify").arg(&store).args(["--dataset", "nope", "--version", "94"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));

    // bad flags => exit 2.
    for args in [
        vec!["--run", &rid, "--dataset", "vs"],
        vec![],
        vec!["--run", &rid, "--bogus", "x"],
        vec!["--run"],
        vec!["--dataset", "vs", "--replay"],
        vec!["--dataset", "vs", "--version", "abc"],
    ] {
        let out = bin().arg("verify").arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let out = bin().arg("verify").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn play_scripted_inputs_deterministic_and_recorded() {
    let root = std::env::temp_dir().join(format!("headless-play-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let inputs = root.join("in.jsonl");
    std::fs::write(
        &inputs,
        "# scripted play\n{\"step\": 0, \"right\": true}\n{\"step\": 5, \"left\": true, \"jump\": true}\n{\"step\": 8, \"jump\": false}\n",
    )
    .unwrap();

    // Same inputs twice => identical run id + data bytes.
    let mut outputs = Vec::new();
    for i in 0..2 {
        let out = bin()
            .arg("play")
            .arg(&scenario)
            .args(["--steps", "12", "--sample", "3", "--inputs"])
            .arg(&inputs)
            .arg("--out")
            .arg(root.join(format!("store{i}")))
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let first = text.lines().next().unwrap();
        outputs.push(first.to_string());
        let v: serde_json::Value = serde_json::from_str(first).unwrap();
        // Default sidecar resolved from the scenario path.
        assert!(v["game"].as_str().unwrap().ends_with("game_demo.game.toml"));
        assert_eq!(v["source"], serde_json::Value::Null);
        assert_eq!(v["steps"], 12);
        assert_eq!(v["samples"], 5); // 0,3,6,9,12
        assert!(v["actions_applied"].as_u64().unwrap() >= 3, "actions from scripted inputs");
        assert_eq!(v["asserts_passed"], true);
        assert_eq!(v["asserts_checked"], 12);
        let rid = v["run_id"].as_str().unwrap().to_string();
        let data = std::fs::read(root.join(format!("store{i}/runs/{rid}/data.jsonl"))).unwrap();
        if i == 0 {
            let data_text = String::from_utf8(data.clone()).unwrap();
            let mut per_step: Vec<(u64, Vec<serde_json::Value>)> = Vec::new();
            for line in data_text.lines() {
                let r: serde_json::Value = serde_json::from_str(line).unwrap();
                per_step.push((r["step"].as_u64().unwrap(), r["actions"].as_array().unwrap().clone()));
            }
            // Live GameSession::advance mapping: no actions at the pre-step 0
            // snapshot; actions apply from script step 1 onward. The step-5 jump
            // press while still falling is buffered (not fired mid-air); the
            // buffer fires the jump impulse on the landing step in the step-12 window.
            assert_eq!(per_step.len(), 5);
            assert_eq!(per_step[0].0, 0);
            assert!(per_step[0].1.is_empty(), "step0 pre-step snapshot has no actions");
            assert_eq!(per_step[1].0, 3);
            assert_eq!(per_step[1].1.len(), 3);
            assert!(per_step[1].1.iter().all(|a| a["kind"] == "set_velocity" && a["entity"] == 0));
            assert_eq!(per_step[2].0, 6);
            assert!(per_step[2].1.len() >= 2, "{:?}", per_step[2].1);
            assert!(per_step[2].1.iter().all(|a| a["kind"] != "impulse"), "air jump stays buffered");
            assert!(per_step.iter().all(|(_, acts)| acts.iter().all(|a| a["entity"] == 0)));
            assert_eq!(per_step[4].0, 12);
            assert_eq!(per_step[4].1.len(), 1, "buffered jump fires on landing: {:?}", per_step[4].1);
            assert_eq!(per_step[4].1[0]["kind"], "impulse");
            assert_eq!(per_step[4].1[0]["delta"], serde_json::json!([0.0, 4.7, 0.0]));
            let manifest = std::fs::read_to_string(root.join(format!("store{i}/runs/{rid}/manifest.toml"))).unwrap();
            assert!(manifest.contains("source = \"policy\""));
            assert!(manifest.contains("action_script_hash = \""));
        } else {
            assert_eq!(data, std::fs::read(root.join(format!("store0/runs/{rid}/data.jsonl"))).unwrap());
        }
    }
    // Summary differs only by output dir + wall time; deterministic fields match.
    let o0: serde_json::Value = serde_json::from_str(&outputs[0]).unwrap();
    let o1: serde_json::Value = serde_json::from_str(&outputs[1]).unwrap();
    for key in ["run_id", "data_hash", "final_state_hash", "actions_applied", "samples", "steps"] {
        assert_eq!(o0[key], o1[key], "deterministic field {key}");
    }

    // Different inputs => different trajectory/hash.
    let other = root.join("other.jsonl");
    std::fs::write(&other, "{\"step\": 0, \"left\": true}\n").unwrap();
    let out = bin()
        .arg("play")
        .arg(&scenario)
        .args(["--steps", "12", "--no-asserts", "--inputs"])
        .arg(&other)
        .output()
        .unwrap();
    assert!(out.status.success());
    let v1: serde_json::Value = serde_json::from_str(outputs[0].lines().next().unwrap()).unwrap();
    let v_other: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    assert_ne!(v_other["final_state_hash"], v1["final_state_hash"]);
    assert_ne!(v_other["run_id"], v1["run_id"]);
    assert!(v_other["actions_applied"].as_u64().unwrap() >= 1);
    assert_eq!(v_other["dir"], serde_json::Value::Null);

    // No inputs => same final hash as plain `run`.
    let out = bin().arg("play").arg(&scenario).args(["--steps", "12", "--no-asserts"]).output().unwrap();
    let ptext = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{ptext}");
    let pv: serde_json::Value = serde_json::from_str(ptext.lines().next().unwrap()).unwrap();
    assert_eq!(pv["actions_applied"], 0);
    let run_out = bin().arg("run").arg(&scenario).args(["--steps", "12"]).output().unwrap();
    let rtext = String::from_utf8(run_out.stdout).unwrap();
    let rv: serde_json::Value = serde_json::from_str(rtext.lines().next().unwrap()).unwrap();
    assert_eq!(pv["final_state_hash"], rv["final_state_hash"]);

    // Explicit --game works; invalid/missing game config => exit 1.
    let game = format!("{}/../../scenarios/game_demo.game.toml", env!("CARGO_MANIFEST_DIR"));
    let out = bin().arg("play").arg(&scenario).args(["--game", &game, "--steps", "4", "--no-asserts"]).output().unwrap();
    assert!(out.status.success());
    let out = bin().arg("play").arg(&scenario).args(["--game", root.join("nope.game.toml").to_str().unwrap(), "--steps", "4"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("PLAY FAILED: game config"));
    let bad_game = root.join("bad.game.toml");
    std::fs::write(&bad_game, "[controls]\nkind = \"missing_kind\"\n").unwrap();
    let out = bin().arg("play").arg(&scenario).args(["--game", bad_game.to_str().unwrap(), "--steps", "4"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("PLAY FAILED"));
    // Scenario without a sidecar and no --game => clear error.
    let lone = root.join("lone.toml");
    std::fs::write(&lone, "seed = 1\n[[entities]]\nkind = \"ball\"\nposition = [0, 0, 0]\n").unwrap();
    let out = bin().arg("play").arg(&lone).args(["--steps", "4"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("game config not found"));

    // Invalid input files => exit 1 with line info.
    let out = bin().arg("play").arg(&scenario).args(["--steps", "4", "--inputs"]).arg(root.join("missing.jsonl")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("cannot read inputs"));
    let bad_in = root.join("bad.jsonl");
    std::fs::write(&bad_in, "{\"step\": 0, \"right\": true}\n{\"step\": 1, \"bogus\": true}\n").unwrap();
    let out = bin().arg("play").arg(&scenario).args(["--steps", "4", "--inputs"]).arg(&bad_in).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let t = String::from_utf8(out.stdout).unwrap();
    assert!(t.contains("inputs line 2"), "{t}");
    let bad_json = root.join("bad2.jsonl");
    std::fs::write(&bad_json, "not json\n").unwrap();
    let out = bin().arg("play").arg(&scenario).args(["--steps", "4", "--inputs"]).arg(&bad_json).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("inputs line 1"));

    // Bad flags => exit 2.
    for args in [
        vec!["--bogus", "x"],
        vec!["--steps"],
        vec!["--inputs"],
        vec!["--source", "nope"],
    ] {
        let out = bin().arg("play").arg(&scenario).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let out = bin().arg("play").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn play_reports_objective_status_and_require_win() {
    let root = std::env::temp_dir().join(format!("headless-play-obj-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win = root.join("win.jsonl");
    std::fs::write(&win, WIN_ROUTE_JSONL).unwrap();

    // Scripted winning input: Won before max_steps, reported with ticks + summary line.
    let mut seen_win = Vec::new();
    for i in 0..2 {
        let out = bin()
            .arg("play")
            .arg(&scenario)
            .args(["--game", objective_sidecar(), "--steps", "240", "--sample", "20", "--no-asserts", "--inputs"])
            .arg(&win)
            .arg("--out")
            .arg(root.join(format!("win{i}")))
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let mut lines = text.lines();
        let v: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(v["game_status"], "Won");
        assert_eq!(v["objective"], true);
        let ticks = v["ticks"].as_u64().unwrap();
        assert!(ticks > 1 && ticks <= 240, "ticks={ticks}");
        assert_eq!(ticks, 116, "objective fixture win tick");
        let game_line = lines.next().unwrap();
        assert_eq!(game_line, format!("game: Won at tick {ticks}"));
        // Early win does not truncate the recorded run: full steps/samples remain.
        assert_eq!(v["steps"], 240);
        assert_eq!(v["samples"], 13);
        assert_eq!(v["final_state_hash"], "169562414f1784ab", "objective fixture --steps 240 final hash");
        assert!(v["actions_applied"].as_u64().unwrap() >= 1);
        let rid = v["run_id"].as_str().unwrap().to_string();
        let data = std::fs::read(root.join(format!("win{i}/runs/{rid}/data.jsonl"))).unwrap();
        if i == 0 {
            let text = String::from_utf8(data.clone()).unwrap();
            assert_eq!(text.lines().count(), 13);
            let rec0: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
            assert_eq!(rec0["actions"].as_array().unwrap().len(), 0, "step0 snapshot precedes first advance action");
            seen_win = text.lines().next().unwrap().as_bytes().to_vec();
        } else {
            let first_line = data.split(|&b| b == b'\n').next().unwrap();
            assert_eq!(first_line, seen_win.as_slice());
        }
    }
    // Post-win physics continues for the remaining recorded steps; at --steps 260
    // the objective fixture final hash is pinned (win tick 116 unchanged).
    let out = bin().arg("play").arg(&scenario).args(["--game", objective_sidecar(), "--steps", "260", "--no-asserts", "--inputs"]).arg(&win).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v["ticks"], 116);
    assert_eq!(v["final_state_hash"], "3fa5600e497040df", "objective fixture --steps 260 final hash");
    // --require-win succeeds on a win.
    let out = bin().arg("play").arg(&scenario).args(["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--no-asserts", "--require-win", "--inputs"]).arg(&win).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("game: Won at tick "), "{text}");

    // No input: real game_demo has no max_steps so it stays Running at 60.
    let out = bin().arg("play").arg(&scenario).args(["--steps", "60", "--no-asserts"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v["game_status"], "Running");
    assert_eq!(v["objective"], false);
    assert_eq!(v["ticks"], 60);
    assert!(text.contains("game: no objective"), "{text}");
    // A sidecar with max_steps=120 loses at tick 120 without input.
    let lose_sc = lose_sidecar(&root);
    let out = bin().arg("play").arg(&scenario).args(["--game", &lose_sc, "--steps", "120", "--no-asserts"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v["game_status"], "Lost");
    assert_eq!(v["ticks"], 120);
    assert_eq!(v["objective"], true);
    assert!(text.contains("game: Lost at tick 120"), "{text}");
    // Default exit stays 0 on a completed Lost run; --require-win exits 1.
    let out = bin().arg("play").arg(&scenario).args(["--game", &lose_sc, "--steps", "120", "--no-asserts", "--require-win"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("--require-win failed: Lost at tick 120"), "{text}");

    // Objective-less sidecar: status stays Running, "no objective".
    let noobj = root.join("noobj.game.toml");
    std::fs::write(&noobj, "[controls]\nkind = \"player\"\n").unwrap();
    let out = bin().arg("play").arg(&scenario).args(["--game"]).arg(&noobj).args(["--steps", "10", "--no-asserts"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v["game_status"], "Running");
    assert_eq!(v["objective"], false);
    assert_eq!(v["ticks"], 10);
    assert!(text.contains("game: no objective"), "{text}");
    let out = bin().arg("play").arg(&scenario).args(["--game"]).arg(&noobj).args(["--steps", "10", "--no-asserts", "--require-win"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("--require-win failed: no objective"));

    // --require-win is a flag (no value); bad flag still exit 2.
    let out = bin().arg("play").arg(&scenario).args(["--require-win=yes"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn play_game_metadata_in_manifest_stats_and_dataset() {
    let root = std::env::temp_dir().join(format!("headless-gmeta-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let store = root.join("store");
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();

    // Win play.
    let out = bin().arg("play").arg(&scenario).args(["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--no-asserts", "--inputs"]).arg(&win_in).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let win_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let win_id = win_v["run_id"].as_str().unwrap().to_string();
    let win_manifest = std::fs::read_to_string(store.join("runs").join(&win_id).join("manifest.toml")).unwrap();
    assert!(win_manifest.contains("[game]"), "{win_manifest}");
    assert!(win_manifest.contains("objective = true"));
    assert!(win_manifest.contains("status = \"Won\""));
    assert!(win_manifest.contains(&format!("ticks = {}", win_v["ticks"].as_u64().unwrap())));

    // Lose play (no inputs, sidecar with max_steps=120 since game_demo has no timer).
    let lose_sc = lose_sidecar(&root);
    let out = bin().arg("play").arg(&scenario).args(["--game", &lose_sc, "--steps", "120", "--no-asserts", "--out"]).arg(&store).output().unwrap();
    assert!(out.status.success());
    let lose_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let lose_id = lose_v["run_id"].as_str().unwrap().to_string();
    let lose_manifest = std::fs::read_to_string(store.join("runs").join(&lose_id).join("manifest.toml")).unwrap();
    assert!(lose_manifest.contains("status = \"Lost\"") && lose_manifest.contains("ticks = 120"), "{lose_manifest}");

    // Plain record has no game metadata key.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();
    let plain_manifest = std::fs::read_to_string(store.join("runs").join(&plain_id).join("manifest.toml")).unwrap();
    assert!(!plain_manifest.contains("game"), "plain manifest must not mention game:\n{plain_manifest}");

    // stats --run prints game line + JSON game object.
    let out = bin().arg("stats").arg(&store).args(["--run", &win_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(&format!("game: Won ticks={}", win_v["ticks"])), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["game"]["status"], "Won");
    assert_eq!(v["game"]["objective"], true);
    assert_eq!(v["game"]["ticks"], win_v["ticks"]);
    let out = bin().arg("stats").arg(&store).args(["--run", &lose_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("game: Lost ticks=120"), "{text}");
    let out = bin().arg("stats").arg(&store).args(["--run", &plain_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("game:"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert!(v.get("game").is_none(), "{v}");

    // Dataset coverage summarizes win/lose; plain run ignored (no objective metadata).
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "gset", "--kind", "evaluation", "--from-run", &win_id, "--from-run", &lose_id, "--from-run", &plain_id])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let out = bin().arg("stats").arg(&store).args(["--dataset", "gset"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("games: won=1 lost=1 running=0 win_rate=0.50"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["lost"], 1);
    assert_eq!(v["games"]["running"], 0);
    assert_eq!(v["games"]["runs"], 2);
    assert!((v["games"]["win_rate"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert_eq!(v["games"]["total_ticks"], win_v["ticks"].as_u64().unwrap() + 120);

    // Experiment group summary over the same win/lose runs.
    let exp_dir = store.join("experiments").join("gexp");
    std::fs::create_dir_all(&exp_dir).unwrap();
    std::fs::write(
        exp_dir.join("manifest.toml"),
        format!(
            "format_version = 1\nexperiment_id = \"gexp\"\nname = \"gexp\"\nbase_scenario = \"x\"\nbase_scenario_hash = \"0\"\nsteps = 120\nsample_every = 1\nstatus = \"completed\"\nvariant_count = 2\nvariants = []\nrun_ids = [\"{win_id}\", \"{lose_id}\"]\n"
        ),
    )
    .unwrap();
    let out = bin().arg("stats").arg(&store).args(["--experiment", "gexp"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("games: won=1 lost=1 running=0 win_rate=0.50"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["lost"], 1);

    // Objective-less play: manifest game meta with objective=false; dataset without objective runs has no games summary.
    let noobj = root.join("noobj.game.toml");
    std::fs::write(&noobj, "[controls]\nkind = \"player\"\n").unwrap();
    let out = bin().arg("play").arg(&scenario).args(["--game"]).arg(&noobj).args(["--steps", "10", "--no-asserts", "--out"]).arg(&store).output().unwrap();
    assert!(out.status.success());
    let nv: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let nid = nv["run_id"].as_str().unwrap().to_string();
    let nmanifest = std::fs::read_to_string(store.join("runs").join(&nid).join("manifest.toml")).unwrap();
    assert!(nmanifest.contains("objective = false") && nmanifest.contains("status = \"Running\""), "{nmanifest}");
    let out = bin().arg("stats").arg(&store).args(["--run", &nid]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("game: Running ticks=10 (no objective)"), "{text}");
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "noobj", "--kind", "other", "--from-run", &nid]).output().unwrap();
    assert!(out.status.success());
    let out = bin().arg("stats").arg(&store).args(["--dataset", "noobj"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("games:"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert!(v.get("games").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn runs_filters_by_game_outcome() {
    let root = std::env::temp_dir().join(format!("headless-run-gf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let noobj = root.join("noobj.game.toml");
    std::fs::write(&noobj, "[controls]\nkind = \"player\"\n").unwrap();
    let lose_sc = lose_sidecar(&root);
    let play = |args: &[&str]| -> (String, serde_json::Value) {
        let out = bin().arg("play").arg(&scenario).args(args).arg("--no-asserts").arg("--out").arg(&store).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        (v["run_id"].as_str().unwrap().to_string(), v)
    };
    let (win_id, win_v) = play(&["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--inputs", win_in.to_str().unwrap()]);
    assert_eq!(win_v["game_status"], "Won");
    let (lose_id, _) = play(&["--steps", "120", "--game", &lose_sc]);
    let (run60_id, _) = play(&["--game", objective_sidecar(), "--steps", "60"]);
    let (noobj_id, _) = play(&["--steps", "10", "--game", noobj.to_str().unwrap()]);
    // Plain run (no game metadata).
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();

    let runs = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().arg("runs").arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let ids = |text: &str| -> Vec<String> {
        text.lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect()
    };
    let set = |v: Vec<String>| -> std::collections::BTreeSet<String> { v.into_iter().collect() };

    // Default unchanged: all 5 runs.
    let (code, text) = runs(&[]);
    assert_eq!(code, Some(0));
    assert_eq!(text.lines().count(), 5, "{text}");

    // --game-status (won/lost/running; case-insensitive).
    let (_, text) = runs(&["--game-status", "won"]);
    assert_eq!(ids(&text), vec![win_id.clone()]);
    let (_, text) = runs(&["--game-status", "LOST"]);
    assert_eq!(ids(&text), vec![lose_id.clone()]);
    let (_, text) = runs(&["--game-status", "running"]);
    assert_eq!(set(ids(&text)), set(vec![run60_id.clone(), noobj_id.clone()]));

    // --objective-only excludes no-objective play run and plain run.
    let (_, text) = runs(&["--objective-only"]);
    assert_eq!(set(ids(&text)), set(vec![win_id.clone(), lose_id.clone(), run60_id.clone()]));
    let (_, text) = runs(&["--objective-only", "--game-status", "running"]);
    assert_eq!(ids(&text), vec![run60_id.clone()]);

    // --min-ticks / --max-ticks (require game metadata): win ticks=116, lose=120,
    // run60=60, objective-less noobj=10.
    let (_, text) = runs(&["--min-ticks", "60"]);
    assert_eq!(set(ids(&text)), set(vec![win_id.clone(), lose_id.clone(), run60_id.clone()]));
    let (_, text) = runs(&["--max-ticks", "50"]);
    assert_eq!(set(ids(&text)), set(vec![noobj_id.clone()]));
    let (_, text) = runs(&["--objective-only", "--min-ticks", "61", "--max-ticks", "119"]);
    assert_eq!(ids(&text), vec![win_id.clone()]);
    let (_, text) = runs(&["--min-ticks", "100", "--max-ticks", "230", "--objective-only"]);
    assert_eq!(set(ids(&text)), set(vec![win_id.clone(), lose_id.clone()]));

    // Combines with existing filters and --json.
    let (_, text) = runs(&["--source", "policy", "--game-status", "won"]);
    assert_eq!(ids(&text), vec![win_id.clone()]);
    let (code, text) = runs(&["--source", "experiment", "--game-status", "won"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("no runs") && text.contains("matching filters"), "{text}");
    let (_, text) = runs(&["--scenario", "game_demo", "--game-status", "lost"]);
    assert_eq!(ids(&text), vec![lose_id.clone()]);
    let (code, text) = runs(&["--game-status", "running", "--objective-only", "--json"]);
    assert_eq!(code, Some(0));
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["run_id"], run60_id.as_str());
    assert_eq!(arr[0]["game"]["status"], "Running");
    assert_eq!(arr[0]["game"]["ticks"], 60);
    let (_, text) = runs(&["--objective-only", "--json"]);
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 3);
    let (code, text) = runs(&["--game-status", "won", "--json"]);
    assert_eq!(code, Some(0));
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["run_id"], win_id.as_str());
    let (code, text) = runs(&["--game-status", "running", "--source", "experiment", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap().as_array().unwrap().len(), 0);
    let _ = &plain_id;

    // Dataset creation from runs is unaffected.
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "gf", "--kind", "evaluation", "--from-run", &win_id, "--from-run", &lose_id]).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));

    // Bad values / flags => exit 2.
    for args in [
        vec!["--game-status", "bogus"],
        vec!["--game-status"],
        vec!["--min-ticks", "abc"],
        vec!["--max-ticks", "-1"],
        vec!["--min-ticks", "60", "--max-ticks", "10"],
        vec!["--objective-only=yes"],
        vec!["--json", "--game-status"],
    ] {
        let (code, _) = runs(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_create_from_game_status_filters() {
    let root = std::env::temp_dir().join(format!("headless-dsgf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let noobj = root.join("noobj.game.toml");
    std::fs::write(&noobj, "[controls]\nkind = \"player\"\n").unwrap();
    let lose_sc = lose_sidecar(&root);
    let play = |args: &[&str]| -> (String, serde_json::Value) {
        let out = bin().arg("play").arg(&scenario).args(args).arg("--no-asserts").arg("--out").arg(&store).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        (v["run_id"].as_str().unwrap().to_string(), v)
    };
    let (win_id, win_v) = play(&["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--inputs", win_in.to_str().unwrap()]);
    let (lose_id, _) = play(&["--steps", "120", "--game", &lose_sc]);
    let (run60_id, _) = play(&["--game", objective_sidecar(), "--steps", "60"]);
    let (noobj_id, _) = play(&["--steps", "10", "--game", noobj.to_str().unwrap()]);
    // Plain (non-game) run.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();
    // Experiment (2 sweep variants, no game metadata) for --from-experiment combination.
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"dsgf-exp\"\nbase = \"demo.toml\"\nsteps = 10\nsample_every = 5\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());

    let create = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().args(["dataset", "create"]).arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let cov_runs = |name: &str| -> (Vec<String>, serde_json::Value, String) {
        let out = bin().arg("stats").arg(&store).args(["--dataset", name]).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
        let runs: Vec<String> = v["runs"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect();
        (runs, v, text)
    };

    // 1. --from-game-status won only.
    let (code, text) = create(&["--name", "won", "--kind", "demonstrations", "--from-game-status", "won"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("created won v1") && text.contains("from 1 run(s) [demonstrations]"), "{text}");
    let (runs, v, stext) = cov_runs("won");
    assert_eq!(runs, vec![win_id.clone()]);
    assert_eq!(v["record_count"], 121);
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["runs"], 1);
    assert!((v["games"]["win_rate"].as_f64().unwrap() - 1.0).abs() < 1e-6);
    assert!(stext.contains("games: won=1 lost=0 running=0"), "{stext}");
    // Export reflects the filtered membership.
    let jsonl = root.join("won.jsonl");
    let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "won", "--out"]).arg(&jsonl).output().unwrap();
    assert!(out.status.success());
    let exported = std::fs::read_to_string(&jsonl).unwrap();
    assert_eq!(exported.lines().count(), 121);
    assert!(exported.lines().all(|l| l.contains(&format!("\"run_id\":\"{win_id}\""))));

    // 2. running + objective-only => only the 60-step game run (not the objective-less one).
    let (code, text) = create(&["--name", "runobj", "--kind", "evaluation", "--from-game-status", "running", "--objective-only"]);
    assert_eq!(code, Some(0), "{text}");
    let (runs, v, _) = cov_runs("runobj");
    assert_eq!(runs, vec![run60_id.clone()]);
    assert_eq!(v["games"]["running"], 1);
    // 3. running without objective-only => both running runs (incl. objective-less).
    let (code, _) = create(&["--name", "runall", "--kind", "evaluation", "--from-game-status", "running"]);
    assert_eq!(code, Some(0));
    let (runs, v, _) = cov_runs("runall");
    assert_eq!(runs.len(), 2);
    assert!(runs.contains(&run60_id) && runs.contains(&noobj_id));
    assert_eq!(v["games"]["running"], 1); // only objective runs counted in games summary

    // 4. objective-only + ticks window => win only (60 < 116 <= 119).
    let (code, _) = create(&["--name", "fast", "--kind", "evaluation", "--objective-only", "--min-ticks", "61", "--max-ticks", "119"]);
    assert_eq!(code, Some(0));
    assert_eq!(cov_runs("fast").0, vec![win_id.clone()]);
    // 5. lost + min-ticks 100 => lose only (120).
    let (code, _) = create(&["--name", "slow", "--kind", "evaluation", "--from-game-status", "lost", "--min-ticks", "100"]);
    assert_eq!(code, Some(0));
    assert_eq!(cov_runs("slow").0, vec![lose_id.clone()]);

    // 6. Combined with --from-experiment: sweep runs + won run.
    let (code, text) = create(&["--name", "mixed", "--kind", "evaluation", "--from-experiment", "dsgf-exp", "--from-game-status", "won"]);
    assert_eq!(code, Some(0), "{text}");
    let (runs, v, stext) = cov_runs("mixed");
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert!(runs.contains(&win_id));
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["runs"], 1);
    assert!(stext.contains("games: won=1 lost=0 running=0"), "{stext}");

    // 7. Combined with --from-run and deduped against the game filter match.
    let (code, _) = create(&["--name", "dedup", "--kind", "other", "--from-run", &win_id, "--from-run", &win_id, "--from-game-status", "won"]);
    assert_eq!(code, Some(0));
    let (runs, _, _) = cov_runs("dedup");
    assert_eq!(runs, vec![win_id.clone()]);
    let (code, _) = create(&["--name", "withplain", "--kind", "other", "--from-run", &plain_id, "--from-game-status", "won"]);
    assert_eq!(code, Some(0));
    let (runs, _, _) = cov_runs("withplain");
    assert_eq!(runs.len(), 2);
    assert!(runs.contains(&plain_id) && runs.contains(&win_id));

    // 8. No-match filter => exit 1, clear message, no dataset created.
    let (code, text) = create(&["--name", "nomatch", "--kind", "other", "--from-game-status", "lost", "--min-ticks", "500"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("DATASET FAILED: no runs match game filters")
            && text.contains("game_status=lost")
            && text.contains("min_ticks=500")
            && text.contains(&store.display().to_string()),
        "{text}"
    );
    let out = bin().arg("dataset").arg("list").arg(&store).output().unwrap();
    assert!(!String::from_utf8(out.stdout).unwrap().contains("nomatch"));

    // 9. Bad values / flags => exit 2.
    for args in [
        vec!["--name", "b", "--kind", "other", "--from-game-status", "bogus"],
        vec!["--name", "b", "--kind", "other", "--min-ticks", "abc"],
        vec!["--name", "b", "--kind", "other", "--max-ticks", "-1"],
        vec!["--name", "b", "--kind", "other", "--min-ticks", "60", "--max-ticks", "10"],
        vec!["--name", "b", "--kind", "other", "--from-game-status"],
        vec![], // missing name/kind
    ] {
        let (code, _) = create(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    let _ = (win_v, plain_id);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_add_run_with_game_status_filters() {
    let root = std::env::temp_dir().join(format!("headless-addgf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let play = |args: &[&str]| -> String {
        let out = bin().arg("play").arg(&scenario).args(args).arg("--no-asserts").arg("--out").arg(&store).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let lose_sc = lose_sidecar(&root);
    let win_id = play(&["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--inputs", win_in.to_str().unwrap()]);
    let lose_id = play(&["--steps", "120", "--game", &lose_sc]);
    let run60_id = play(&["--game", objective_sidecar(), "--steps", "60"]);
    // Plain base run for the starting dataset.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();

    let add = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().args(["dataset", "add-run"]).arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let stats_ds = |name: &str, ver: Option<&str>| -> (Vec<String>, serde_json::Value, String) {
        let mut args = vec!["stats".to_string(), store.display().to_string(), "--dataset".to_string(), name.to_string()];
        if let Some(v) = ver {
            args.push("--version".to_string());
            args.push(v.to_string());
        }
        let out = bin().args(&args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
        let runs: Vec<String> = v["runs"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect();
        (runs, v, text)
    };

    // Base dataset with the plain run => v1.
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "ds", "--kind", "demonstrations", "--from-run", &plain_id]).output().unwrap();
    assert!(out.status.success());
    let v1_bytes = std::fs::read(store.join("datasets/ds/v1/manifest.toml")).unwrap();

    // Add won runs via game filter => v2, old v1 untouched.
    let (code, text) = add(&["--name", "ds", "--from-game-status", "won", "--split", "val"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dataset ds v2"), "{text}");
    assert!(text.contains(&format!("add-run {win_id} split=val")), "{text}");
    assert!(text.contains("runs=2"), "{text}");
    assert_eq!(std::fs::read(store.join("datasets/ds/v1/manifest.toml")).unwrap(), v1_bytes);
    let (runs, v, stext) = stats_ds("ds", None);
    assert_eq!(runs.len(), 2);
    assert!(runs.contains(&plain_id) && runs.contains(&win_id));
    assert_eq!(v["version"], 2);
    assert_eq!(v["splits"]["val"]["record_count"], 121);
    assert_eq!(v["splits"]["train"]["record_count"], 5);
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["runs"], 1);
    assert!(stext.contains("games: won=1 lost=0 running=0"), "{stext}");
    let (runs1, v1, _) = stats_ds("ds", Some("1"));
    assert_eq!(runs1, vec![plain_id.clone()]);
    assert_eq!(v1["version"], 1);
    assert!(v1.get("games").is_none());

    // Mixed --run + game filter: lose run + running objective run => v3 (single bump, union).
    let (code, text) = add(&["--name", "ds", "--run", &lose_id, "--from-game-status", "running", "--objective-only", "--run", &run60_id, "--split", "test"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dataset ds v3"), "{text}");
    assert!(text.contains(&format!("add-run {lose_id},{run60_id} split=test")), "{text}");
    assert!(text.contains("runs=4"), "{text}");
    assert_eq!(std::fs::read(store.join("datasets/ds/v1/manifest.toml")).unwrap(), v1_bytes);
    let (runs, v, stext) = stats_ds("ds", None);
    assert_eq!(runs.len(), 4);
    assert!(runs.contains(&lose_id) && runs.contains(&run60_id));
    assert_eq!(v["version"], 3);
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["lost"], 1);
    assert_eq!(v["games"]["running"], 1);
    assert!(stext.contains("games: won=1 lost=1 running=1"), "{stext}");
    assert_eq!(v["splits"]["test"]["record_count"], 121 + 61);
    // v2 is untouched (still 2 runs, no test split records).
    let (runs2, v2, _) = stats_ds("ds", Some("2"));
    assert_eq!(runs2.len(), 2);
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["splits"]["test"]["record_count"], 0);

    // Union/dedupe on a fresh dataset: --run win + filter won => win added once.
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "ds2", "--kind", "other", "--from-run", &plain_id]).output().unwrap();
    assert!(out.status.success());
    let (code, text) = add(&["--name", "ds2", "--run", &win_id, "--from-game-status", "won"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dataset ds2 v2") && text.contains("runs=2"), "{text}");
    let (runs, _, _) = stats_ds("ds2", None);
    assert_eq!(runs.len(), 2);

    // No-match filter => exit 1 with clear message, no new version.
    let (code, text) = add(&["--name", "ds", "--from-game-status", "lost", "--min-ticks", "500"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("DATASET FAILED: no runs match game filters")
            && text.contains("game_status=lost")
            && text.contains("min_ticks=500"),
        "{text}"
    );
    let (_, v, _) = stats_ds("ds", None);
    assert_eq!(v["version"], 3, "no new version on no-match");
    assert!(!store.join("datasets/ds/v4").exists());

    // Already-present run via filter => failure exit 1, no version bump.
    let (code, text) = add(&["--name", "ds", "--from-game-status", "won"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("DATASET FAILED") && text.contains("already in dataset"), "{text}");
    let (_, v, _) = stats_ds("ds", None);
    assert_eq!(v["version"], 3);

    // Bad values / missing source => exit 2.
    for args in [
        vec!["--name", "ds", "--from-game-status", "bogus"],
        vec!["--name", "ds", "--min-ticks", "abc"],
        vec!["--name", "ds", "--max-ticks", "-1"],
        vec!["--name", "ds", "--min-ticks", "50", "--max-ticks", "10"],
        vec!["--name", "ds", "--from-game-status"],
        vec!["--name", "ds"], // neither --run nor game filters
        vec!["--run", &win_id], // missing --name
    ] {
        let (code, _) = add(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stats_all_store_overview() {
    let root = std::env::temp_dir().join(format!("headless-overview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    // Play win + lose (lose via a max_steps=120 sidecar; game_demo has no timer).
    let lose_sc = lose_sidecar(&root);
    let out = bin().arg("play").arg(&scenario).args(["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--no-asserts", "--inputs"]).arg(&win_in).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let win_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let win_id = win_v["run_id"].as_str().unwrap().to_string();
    let out = bin().arg("play").arg(&scenario).args(["--game", &lose_sc, "--steps", "120", "--no-asserts", "--out"]).arg(&store).output().unwrap();
    assert!(out.status.success());
    let lose_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let lose_id = lose_v["run_id"].as_str().unwrap().to_string();
    // Plain record run.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    // Sweep experiment (2 variants) in the same store.
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"ov-exp\"\nname = \"Overview sweep\"\nbase = \"demo.toml\"\nsteps = 10\nsample_every = 5\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    // Dataset of win + lose.
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "ovset", "--kind", "evaluation", "--from-run", &win_id, "--from-run", &lose_id]).output().unwrap();
    assert!(out.status.success());

    let before: Vec<std::path::PathBuf> = std::fs::read_dir(&store).unwrap().map(|e| e.unwrap().path()).collect();
    let mut before_sorted = before.clone();
    before_sorted.sort();

    let out = bin().arg("stats").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("runs=5"), "{text}");
    assert!(text.contains("datasets=1 (1 version(s))  experiments=1"), "{text}");
    assert!(text.contains("sources: experiment=1 policy=2 sweep=2"), "{text}");
    assert!(text.contains("scenarios:"), "{text}");
    assert!(text.contains("seeds: 3 distinct (1..41)"), "{text}");
    assert!(text.contains("games: won=1 lost=1 running=0 win_rate=0.50 avg_ticks=118.0"), "{text}");
    assert!(text.contains("game_meta_runs=2  action_script_runs=1"), "{text}");
    assert!(text.contains("dataset ovset latest=v1 versions=[1] runs=2 records=242"), "{text}");
    assert!(text.contains("experiment ov-exp status=completed variants=2 runs=2 name=Overview sweep"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["run_count"], 5);
    assert_eq!(v["dataset_count"], 1);
    assert_eq!(v["dataset_version_count"], 1);
    assert_eq!(v["experiment_count"], 1);
    // Records: win 121 + lose 121 + plain 5 + sweep 2 * 3 = 253.
    assert_eq!(v["record_count_estimated"], 253);
    assert_eq!(v["by_source"]["policy"], 2);
    assert_eq!(v["by_source"]["sweep"], 2);
    assert_eq!(v["by_source"]["experiment"], 1);
    assert_eq!(v["distinct_seeds"], 3);
    assert_eq!(v["seed_min"], 1);
    assert_eq!(v["seed_max"], 41);
    assert_eq!(v["games"]["won"], 1);
    assert_eq!(v["games"]["lost"], 1);
    assert!((v["games"]["win_rate"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert_eq!(v["runs_with_game_meta"], 2);
    assert_eq!(v["runs_with_action_script"], 1);
    assert_eq!(v["datasets"][0]["name"], "ovset");
    assert_eq!(v["datasets"][0]["run_count"], 2);
    assert_eq!(v["datasets"][0]["record_count"], 242);
    assert_eq!(v["experiments"][0]["experiment_id"], "ov-exp");
    // Read-only: no new entries in the store root.
    let mut after_sorted: Vec<std::path::PathBuf> = std::fs::read_dir(&store).unwrap().map(|e| e.unwrap().path()).collect();
    after_sorted.sort();
    assert_eq!(before_sorted, after_sorted);

    // Conflicts with other selectors => exit 2.
    for args in [
        vec!["--all", "--run", win_id.as_str()],
        vec!["--all", "--dataset", "ovset"],
        vec!["--all", "--experiment", "ov-exp"],
    ] {
        let out = bin().arg("stats").arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }

    // Empty store: zeros + message, exit 0.
    let empty = root.join("empty-store");
    std::fs::create_dir_all(&empty).unwrap();
    let out = bin().arg("stats").arg(&empty).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("empty (0 runs, 0 datasets, 0 experiments)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["run_count"], 0);
    assert_eq!(v["record_count_estimated"], 0);
    assert_eq!(v["dataset_count"], 0);
    assert_eq!(v["experiment_count"], 0);
    assert!(v.get("games").is_none());
    assert_eq!(v["datasets"].as_array().unwrap().len(), 0);
    assert_eq!(v["experiments"].as_array().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_export_game_outcome_filters() {
    let root = std::env::temp_dir().join(format!("headless-expgf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let play = |args: &[&str]| -> String {
        let out = bin().arg("play").arg(&scenario).args(args).arg("--no-asserts").arg("--out").arg(&store).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let lose_sc = lose_sidecar(&root);
    let win_id = play(&["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--inputs", win_in.to_str().unwrap()]);
    let lose_id = play(&["--steps", "120", "--game", &lose_sc]);
    let run60_id = play(&["--game", objective_sidecar(), "--steps", "60"]);
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();
    // Dataset with win + lose + plain (NOT the 60-step running run).
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "mix", "--kind", "evaluation", "--from-run", &win_id, "--from-run", &lose_id, "--from-run", &plain_id])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));

    let export = |args: &[&str], file: &str| -> (Option<i32>, String, String, std::path::PathBuf) {
        let out_path = root.join(file);
        let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "mix", "--out"]).arg(&out_path).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let content = std::fs::read_to_string(&out_path).unwrap_or_default();
        (out.status.code(), text, content, out_path)
    };

    // Default unchanged: 121 + 121 + 5 = 247 lines, no scope bracket in output.
    let (code, text, content, _) = export(&[], "all.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(content.lines().count(), 247);
    assert!(text.contains("247 lines"), "{text}");
    assert!(!text.contains('['), "{text}");

    // --game-status won => only the winning run's records.
    let (code, text, content, _) = export(&["--game-status", "won"], "won.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported mix v1 [game_status=won]"), "{text}");
    assert_eq!(content.lines().count(), 121);
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{win_id}\""))), "only win run");
    // --game-status lost
    let (code, _, content, _) = export(&["--game-status", "lost"], "lost.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(content.lines().count(), 121);
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{lose_id}\""))));
    // --objective-only => win + lose = 242.
    let (code, text, content, _) = export(&["--objective-only"], "obj.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(content.lines().count(), 242);
    // Combined ticks + objective-only.
    let (code, _, content, _) = export(&["--objective-only", "--min-ticks", "118", "--max-ticks", "150"], "slow.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(content.lines().count(), 121);
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{lose_id}\""))));
    let (code, _, content, _) = export(&["--objective-only", "--min-ticks", "61", "--max-ticks", "119"], "fast.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(content.lines().count(), 121);
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{win_id}\""))));
    // Combined with --split.
    let (code, text, content, _) = export(&["--split", "train", "--game-status", "won"], "train-won.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("[split=train game_status=won]"), "{text}");
    assert_eq!(content.lines().count(), 121);
    // No match cases => exit 1 with EXPORT FAILED naming filters.
    let (code, text, _, _) = export(&["--game-status", "running"], "none.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("EXPORT FAILED: no records match") && text.contains("game_status=running"), "{text}");
    let (code, text, _, _) = export(&["--split", "val", "--game-status", "won"], "empty.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("EXPORT FAILED") && text.contains("split=val") && text.contains("game_status=won"), "{text}");
    let (code, text, _, _) = export(&["--run", &lose_id, "--game-status", "won"], "and.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no records match"), "{text}");
    assert!(!root.join("none.jsonl").exists(), "no output file on empty filter");

    // CSV honors game filters: 121 records * entity_count rows + header.
    let won_first: serde_json::Value =
        serde_json::from_str(std::fs::read_to_string(root.join("won.jsonl")).unwrap().lines().next().unwrap()).unwrap();
    let entity_count = won_first["entity_count"].as_u64().unwrap();
    assert!(entity_count > 0);
    let csv = root.join("won.csv");
    let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "mix", "--game-status", "won", "--out"]).arg(&csv).output().unwrap();
    assert!(out.status.success());
    let csv_text = std::fs::read_to_string(&csv).unwrap();
    assert_eq!(csv_text.lines().count() as u64, 121 * entity_count + 1);
    let _ = &run60_id;

    // Bad values / flags => exit 2.
    for args in [
        vec!["--game-status", "bogus"],
        vec!["--game-status"],
        vec!["--min-ticks", "abc"],
        vec!["--max-ticks", "-1"],
        vec!["--min-ticks", "60", "--max-ticks", "10"],
        vec!["--bogus", "x"],
    ] {
        let (code, _, _, _) = export(&args, "bad.jsonl");
        assert_eq!(code, Some(2), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn seed_override_run_record_play() {
    let root = std::env::temp_dir().join(format!("headless-seedov-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo = demo_path();
    let demo_text = std::fs::read_to_string(&demo).unwrap();
    let native_seed: u64 = demo_text
        .lines()
        .find_map(|l| l.strip_prefix("seed = "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_ne!(native_seed, 7);

    let run = |args: &[&str]| -> serde_json::Value {
        let out = bin().arg("run").arg(&demo).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    // run: no override == explicit native seed; override twice identical; different seed differs.
    let base = run(&["--steps", "12"]);
    let same = run(&["--steps", "12", "--seed", &native_seed.to_string()]);
    assert_eq!(base["final_state_hash"], same["final_state_hash"]);
    let s7a = run(&["--steps", "12", "--seed", "7"]);
    let s7b = run(&["--steps", "12", "--seed", "7"]);
    assert_eq!(s7a["final_state_hash"], s7b["final_state_hash"]);
    assert_eq!(s7a["seed"], 7);
    assert_ne!(s7a["final_state_hash"], base["final_state_hash"]);
    // run bad seed => exit 2.
    let out = bin().arg("run").arg(&demo).args(["--steps", "4", "--seed", "abc"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("run").arg(&demo).args(["--steps", "4", "--seed"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // record: manifest records override seed; deterministic; native seed matches default run id.
    let rec = |args: &[&str], store: &std::path::Path| -> (serde_json::Value, String) {
        let out = bin().arg("record").arg(&demo).arg("--out").arg(store).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        (serde_json::from_str(text.lines().next().unwrap()).unwrap(), text)
    };
    let (r7a, _) = rec(&["--steps", "12", "--sample", "3", "--source", "experiment", "--seed", "7"], &root.join("rs1"));
    let (r7b, _) = rec(&["--steps", "12", "--sample", "3", "--source", "experiment", "--seed", "7"], &root.join("rs2"));
    assert_eq!(r7a["seed"], 7);
    assert_eq!(r7a["run_id"], r7b["run_id"]);
    assert_eq!(r7a["data_hash"], r7b["data_hash"]);
    let rid7 = r7a["run_id"].as_str().unwrap();
    let m7 = std::fs::read_to_string(root.join("rs1/runs").join(rid7).join("manifest.toml")).unwrap();
    assert!(m7.contains("seed = 7"), "{m7}");
    assert_eq!(
        std::fs::read(root.join("rs1/runs").join(rid7).join("data.jsonl")).unwrap(),
        std::fs::read(root.join("rs2/runs").join(rid7).join("data.jsonl")).unwrap()
    );
    let (rdef, _) = rec(&["--steps", "12", "--sample", "3", "--source", "experiment"], &root.join("rs3"));
    let (rnat, _) = rec(&["--steps", "12", "--sample", "3", "--source", "experiment", "--seed", &native_seed.to_string()], &root.join("rs4"));
    assert_eq!(rdef["run_id"], rnat["run_id"], "native seed override matches default recording");
    assert_eq!(rdef["data_hash"], rnat["data_hash"]);
    assert_ne!(rid7, rdef["run_id"].as_str().unwrap());
    assert_ne!(r7a["final_state_hash"], rdef["final_state_hash"]);
    let out = bin().arg("record").arg(&demo).arg("--out").arg(&root).args(["--steps", "4", "--seed", "x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("record").arg(&demo).arg("--out").arg(&root).args(["--steps", "4", "--seed"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // record with action script + seed override.
    let sc = root.join("sc.toml");
    std::fs::write(&sc, "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.1, 0.0, 0.0]\nparams = { size = 0.05 }\n").unwrap();
    let script = root.join("a.jsonl");
    std::fs::write(&script, "{\"step\": 0, \"action\": {\"kind\": \"impulse\", \"entity\": 0, \"delta\": [0.5, 0.2, 0.0]}}\n").unwrap();
    let rec_action = |store: &str, seed: &str| -> serde_json::Value {
        let out = bin().arg("record").arg(&sc).arg("--out").arg(root.join(store)).args(["--steps", "6", "--sample", "2", "--source", "policy", "--action-script"]).arg(&script).args(["--seed", seed]).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    let a9 = rec_action("sa", "9");
    let a9b = rec_action("sb", "9");
    let a10 = rec_action("sc", "10");
    assert_eq!(a9["seed"], 9);
    assert_eq!(a9["run_id"], a9b["run_id"]);
    assert_eq!(a9["data_hash"], a9b["data_hash"]);
    assert_eq!(a9["actions_applied"], 1);
    assert_ne!(a9["run_id"], a10["run_id"]);
    let ma = std::fs::read_to_string(root.join("sa/runs").join(a9["run_id"].as_str().unwrap()).join("manifest.toml")).unwrap();
    assert!(ma.contains("seed = 9") && ma.contains("action_script_hash"), "{ma}");

    // play with seed override: manifest seed + deterministic; different seed changes hash.
    // Use the particle demo (has a spawn rule => seed affects the world) with a
    // generic target-0 control sidecar.
    let game_scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let seed_sidecar = root.join("seed.game.toml");
    std::fs::write(&seed_sidecar, "[controls]\ntarget = 0\n").unwrap();
    let spawn_scenario = demo_path();
    let play = |seed: &str, store: &str| -> serde_json::Value {
        let out = bin().arg("play").arg(&spawn_scenario).arg("--game").arg(&seed_sidecar).args(["--steps", "10", "--no-asserts", "--seed", seed, "--out"]).arg(root.join(store)).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    let p7a = play("7", "ps1");
    let p7b = play("7", "ps2");
    let p8 = play("8", "ps3");
    assert_eq!(p7a["seed"], 7);
    assert_eq!(p7a["run_id"], p7b["run_id"]);
    assert_eq!(p7a["final_state_hash"], p7b["final_state_hash"]);
    assert_eq!(p7a["data_hash"], p7b["data_hash"]);
    assert_ne!(p7a["final_state_hash"], p8["final_state_hash"]);
    let pm = std::fs::read_to_string(root.join("ps1/runs").join(p7a["run_id"].as_str().unwrap()).join("manifest.toml")).unwrap();
    assert!(pm.contains("seed = 7"), "{pm}");
    let out = bin().arg("play").arg(&game_scenario).args(["--steps", "4", "--seed", "bad"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("play").arg(&game_scenario).args(["--steps", "4", "--seed"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // Usage text mentions --seed for all three commands.
    let help = |args: &[&str]| -> String {
        let out = bin().args(args).output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(help(&["--help"]).contains("[--seed N]"));
    assert!(help(&["record", "--help"]).contains("[--seed N]"));
    assert!(help(&["play", "--help"]).contains("[--seed N]"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn play_tags_notes_in_manifest_and_runs_filter() {
    let root = std::env::temp_dir().join(format!("headless-playtags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let out = bin()
        .arg("play")
        .arg(&scenario)
        .args(["--steps", "10", "--no-asserts", "--tag", "suite=play", "--tag", "env=ci", "--notes", "scripted play run", "--out"])
        .arg(&store)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let rid = v["run_id"].as_str().unwrap().to_string();
    let manifest = std::fs::read_to_string(store.join("runs").join(&rid).join("manifest.toml")).unwrap();
    assert!(manifest.contains("\"env=ci\"") && manifest.contains("\"suite=play\""), "{manifest}");
    assert!(manifest.contains("notes = \"scripted play run\""), "{manifest}");
    // Tag filters find the run (AND semantics, repeatable).
    let out = bin().arg("runs").arg(&store).args(["--tag", "suite=play", "--tag", "env=ci"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains(&rid), "{text}");
    let out = bin().arg("runs").arg(&store).args(["--tag", "env=ci", "--json"]).output().unwrap();
    let arr: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["run_id"], rid.as_str());
    assert_eq!(arr[0]["notes"], "scripted play run");
    let out = bin().arg("runs").arg(&store).args(["--tag", "env=prod"]).output().unwrap();
    assert!(String::from_utf8(out.stdout).unwrap().contains("no runs"));
    // Deterministic with tags/notes: same command => same run id.
    let out = bin()
        .arg("play")
        .arg(&scenario)
        .args(["--steps", "10", "--no-asserts", "--tag", "suite=play", "--tag", "env=ci", "--notes", "scripted play run"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v2: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(v2["run_id"], rid.as_str());
    // Malformed / missing tag or notes values => exit 2.
    for args in [
        vec!["--steps", "4", "--tag", "noequals"],
        vec!["--steps", "4", "--tag", "=value"],
        vec!["--steps", "4", "--tag"],
        vec!["--steps", "4", "--notes"],
    ] {
        let out = bin().arg("play").arg(&scenario).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    // Usage mentions the flags.
    let help = String::from_utf8(bin().args(["play", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("--tag k=v") && help.contains("--notes text"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_create_and_add_run_generic_from_filters() {
    let root = std::env::temp_dir().join(format!("headless-genf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let rec = |args: &[&str]| -> String {
        let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let alpha_ci = rec(&["--steps", "4", "--sample", "2", "--source", "experiment", "--tag", "suite=alpha", "--tag", "env=ci"]); // 3 recs
    let beta_ci = rec(&["--steps", "6", "--sample", "2", "--source", "manual", "--tag", "suite=beta", "--tag", "env=ci"]); // 4 recs
    let alpha_prod = rec(&["--steps", "8", "--sample", "2", "--source", "experiment", "--tag", "suite=alpha", "--tag", "env=prod"]); // 5 recs
    // Sweep experiment with seeds 1,2 (source=sweep, scenario path "demo.toml").
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"genf-exp\"\nbase = \"demo.toml\"\nsteps = 10\nsample_every = 5\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let sweep_ids: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| l.contains("run=run-"))
        .map(|l| l.split("run=").nth(1).unwrap().split_whitespace().next().unwrap().to_string())
        .collect();
    assert_eq!(sweep_ids.len(), 2);

    let create = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().args(["dataset", "create"]).arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let runs_of = |name: &str| -> (Vec<String>, serde_json::Value) {
        let out = bin().arg("stats").arg(&store).args(["--dataset", name]).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
        let runs: Vec<String> = v["runs"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect();
        (runs, v)
    };
    let set = |v: Vec<String>| -> std::collections::BTreeSet<String> { v.into_iter().collect() };

    // --from-source sweep
    let (code, text) = create(&["--name", "bysrc", "--kind", "other", "--from-source", "sweep"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("from 2 run(s)"), "{text}");
    let (runs, v) = runs_of("bysrc");
    assert_eq!(set(runs), set(sweep_ids.clone()));
    assert_eq!(v["record_count"], 6);
    // --from-source experiment
    let (code, _) = create(&["--name", "byexp", "--kind", "other", "--from-source", "experiment"]);
    assert_eq!(code, Some(0));
    let (runs, v) = runs_of("byexp");
    assert_eq!(set(runs), set(vec![alpha_ci.clone(), alpha_prod.clone()]));
    assert_eq!(v["record_count"], 3 + 5);
    // --from-tag (repeatable AND)
    let (code, _) = create(&["--name", "bytag", "--kind", "other", "--from-tag", "env=ci"]);
    assert_eq!(code, Some(0));
    assert_eq!(set(runs_of("bytag").0), set(vec![alpha_ci.clone(), beta_ci.clone()]));
    let (code, _) = create(&["--name", "bytag2", "--kind", "other", "--from-tag", "suite=alpha", "--from-tag", "env=prod"]);
    assert_eq!(code, Some(0));
    assert_eq!(runs_of("bytag2").0, vec![alpha_prod.clone()]);
    // --from-scenario substring (all 5 runs contain demo.toml in scenario path)
    let (code, _) = create(&["--name", "byscen", "--kind", "other", "--from-scenario", "demo.toml"]);
    assert_eq!(code, Some(0));
    assert_eq!(runs_of("byscen").0.len(), 5);
    // --from-seed 1 => only sweep variant seed 1
    let (code, _) = create(&["--name", "byseed", "--kind", "other", "--from-seed", "1"]);
    assert_eq!(code, Some(0));
    assert_eq!(runs_of("byseed").0.len(), 1);
    assert!(runs_of("byseed").0[0].starts_with("run-"));
    // Combinations: source + tag; union with --from-experiment dedupes; union with --from-run.
    let (code, _) = create(&["--name", "combo", "--kind", "other", "--from-source", "experiment", "--from-tag", "env=prod"]);
    assert_eq!(code, Some(0));
    assert_eq!(runs_of("combo").0, vec![alpha_prod.clone()]);
    let (code, _) = create(&["--name", "dedup", "--kind", "other", "--from-experiment", "genf-exp", "--from-source", "sweep"]);
    assert_eq!(code, Some(0));
    assert_eq!(set(runs_of("dedup").0), set(sweep_ids.clone()));
    let (code, _) = create(&["--name", "union", "--kind", "other", "--from-run", &alpha_ci, "--from-source", "manual"]);
    assert_eq!(code, Some(0));
    assert_eq!(set(runs_of("union").0), set(vec![alpha_ci.clone(), beta_ci.clone()]));

    // No match => exit 1 with clear error naming active filters.
    let (code, text) = create(&["--name", "nomatch", "--kind", "other", "--from-source", "policy"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("DATASET FAILED: no runs match filters (source=policy)"), "{text}");
    let (code, text) = create(&["--name", "nomatch2", "--kind", "other", "--from-scenario", "no-such-scene"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no runs match filters") && text.contains("scenario~no-such-scene"), "{text}");

    // add-run supports the same generic filters (new version, union + dedupe).
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "ds", "--kind", "other", "--from-run", &alpha_ci]).output().unwrap();
    assert!(out.status.success());
    let out = bin().args(["dataset", "add-run"]).arg(&store).args(["--name", "ds", "--from-source", "sweep", "--split", "val"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("dataset ds v2") && text.contains("runs=3"), "{text}");
    let (runs, v) = runs_of("ds");
    assert_eq!(runs.len(), 3);
    assert!(runs.contains(&alpha_ci));
    assert_eq!(v["splits"]["val"]["record_count"], 6);
    let out = bin().args(["dataset", "add-run"]).arg(&store).args(["--name", "ds", "--from-tag", "suite=beta"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("dataset ds v3") && text.contains("runs=4"), "{text}");
    assert_eq!(set(runs_of("ds").0), set(vec![alpha_ci.clone(), beta_ci.clone(), sweep_ids[0].clone(), sweep_ids[1].clone()]));
    let out = bin().args(["dataset", "add-run"]).arg(&store).args(["--name", "ds", "--from-source", "policy"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("no runs match filters (source=policy)"), "{text}");
    assert_eq!(runs_of("ds").1["version"], 3, "no version bump on no match");

    // Bad values / missing values => exit 2 (create and add-run).
    for args in [
        vec!["--name", "b", "--kind", "other", "--from-source", "nope"],
        vec!["--name", "b", "--kind", "other", "--from-seed", "abc"],
        vec!["--name", "b", "--kind", "other", "--from-seed", "-1"],
        vec!["--name", "b", "--kind", "other", "--from-tag", "noequals"],
        vec!["--name", "b", "--kind", "other", "--from-source"],
        vec!["--name", "b", "--kind", "other", "--from-seed"],
        vec!["--name", "b", "--kind", "other"], // no source selected
    ] {
        let (code, _) = create(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    for args in [
        vec!["--name", "ds", "--from-source", "nope"],
        vec!["--name", "ds", "--from-seed", "abc"],
        vec!["--name", "ds", "--from-tag", "noequals"],
        vec!["--name", "ds", "--from-source"],
    ] {
        let out = bin().args(["dataset", "add-run"]).arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    // Usage/help mentions generic filters.
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("--from-source") && help.contains("--from-tag") && help.contains("--from-scenario") && help.contains("--from-seed"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_export_run_metadata_filters() {
    let root = std::env::temp_dir().join(format!("headless-expmeta-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let rec = |args: &[&str]| -> String {
        let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let a = rec(&["--steps", "4", "--sample", "2", "--source", "experiment", "--tag", "suite=alpha", "--tag", "env=ci"]); // 3 recs
    let b = rec(&["--steps", "6", "--sample", "2", "--source", "manual", "--tag", "suite=beta", "--tag", "env=ci"]); // 4 recs
    // Sweep with seeds 1,2 (source=sweep, scenario_path "demo.toml", 3 recs each).
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"meta-exp\"\nbase = \"demo.toml\"\nsteps = 10\nsample_every = 5\n[sweep]\nseed = [1, 2]\n").unwrap();
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let sweep_ids: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| l.contains("run=run-"))
        .map(|l| l.split("run=").nth(1).unwrap().split_whitespace().next().unwrap().to_string())
        .collect();
    assert_eq!(sweep_ids.len(), 2);
    // Winning play run (source=policy, scenario game_demo.toml, seed 41, tag suite=game, 121 recs).
    let game_sc = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let out = bin().arg("play").arg(&game_sc).args(["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--no-asserts", "--tag", "suite=game", "--inputs"]).arg(&win_in).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let win_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let win_id = win_v["run_id"].as_str().unwrap().to_string();
    // Dataset with all 5 runs (134 records total).
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "md", "--kind", "evaluation", "--from-run", &a, "--from-run", &b, "--from-experiment", "meta-exp", "--from-run", &win_id])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));

    let export = |args: &[&str], file: &str| -> (Option<i32>, String, std::path::PathBuf) {
        let out_path = root.join(file);
        let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "md", "--out"]).arg(&out_path).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap(), out_path)
    };
    let count = |p: &std::path::Path| std::fs::read_to_string(p).unwrap().lines().count();

    // Default unchanged: 134 lines, no scope bracket.
    let (code, text, p) = export(&[], "all.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(count(&p), 134);
    assert!(!text.contains('['), "{text}");

    // --source sweep => 2 sweep runs (6 records).
    let (code, text, p) = export(&["--source", "sweep"], "src.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported md v1 [source=sweep]"), "{text}");
    assert_eq!(count(&p), 6);
    let data = std::fs::read_to_string(&p).unwrap();
    assert!(data.lines().all(|l| l.contains(&format!("\"run_id\":\"{}\"", sweep_ids[0])) || l.contains(&format!("\"run_id\":\"{}\"", sweep_ids[1]))));
    let (code, _, p) = export(&["--source", "experiment"], "srcexp.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 3);
    // --tag (AND) and --tag combo.
    let (code, _, p) = export(&["--tag", "env=ci"], "tag.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 7);
    let (code, _, p) = export(&["--tag", "suite=alpha", "--tag", "env=ci"], "tag2.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 3);
    // --scenario substring.
    let (code, _, p) = export(&["--scenario", "scenarios/demo.toml"], "scen.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 7); // record runs only (sweep scenario_path is "demo.toml")
    let (code, _, p) = export(&["--scenario", "game_demo"], "scen2.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 121);
    // --seed.
    let (code, _, p) = export(&["--seed", "1"], "seed1.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 3);
    assert!(std::fs::read_to_string(&p).unwrap().lines().all(|l| l.contains(&sweep_ids[0])));
    let (code, _, p) = export(&["--seed", "41"], "seed41.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 3 + 4 + 121);
    // Combined metadata + game + source.
    let (code, _, p) = export(&["--source", "policy", "--game-status", "won"], "policywon.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 121);
    assert!(std::fs::read_to_string(&p).unwrap().lines().all(|l| l.contains(&win_id)));
    let (code, _, p) = export(&["--source", "sweep", "--seed", "2"], "sweep2.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(count(&p), 3);
    assert!(std::fs::read_to_string(&p).unwrap().lines().all(|l| l.contains(&sweep_ids[1])));
    // Combined with split: move the manual run (4 records) to val.
    let out = bin().args(["dataset", "split"]).arg(&store).args(["--name", "md", "--run", &b, "--split", "val"]).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let (code, text, p) = export(&["--split", "val", "--source", "manual"], "valmanual.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported md v2 [split=val source=manual]"), "{text}");
    assert_eq!(count(&p), 4);
    // No matches (each names active filters).
    let (code, text, p) = export(&["--split", "val", "--source", "sweep"], "none1.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("EXPORT FAILED: no records match split=val source=sweep"), "{text}");
    assert!(!p.exists());
    let (code, text, _) = export(&["--tag", "suite=zzz"], "none2.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no records match") && text.contains("tags=suite=zzz"), "{text}");
    let (code, text, _) = export(&["--source", "sweep", "--game-status", "won"], "none3.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("source=sweep") && text.contains("game_status=won"), "{text}");
    // CSV with --source sweep: 6 records * 256 entities + header.
    let (code, _, csv) = export(&["--source", "sweep"], "sweep.csv");
    assert_eq!(code, Some(0));
    assert_eq!(count(&csv), 6 * 256 + 1);

    // Bad values / flags => exit 2.
    for args in [
        vec!["--source", "nope"],
        vec!["--source"],
        vec!["--tag", "noequals"],
        vec!["--tag", "=x"],
        vec!["--scenario"],
        vec!["--seed", "abc"],
        vec!["--seed", "-1"],
        vec!["--seed"],
        vec!["--bogus", "x"],
    ] {
        let (code, text, _) = export(&args, "bad.jsonl");
        assert_eq!(code, Some(2), "{args:?}: {text}");
    }
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("--source kind") && help.contains("--tag k=v") && help.contains("--scenario substr") && help.contains("--seed N"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_show_detail_json_and_errors() {
    let root = std::env::temp_dir().join(format!("headless-dshow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let play = |args: &[&str]| -> String {
        let out = bin().arg("play").arg(&scenario).args(args).arg("--no-asserts").arg("--out").arg(&store).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let lose_sc = lose_sidecar(&root);
    let win_id = play(&["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--inputs", win_in.to_str().unwrap()]);
    let lose_id = play(&["--steps", "120", "--game", &lose_sc]);
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--sample", "2", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = rec_v["run_id"].as_str().unwrap().to_string();
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "show-set", "--kind", "demonstrations", "--from-run", &win_id, "--from-run", &lose_id, "--from-run", &plain_id, "--tag", "tag1=v1", "--notes", "showcase"]).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let out = bin().args(["dataset", "split"]).arg(&store).args(["--name", "show-set", "--run", &plain_id, "--split", "val"]).output().unwrap();
    assert!(out.status.success());
    let out = bin().args(["dataset", "slice"]).arg(&store).args(["--name", "show-set", "--run", &win_id, "--start", "0", "--end", "10"]).output().unwrap();
    assert!(out.status.success());

    // Latest version (v3) detail view.
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "show-set"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("dataset show-set v3  kind=demonstrations  runs=3  records=130  entity_count_total=506  per_run_entities=125..256"), "{text}");
    assert!(text.contains("notes: showcase") && text.contains("tags: tag1=v1"), "{text}");
    assert!(text.contains(&win_id) && text.contains(&lose_id) && text.contains(&plain_id), "{text}");
    assert!(text.contains("slice=0..=10") && text.contains("split=val"), "{text}");
    assert!(text.contains("splits:") && text.contains("train: runs=2 records=127"), "{text}");
    assert!(text.contains("val: runs=1 records=3"), "{text}");
    assert!(text.contains("games: won=1 lost=1 running=0 win_rate=0.50"), "{text}");
    assert!(text.contains("members:") && text.contains("stats:"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["manifest"]["name"], "show-set");
    assert_eq!(v["manifest"]["version"], 3);
    assert_eq!(v["manifest"]["kind"], "demonstrations");
    assert_eq!(v["manifest"]["notes"], "showcase");
    assert_eq!(v["manifest"]["tags"], serde_json::json!(["tag1=v1"]));
    assert_eq!(v["manifest"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(v["manifest"]["splits"]["val"].as_array().unwrap().len(), 1);
    assert_eq!(v["manifest"]["splits"]["val"][0]["run_id"], plain_id.as_str());
    assert_eq!(v["manifest"]["splits"]["train"].as_array().unwrap().len(), 2);
    let win_member = v["manifest"]["members"].as_array().unwrap().iter().find(|m| m["run_id"] == win_id.as_str()).unwrap();
    assert_eq!(win_member["step_start"], 0);
    assert_eq!(win_member["step_end"], 10);
    assert_eq!(v["coverage"]["record_count"], 130);
    assert_eq!(v["coverage"]["runs"].as_array().unwrap().len(), 3);
    assert_eq!(v["coverage"]["games"]["won"], 1);
    assert_eq!(v["coverage"]["games"]["lost"], 1);
    assert_eq!(v["coverage"]["record_count"], v["manifest"]["stats"]["record_count"]);

    // Explicit older version (v1): all members in train, full slices.
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "show-set", "--version", "1"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("dataset show-set v1") && text.contains("records=245"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["manifest"]["version"], 1);
    assert_eq!(v["manifest"]["splits"]["val"].as_array().unwrap().len(), 0);
    assert_eq!(v["manifest"]["splits"]["train"].as_array().unwrap().len(), 3);
    assert_eq!(v["coverage"]["record_count"], 245);

    // --json prints JSON only (no "json:" marker / human lines).
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "show-set", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.trim_start().starts_with('{'), "{text}");
    assert!(!text.contains("\njson:\n"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["manifest"]["version"], 3);
    assert!(v["coverage"]["games"]["win_rate"].is_number());

    // Unknown dataset / version => exit 1; bad flags => exit 2.
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("DATASET FAILED"));
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "show-set", "--version", "99"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    for args in [
        vec!["--name", "show-set", "--bogus", "x"],
        vec!["--name", "show-set", "--version", "abc"],
        vec!["--name"],
        vec!["--name", "show-set", "--version"],
    ] {
        let out = bin().args(["dataset", "show"]).arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let out = bin().args(["dataset", "show"]).arg(&store).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().args(["dataset", "show"]).args(["--name", "show-set"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("dataset show"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn runs_show_detail_preview_and_json() {
    let root = std::env::temp_dir().join(format!("headless-runshow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let out = bin()
        .arg("play")
        .arg(&scenario)
        .args(["--game", objective_sidecar(), "--steps", "240", "--sample", "60", "--no-asserts", "--tag", "suite=show", "--notes", "mixed run", "--inputs"])
        .arg(&win_in)
        .arg("--out")
        .arg(&store)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let pv: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let rid = pv["run_id"].as_str().unwrap().to_string();
    assert!(pv["actions_applied"].as_u64().unwrap() > 0);

    // Default show: --samples 3 => first 3 + last 3 deduped => all 5 of 5.
    let out = bin().args(["runs", "show"]).arg(&store).arg(&rid).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("run {rid}")), "{text}");
    assert!(text.contains("source=policy") && text.contains("seed=41"), "{text}");
    assert!(text.contains("steps=240") && text.contains("sample_every=60") && text.contains("samples=5"), "{text}");
    assert!(text.contains("entities=125"), "{text}");
    assert!(text.contains("tags: suite=show") && text.contains("notes: mixed run"), "{text}");
    assert!(text.contains("hashes: scenario=") && text.contains("action_script="), "{text}");
    assert!(text.contains("game: Won ticks=116 objective=true"), "{text}");
    assert!(text.contains("stats: samples=5") && text.contains("state_hash distinct="), "{text}");
    assert!(text.contains("events: total=") && text.contains("actions: total="), "{text}");
    assert!(text.contains("preview: 5 sample(s) of 5 (first/last 3)"), "{text}");
    assert!(text.contains("step=0 ") && text.contains("step=240 "), "{text}");
    assert!(text.contains("entity[0]: pos=["), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["manifest"]["run_id"], rid.as_str());
    assert_eq!(v["manifest"]["game"]["status"], "Won");
    assert_eq!(v["stats"]["run_id"], rid.as_str());
    assert!(v["stats"]["event_count"].as_u64().unwrap() > 0, "events expected in game run");
    assert!(v["stats"]["action_count"].as_u64().unwrap() > 0);
    assert_eq!(v["samples"].as_array().unwrap().len(), 5);
    assert_eq!(v["samples"][0]["step"], 0);
    assert_eq!(v["samples"][4]["step"], 240);
    assert!(v["samples"][0]["events"].is_array() && v["samples"][0]["actions"].is_array());

    // --samples 1 => first + last only (2 samples).
    let out = bin().args(["runs", "show"]).arg(&store).arg(&rid).args(["--samples", "1"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("preview: 2 sample(s) of 5 (first/last 1)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["samples"].as_array().unwrap().len(), 2);
    assert_eq!(v["samples"][0]["step"], 0);
    assert_eq!(v["samples"][1]["step"], 240);

    // --samples 0 => no preview samples.
    let out = bin().args(["runs", "show"]).arg(&store).arg(&rid).args(["--samples", "0"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.contains("preview: 0 sample(s) of 5"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["samples"].as_array().unwrap().len(), 0);

    // --json prints JSON only; --run alias form works too.
    let out = bin().args(["runs", "show"]).arg(&store).arg(&rid).args(["--samples", "1", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.trim_start().starts_with('{') && !text.contains("\njson:\n"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["manifest"]["run_id"], rid.as_str());
    assert_eq!(v["samples"].as_array().unwrap().len(), 2);
    let out = bin().args(["runs"]).arg(&store).args(["--run", &rid, "--samples", "1", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["manifest"]["run_id"], rid.as_str());
    assert_eq!(v["samples"].as_array().unwrap().len(), 2);

    // Existing default listing unchanged (still one line).
    let out = bin().arg("runs").arg(&store).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().lines().count(), 1);

    // Unknown run => exit 1; bad flags/values => exit 2.
    let out = bin().args(["runs", "show"]).arg(&store).arg("nope").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("RUNS FAILED: unknown run 'nope'"), "{text}");
    let out = bin().arg("runs").arg(&store).args(["--run", "nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    for args in [
        vec!["show".to_string(), store.display().to_string(), rid.clone(), "--bogus".into(), "x".into()],
        vec!["show".to_string(), store.display().to_string(), rid.clone(), "--samples".into(), "abc".into()],
        vec!["show".to_string(), store.display().to_string(), rid.clone(), "--samples".into()],
        vec!["show".to_string(), store.display().to_string()],
        vec!["show".to_string()],
    ] {
        let out = bin().arg("runs").args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let help = String::from_utf8(bin().args(["runs", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("runs show <dir> <run_id>"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_diff_cli() {
    let root = std::env::temp_dir().join(format!("headless-ddiff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    // Plain run (3 records: steps 0,2,4).
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--sample", "2", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let plain_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = plain_v["run_id"].as_str().unwrap().to_string();
    // Winning play run (121 records).
    let out = bin().arg("play").arg(&scenario).args(["--game", objective_sidecar(), "--steps", "240", "--sample", "2", "--no-asserts", "--inputs"]).arg(&win_in).arg("--out").arg(&store).output().unwrap();
    assert!(out.status.success());
    let win_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let win_id = win_v["run_id"].as_str().unwrap().to_string();

    let run_ok = |args: &[&str]| {
        let out = bin().args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{args:?}: {text}");
        text
    };
    // v1: plain only; v2: + win (val); v3: plain moved to val; v4: tags/notes edited; v5: plain removed.
    run_ok(&["dataset", "create", store.to_str().unwrap(), "--name", "ds", "--kind", "evaluation", "--from-run", &plain_id, "--tag", "old=1", "--notes", "v1 note"]);
    run_ok(&["dataset", "add-run", store.to_str().unwrap(), "--name", "ds", "--from-game-status", "won", "--split", "val"]);
    run_ok(&["dataset", "split", store.to_str().unwrap(), "--name", "ds", "--run", &plain_id, "--split", "val"]);
    run_ok(&["dataset", "set", store.to_str().unwrap(), "--name", "ds", "--tag", "new=2", "--notes", "v2 note"]);
    run_ok(&["dataset", "remove-run", store.to_str().unwrap(), "--name", "ds", "--run", &plain_id]);

    let diff = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().args(["dataset", "diff"]).arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };

    // v1 -> v2: added win run, games delta.
    let (code, text) = diff(&["--name", "ds", "--from", "1", "--to", "2"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dataset diff ds v1 -> v2: differs"), "{text}");
    assert!(text.contains(&format!("runs added: {win_id}")), "{text}");
    assert!(text.contains("runs: 1 -> 2 (+1)  records: 3 -> 124 (+121)"), "{text}");
    assert!(text.contains("games: won 0->1 (+1) lost 0->0 (+0) running 0->0 (+0) win_rate 0.00->1.00 (+1.00) avg_ticks 0.0->116.0 (+116.0)"), "{text}");

    // v2 -> v3: split change for plain run.
    let (code, text) = diff(&["--name", "ds", "--from", "2", "--to", "3"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&format!("split changed: {plain_id} [train] -> [val]")), "{text}");
    assert!(!text.contains("runs added"), "{text}");

    // v3 -> v4: tag + notes changes.
    let (code, text) = diff(&["--name", "ds", "--from", "3", "--to", "4"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("tags: added=[new=2] removed=[old=1]"), "{text}");
    assert!(text.contains("notes: \"v1 note\" -> \"v2 note\""), "{text}");
    assert!(text.contains("runs: 2 -> 2 (+0)  records: 124 -> 124 (+0)"), "{text}");

    // v4 -> v5: run removed.
    let (code, text) = diff(&["--name", "ds", "--from", "4", "--to", "5"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(&format!("runs removed: {plain_id}")), "{text}");
    assert!(text.contains("runs: 2 -> 1 (-1)  records: 124 -> 121 (-3)"), "{text}");

    // Identical versions.
    let (code, text) = diff(&["--name", "ds", "--from", "2", "--to", "2"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dataset diff ds v2 -> v2: identical (no changes)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["identical"], true);
    assert_eq!(v["runs_added"].as_array().unwrap().len(), 0);
    assert_eq!(v["records"]["delta"], 0);

    // Full-range diff + --json only.
    let (code, text) = diff(&["--name", "ds", "--from", "1", "--to", "5", "--json"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.trim_start().starts_with('{') && !text.contains("\njson:\n"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["identical"], false);
    assert_eq!(v["runs_added"], serde_json::json!([win_id]));
    assert_eq!(v["runs_removed"], serde_json::json!([plain_id]));
    assert_eq!(v["tag_diff"]["added"], serde_json::json!(["new=2"]));
    assert_eq!(v["tag_diff"]["removed"], serde_json::json!(["old=1"]));
    assert_eq!(v["notes"]["changed"], true);
    assert_eq!(v["games"]["won_delta"], 1);
    assert_eq!(v["records"]["from"], 3);
    assert_eq!(v["records"]["to"], 121);

    // Unknown dataset / version => exit 1.
    let (code, text) = diff(&["--name", "ds", "--from", "1", "--to", "99"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("DATASET FAILED"), "{text}");
    let (code, text) = diff(&["--name", "nope", "--from", "1", "--to", "2"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("DATASET FAILED"), "{text}");

    // Bad flags / missing or invalid values => exit 2.
    for args in [
        vec!["--name", "ds", "--from", "1"],
        vec!["--name", "ds", "--to", "2"],
        vec!["--from", "1", "--to", "2"],
        vec!["--name", "ds", "--from", "abc", "--to", "2"],
        vec!["--name", "ds", "--from", "1", "--to", "-1"],
        vec!["--name", "ds", "--from", "1", "--to", "2", "--bogus", "x"],
        vec!["--name", "ds", "--from"],
    ] {
        let (code, _) = diff(&args);
        assert_eq!(code, Some(2), "{args:?}");
    }
    let out = bin().args(["dataset", "diff"]).arg(&store).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("dataset diff"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn check_json_output_and_bad_flags() {
    let root = std::env::temp_dir().join(format!("headless-checkjson-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo = demo_path();

    // Valid scenario: --json ok true + entity count; text default unchanged.
    let out = bin().arg("check").arg(&demo).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["path"], demo.as_str());
    assert_eq!(v["entity_count"], 256);
    assert_eq!(v["issues"].as_array().unwrap().len(), 0);
    assert!(!text.contains("OK "), "--json must not print the text line: {text}");
    let out = bin().arg("check").arg(&demo).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.contains("OK ") && text.contains("256 entities"), "{text}");
    assert!(!text.trim_start().starts_with('{'), "{text}");

    // Semantic issues: --json issues array with paths/messages, exit 1.
    let bad = root.join("bad.toml");
    std::fs::write(
        &bad,
        "seed = 1\nfixed_dt = -2.0\n[[entities]]\nkind = \"ghost\"\nposition = [5.0, 0.0, 0.0]\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nparams = { size = 99.0 }\n",
    )
    .unwrap();
    let out = bin().arg("check").arg(&bad).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["path"], bad.to_str().unwrap());
    assert_eq!(v["entity_count"], 2);
    let issues = v["issues"].as_array().unwrap();
    assert!(issues.len() >= 3, "{issues:?}");
    for i in issues {
        assert!(i["path"].is_string() && !i["path"].as_str().unwrap().is_empty(), "{i}");
        assert!(i["message"].is_string() && !i["message"].as_str().unwrap().is_empty(), "{i}");
    }
    let paths: Vec<&str> = issues.iter().map(|i| i["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&"fixed_dt"), "{paths:?}");
    assert!(paths.contains(&"entities[0].kind"), "{paths:?}");
    assert!(paths.contains(&"entities[1].params.size"), "{paths:?}");
    // Default text output unchanged for the same invalid scenario.
    let out = bin().arg("check").arg(&bad).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(text.contains("INVALID") && text.contains("entities[0].kind"), "{text}");
    assert!(!text.trim_start().starts_with('{'), "{text}");

    // Parse error (unknown key): JSON with one issue whose path is the file.
    let parse_bad = root.join("parse_bad.toml");
    std::fs::write(&parse_bad, "seed = 1\nnot_a_field = 2\n").unwrap();
    let out = bin().arg("check").arg(&parse_bad).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["path"], parse_bad.to_str().unwrap());
    assert!(v["entity_count"].is_null());
    let issues = v["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["path"], parse_bad.to_str().unwrap());
    assert!(issues[0]["message"].as_str().unwrap().contains("not_a_field"), "{issues:?}");

    // Missing file => exit 1, JSON issue with file path.
    let missing = root.join("missing.toml");
    let out = bin().arg("check").arg(&missing).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["issues"][0]["path"], missing.to_str().unwrap());

    // Bad flags / extra args => exit 2.
    let out = bin().arg("check").arg(&demo).args(["--bogus"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("check").arg(&demo).args(["--json", "extra"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().args(["check", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("check").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().args(["--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("check <scenario.toml> [--json]"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dataset_export_step_range_filters() {
    let root = std::env::temp_dir().join(format!("headless-exprange-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    // Demo record: steps 0..=10 (11 records), source experiment.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "10", "--sample", "1", "--source", "experiment"]).output().unwrap();
    assert!(out.status.success());
    let rec_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let demo_id = rec_v["run_id"].as_str().unwrap().to_string();
    // Play run: steps 0..=20 (21 records), game meta Running ticks=20.
    let out = bin().arg("play").arg(&scenario).args(["--steps", "20", "--no-asserts", "--out"]).arg(&store).output().unwrap();
    assert!(out.status.success(), "{:?}", String::from_utf8_lossy(&out.stdout));
    let pv: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let play_id = pv["run_id"].as_str().unwrap().to_string();
    assert_eq!(pv["game_status"], "Running");
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "rg", "--kind", "evaluation", "--from-run", &demo_id, "--from-run", &play_id]).output().unwrap();
    assert!(out.status.success());
    // Move the demo run to val (v2): train = play run, val = demo run.
    let out = bin().args(["dataset", "split"]).arg(&store).args(["--name", "rg", "--run", &demo_id, "--split", "val"]).output().unwrap();
    assert!(out.status.success());

    let export = |args: &[&str], file: &str| -> (Option<i32>, String, std::path::PathBuf) {
        let out_path = root.join(file);
        let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "rg", "--out"]).arg(&out_path).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap(), out_path)
    };
    let steps_of = |p: &std::path::Path| -> Vec<u64> {
        std::fs::read_to_string(p)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["step"].as_u64().unwrap())
            .collect()
    };

    // Default unchanged: 11 + 21 = 32 records.
    let (code, text, p) = export(&[], "all.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 32);
    assert!(!text.contains('['), "{text}");

    // --start-step 5 --end-step 8 => 4 records per run => 8 total, all steps in 5..=8.
    let (code, text, p) = export(&["--start-step", "5", "--end-step", "8"], "mid.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported rg v2 [start_step=5 end_step=8]"), "{text}");
    let steps = steps_of(&p);
    assert_eq!(steps.len(), 8, "{steps:?}");
    assert!(steps.iter().all(|s| (5..=8).contains(s)), "{steps:?}");
    assert_eq!(steps.iter().filter(|s| **s == 5).count(), 2);
    assert_eq!(steps.iter().filter(|s| **s == 8).count(), 2);

    // Combined with split + source: val (demo run) step 0 only => 1 record.
    let (code, text, p) = export(&["--split", "val", "--source", "experiment", "--start-step", "0", "--end-step", "0"], "val0.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("[split=val source=experiment start_step=0 end_step=0]"), "{text}");
    assert_eq!(steps_of(&p), vec![0]);
    // Combined with game filter: running play run steps 19..=21 => 19, 20 (2 records).
    let (code, text, p) = export(&["--game-status", "running", "--start-step", "19", "--end-step", "21"], "g19.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(steps_of(&p), vec![19, 20]);
    // Inclusive boundaries: only start => step 20 only exists on the play run.
    let (code, _, p) = export(&["--start-step", "20"], "start20.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(steps_of(&p), vec![20]);
    let (code, _, p) = export(&["--end-step", "0"], "end0.jsonl");
    assert_eq!(code, Some(0));
    assert_eq!(steps_of(&p), vec![0, 0]);

    // CSV honors range: 2 records (step 0,1) from experiment run * 256 entities + header.
    let (code, _, csv) = export(&["--source", "experiment", "--start-step", "0", "--end-step", "1"], "csv.csv");
    assert_eq!(code, Some(0));
    assert_eq!(std::fs::read_to_string(&csv).unwrap().lines().count() as u64, 2 * 256 + 1);

    // Empty range => existing no-records error naming step filters, exit 1.
    let (code, text, p) = export(&["--start-step", "50"], "none.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("EXPORT FAILED: no records match") && text.contains("start_step=50"), "{text}");
    assert!(!p.exists());
    let (code, text, _) = export(&["--source", "experiment", "--start-step", "11", "--end-step", "20"], "none2.jsonl");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("no records match") && text.contains("start_step=11") && text.contains("end_step=20"), "{text}");

    // Bad flags / values => exit 2.
    for args in [
        vec!["--start-step", "9", "--end-step", "2"],
        vec!["--start-step", "abc"],
        vec!["--end-step", "-1"],
        vec!["--start-step"],
        vec!["--end-step"],
    ] {
        let (code, text, _) = export(&args, "bad.jsonl");
        assert_eq!(code, Some(2), "{args:?}: {text}");
    }
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("--start-step N") && help.contains("--end-step M"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn verify_store_all_cli() {
    let root = std::env::temp_dir().join(format!("headless-vall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let rec = |args: &[&str]| -> String {
        let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["run_id"].as_str().unwrap().to_string()
    };
    let a = rec(&["--steps", "4", "--sample", "2", "--source", "experiment"]);
    let b = rec(&["--steps", "6", "--sample", "2", "--source", "manual"]);
    let out = bin().args(["dataset", "create"]).arg(&store).args(["--name", "ds", "--kind", "evaluation", "--from-run", &b]).output().unwrap();
    assert!(out.status.success());

    // Clean store: everything OK, exit 0.
    let out = bin().arg("verify").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("verify run {a}: OK")), "{text}");
    assert!(text.contains(&format!("verify run {b}: OK")), "{text}");
    assert!(text.contains("verify dataset ds v1: OK"), "{text}");
    assert!(text.contains("store: ok=3 failed=0  (runs: 2 ok / 0 failed, datasets: 1 ok / 0 failed)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["run_count"], 2);
    assert_eq!(v["dataset_count"], 1);
    assert_eq!(v["ok_count"], 3);
    assert_eq!(v["failed_count"], 0);
    assert_eq!(v["problem_count"], 0);
    assert_eq!(v["runs"].as_array().unwrap().len(), 2);
    assert_eq!(v["datasets"].as_array().unwrap().len(), 1);

    // --json prints JSON only.
    let out = bin().arg("verify").arg(&store).args(["--all", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success());
    assert!(text.trim_start().starts_with('{') && !text.contains("\njson:\n"), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);

    // Corrupt run A's data.jsonl => exit 1, named item + problems, counts updated.
    let data_a = store.join("runs").join(&a).join("data.jsonl");
    let original = std::fs::read_to_string(&data_a).unwrap();
    std::fs::write(&data_a, format!("{original}garbage\n")).unwrap();
    let out = bin().arg("verify").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains(&format!("verify run {a}: FAILED")), "{text}");
    assert!(text.contains("[data_hash]") && text.contains("data hash mismatch"), "{text}");
    assert!(text.contains(&format!("verify run {b}: OK")), "{text}");
    assert!(text.contains("verify dataset ds v1: OK"), "{text}");
    assert!(text.contains("store: ok=2 failed=1  (runs: 1 ok / 1 failed, datasets: 1 ok / 0 failed)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!((v["run_ok"].as_u64(), v["run_failed"].as_u64()), (Some(1), Some(1)));
    assert_eq!((v["ok_count"].as_u64(), v["failed_count"].as_u64()), (Some(2), Some(1)));
    assert!(v["problem_count"].as_u64().unwrap() >= 2);
    std::fs::write(&data_a, &original).unwrap();

    // Break a dataset manifest (malformed v2) => exit 1 with named dataset item.
    let bad_v2 = store.join("datasets").join("ds").join("v2");
    std::fs::create_dir_all(&bad_v2).unwrap();
    std::fs::write(bad_v2.join("manifest.toml"), "not = [ valid").unwrap();
    let out = bin().arg("verify").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("verify dataset ds v2: FAILED"), "{text}");
    assert!(text.contains("datasets: 1 ok / 1 failed"), "{text}");
    assert!(text.contains("store: ok=3 failed=1"), "{text}");

    // Empty store => OK 0/0 exit 0.
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let out = bin().arg("verify").arg(&empty).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("store: ok=0 failed=0  (runs: 0 ok / 0 failed, datasets: 0 ok / 0 failed)"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!((v["ok_count"].as_u64(), v["failed_count"].as_u64()), (Some(0), Some(0)));

    // Conflicts / bad flags => exit 2.
    for args in [
        vec!["--all", "--run", a.as_str()],
        vec!["--all", "--dataset", "ds"],
        vec!["--all", "--replay"],
        vec!["--all", "--bogus", "x"],
    ] {
        let out = bin().arg("verify").arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let out = bin().arg("verify").arg("--all").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().arg("verify").arg("--help").output().unwrap().stdout).unwrap();
    assert!(help.contains("verify <store> --all"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn overview_event_action_totals_cli() {
    let root = std::env::temp_dir().join(format!("headless-mtot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let phys = format!("{}/../../scenarios/physics_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let game = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    // Events-only run (physics_demo, 120 steps sample 1).
    let out = bin().arg("record").arg(&phys).arg("--out").arg(&store).args(["--steps", "120", "--sample", "1", "--source", "experiment"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let ev_v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let ev_id = ev_v["run_id"].as_str().unwrap().to_string();
    // RunStats from records for comparison.
    let out = bin().arg("stats").arg(&store).args(["--run", &ev_id]).output().unwrap();
    let st = String::from_utf8(out.stdout).unwrap();
    let ev_stats: serde_json::Value = serde_json::from_str(st.split("\njson:\n").nth(1).unwrap()).unwrap();
    let ev_count = ev_stats["event_count"].as_u64().unwrap();
    assert!(ev_count > 0);
    let ev_manifest = std::fs::read_to_string(store.join("runs").join(&ev_id).join("manifest.toml")).unwrap();
    assert!(ev_manifest.contains(&format!("events_total = {ev_count}")), "{ev_manifest}");
    assert!(ev_manifest.contains("events_by_kind"), "{ev_manifest}");
    assert!(!ev_manifest.contains("actions_total"), "{ev_manifest}");

    // Actions run (play game_demo with held forward => continuous actions + game meta).
    let win_in = root.join("win.jsonl");
    std::fs::write(&win_in, WIN_ROUTE_JSONL).unwrap();
    let out = bin().arg("play").arg(&game).args(["--steps", "60", "--no-asserts", "--inputs"]).arg(&win_in).arg("--out").arg(&store).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let pl_v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let pl_id = pl_v["run_id"].as_str().unwrap().to_string();
    let out = bin().arg("stats").arg(&store).args(["--run", &pl_id]).output().unwrap();
    let st = String::from_utf8(out.stdout).unwrap();
    let pl_stats: serde_json::Value = serde_json::from_str(st.split("\njson:\n").nth(1).unwrap()).unwrap();
    let act_count = pl_stats["action_count"].as_u64().unwrap();
    assert!(act_count > 0);
    let pl_manifest = std::fs::read_to_string(store.join("runs").join(&pl_id).join("manifest.toml")).unwrap();
    assert!(pl_manifest.contains(&format!("actions_total = {act_count}")), "{pl_manifest}");
    assert!(pl_manifest.contains("actions_by_kind"), "{pl_manifest}");
    assert!(pl_manifest.contains("status = \"Running\""), "game meta still present: {pl_manifest}");

    // Plain short run with no events/actions: manifest omits the summary fields.
    let out = bin().arg("record").arg(demo_path()).arg("--out").arg(&store).args(["--steps", "4", "--sample", "2", "--source", "manual"]).output().unwrap();
    assert!(out.status.success());
    let plain_v: serde_json::Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().lines().next().unwrap()).unwrap();
    let plain_id = plain_v["run_id"].as_str().unwrap().to_string();
    let plain_manifest = std::fs::read_to_string(store.join("runs").join(&plain_id).join("manifest.toml")).unwrap();
    for k in ["events_total", "actions_total", "events_by_kind", "actions_by_kind"] {
        assert!(!plain_manifest.contains(k), "zero-total manifest must omit {k}:\n{plain_manifest}");
    }

    // Store overview totals come from manifests and match RunStats sums.
    let out = bin().arg("stats").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    // The play run also emits physics contact events, so overview totals are
    // the sum of both runs' manifest summaries.
    let pl_ev_count = pl_stats["event_count"].as_u64().unwrap();
    let total_events = ev_count + pl_ev_count;
    let mut merged_events = serde_json::Map::new();
    for src in [&ev_stats["event_counts"], &pl_stats["event_counts"]] {
        if let Some(obj) = src.as_object() {
            for (k, n) in obj {
                let prev = merged_events.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
                merged_events.insert(k.clone(), serde_json::json!(prev + n.as_u64().unwrap()));
            }
        }
    }
    assert!(text.contains(&format!("events_total={total_events} (")), "{text}");
    assert!(text.contains(&format!("actions_total={act_count} (")), "{text}");
    assert!(text.contains("runs_without_totals=1"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["events_total"], total_events);
    assert_eq!(v["events_by_kind"], serde_json::Value::Object(merged_events));
    assert_eq!(v["actions_total"], act_count);
    assert_eq!(v["actions_by_kind"], pl_stats["action_counts"]);
    assert_eq!(v["runs_without_totals"], 1);
    // Verify --all still passes with the new manifest fields.
    let out = bin().arg("verify").arg(&store).arg("--all").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sweep_json_output() {
    let root = std::env::temp_dir().join(format!("headless-sweepjson-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo_src = demo_path();
    std::fs::copy(&demo_src, root.join("demo.toml")).unwrap();
    let exp = root.join("exp.toml");
    std::fs::write(&exp, "id = \"json-sweep\"\nname = \"JSON sweep\"\nbase = \"demo.toml\"\nsteps = 10\nsample_every = 5\ntags = [\"cli\"]\n[sweep]\nseed = [1, 2]\n").unwrap();

    // Default text output unchanged (not JSON).
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(root.join("tstore")).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.starts_with("experiment json-sweep  name=JSON sweep  status=completed  variants=2"), "{text}");
    assert!(!text.trim_start().starts_with('{'), "{text}");
    let variant_lines: Vec<&str> = text.lines().filter(|l| l.contains("variant[")).collect();
    assert_eq!(variant_lines.len(), 2);
    let text_runs: Vec<String> = variant_lines
        .iter()
        .map(|l| l.split("run=").nth(1).unwrap().split_whitespace().next().unwrap().to_string())
        .collect();
    let text_finals: Vec<String> = variant_lines
        .iter()
        .map(|l| l.split("final=").nth(1).unwrap().split_whitespace().next().unwrap().to_string())
        .collect();

    // --json: JSON only, parseable, fields match text.
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(root.join("jstore")).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.trim_start().starts_with('{'), "{text}");
    assert!(!text.contains("experiment json-sweep  name="), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["experiment_id"], "json-sweep");
    assert_eq!(v["name"], "JSON sweep");
    assert_eq!(v["status"], "completed");
    assert_eq!(v["variant_count"], 2);
    let run_ids: Vec<String> = v["run_ids"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect();
    assert_eq!(run_ids, text_runs);
    let path = v["manifest_path"].as_str().unwrap();
    assert!(path.ends_with("experiments/json-sweep/manifest.toml"), "{path}");
    assert!(std::path::Path::new(path).is_file());
    assert!(v["base_scenario_hash"].as_str().unwrap().len() == 16);
    let variants = v["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    for (i, var) in variants.iter().enumerate() {
        assert_eq!(var["index"], i);
        assert_eq!(var["name"], format!("sweep-{:04}", i));
        assert_eq!(var["seed"], (i + 1) as u64);
        assert_eq!(var["run_id"], text_runs[i]);
        assert_eq!(var["final_state_hash"], text_finals[i]);
        assert_eq!(var["status"], "completed");
        assert!(var["overrides"].is_object());
        assert!(var["sample_count"].as_u64().unwrap() >= 1);
    }
    // Nested manifest mirrors the same variants.
    assert_eq!(v["manifest"]["experiment_id"], "json-sweep");
    assert_eq!(v["manifest"]["variants"].as_array().unwrap().len(), 2);
    assert_eq!(v["manifest"]["variants"][0]["run_id"], text_runs[0].as_str());

    // Invalid experiment stays exit 1 with INVALID message (even with --json).
    let bad = root.join("bad.toml");
    std::fs::write(&bad, "id = \"bad\"\nbase = \"demo.toml\"\n[sweep]\nseed = []\n").unwrap();
    let out = bin().arg("sweep").arg(&bad).arg("--out").arg(root.join("bstore")).arg("--json").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("INVALID") && text.contains("bad.toml"), "{text}");

    // Bad flags / missing --out => exit 2.
    let out = bin().arg("sweep").arg(&exp).arg("--out").arg(root.join("x")).args(["--bogus"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("sweep").arg(&exp).arg("--json").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("sweep").arg(&exp).arg("--out").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().args(["sweep", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("sweep <experiment.toml> --out <store_dir> [--json]"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn set_overrides_run_record_play() {
    let root = std::env::temp_dir().join(format!("headless-set-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let demo = demo_path();
    let demo_text = std::fs::read_to_string(&demo).unwrap();
    let native_seed: u64 = demo_text
        .lines()
        .find_map(|l| l.strip_prefix("seed = "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    let run_json = |args: &[&str]| -> serde_json::Value {
        let out = bin().arg("run").arg(&demo).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{args:?}: {text}");
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    };
    let base = run_json(&["--steps", "12"]);
    let dt_series = ["--steps", "12", "--set", "fixed_dt=0.02"];
    let h1 = run_json(&dt_series);
    let h2 = run_json(&dt_series);
    assert_eq!(h1["final_state_hash"], h2["final_state_hash"]);
    assert_ne!(h1["final_state_hash"], base["final_state_hash"]);
    // --set seed matches --seed; precedence: --seed is applied after --set.
    let set41 = run_json(&["--steps", "12", "--set", &format!("seed={native_seed}")]);
    let flag41 = run_json(&["--steps", "12", "--seed", &native_seed.to_string()]);
    assert_eq!(set41["final_state_hash"], base["final_state_hash"]);
    assert_eq!(flag41["final_state_hash"], base["final_state_hash"]);
    let set7 = run_json(&["--steps", "12", "--set", "seed=7"]);
    let flag7 = run_json(&["--steps", "12", "--seed", "7"]);
    assert_eq!(set7["final_state_hash"], flag7["final_state_hash"]);
    assert_eq!(set7["seed"], 7);
    let precedence = run_json(&["--steps", "12", "--set", "seed=7", "--seed", &native_seed.to_string()]);
    assert_eq!(precedence["seed"], native_seed);
    assert_eq!(precedence["final_state_hash"], base["final_state_hash"]);

    // Invalid paths / values / validation failures => exit 1 naming the path.
    for (args, needle) in [
        (vec!["--steps", "4", "--set", "nope=1"], "unsupported override path"),
        (vec!["--steps", "4", "--set", "fixed_dt=abc"], "invalid TOML value"),
        (vec!["--steps", "4", "--set", "fixed_dt=9"], "fixed_dt"),
        (vec!["--steps", "4", "--set", "seed=-1"], "non-negative integer"),
        (vec!["--steps", "4", "--set", "kinds.nope.size=1"], "unknown kind 'nope'"),
        (vec!["--steps", "4", "--set", "kinds.particle.nope=1"], "unknown parameter 'nope'"),
        (vec!["--steps", "4", "--set", "kinds.particle.behavior=\"bogus\""], "unknown behavior"),
        (vec!["--steps", "4", "--set", "entities.5.position=[0,0,0]"], "out of range"),
        (vec!["--steps", "4", "--set", "entities.0.bogus=1"], "unsupported entity path"),
        (vec!["--steps", "4", "--set", "objective.max_steps=5"], "unsupported override path"),
        (vec!["--steps", "4", "--set", "noequals"], "expected <path>=<value>"),
    ] {
        let out = bin().arg("run").arg(&demo).args(&args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {text}");
        assert!(text.contains(needle), "{args:?}: {text}");
    }
    let out = bin().arg("run").arg(&demo).args(["--steps", "4", "--set"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // Kind parameter shorthand/full path + entity overrides on a temp scenario.
    let sc = root.join("sc.toml");
    std::fs::write(&sc, "seed = 5\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\nvelocity = [0.0, 0.0, 0.0]\n").unwrap();
    let hash_of = |args: &[&str]| -> String {
        let out = bin().arg("run").arg(&sc).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{args:?}: {text}");
        let v: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        v["final_state_hash"].as_str().unwrap().to_string()
    };
    let base_sc = hash_of(&["--steps", "4"]);
    let k1 = hash_of(&["--steps", "4", "--set", "kinds.particle.size=0.08"]);
    let k2 = hash_of(&["--steps", "4", "--set", "kinds.particle.params.size=0.08"]);
    let k3 = hash_of(&["--steps", "4", "--set", "kinds.particle.params.size.default=0.08"]);
    assert_eq!(k1, k2);
    assert_eq!(k1, k3);
    assert_ne!(k1, base_sc, "default size affects simulated size");
    let min_only = hash_of(&["--steps", "4", "--set", "kinds.particle.params.size.min=0.01"]);
    assert_eq!(min_only, base_sc, "changing only min metadata does not change state");
    let moved = hash_of(&["--steps", "4", "--set", "entities.0.position=[0.2,0.0,0.0]"]);
    assert_ne!(moved, base_sc);
    let unit_set = hash_of(&["--steps", "4", "--set", "kinds.particle.params.size.unit=\"cm\"", "--set", "kinds.particle.behavior=\"bounce\""]);
    assert_eq!(unit_set, base_sc);

    // record --set: manifests/hashes deterministic and match run behavior.
    let store = root.join("store");
    let rec = |args: &[&str]| -> (serde_json::Value, String) {
        let out = bin().arg("record").arg(&demo).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{args:?}: {text}");
        (serde_json::from_str(text.lines().next().unwrap()).unwrap(), text)
    };
    let (r1, _) = rec(&["--out", &store.display().to_string(), "--steps", "12", "--sample", "3", "--source", "experiment", "--set", "fixed_dt=0.02"]);
    let (r2, _) = rec(&["--out", &root.join("store2").display().to_string(), "--steps", "12", "--sample", "3", "--source", "experiment", "--set", "fixed_dt=0.02"]);
    assert_eq!(r1["final_state_hash"], h1["final_state_hash"], "record --set matches run --set");
    assert_eq!(r1["run_id"], r2["run_id"]);
    assert_eq!(r1["data_hash"], r2["data_hash"]);
    let (rdef, _) = rec(&["--out", &root.join("store3").display().to_string(), "--steps", "12", "--sample", "3", "--source", "experiment"]);
    assert_ne!(r1["run_id"], rdef["run_id"]);
    assert_ne!(r1["final_state_hash"], rdef["final_state_hash"]);
    let rid = r1["run_id"].as_str().unwrap();
    let manifest = std::fs::read_to_string(store.join("runs").join(rid).join("manifest.toml")).unwrap();
    assert!(manifest.contains("fixed_dt = 0.02"), "{manifest}");
    assert!(manifest.contains("scenario_hash = "), "{manifest}");
    // record errors.
    let out = bin().arg("record").arg(&demo).arg("--out").arg(&store).args(["--steps", "4", "--set", "nope=1"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("RECORD FAILED: --set nope"));
    let out = bin().arg("record").arg(&demo).arg("--out").arg(&store).args(["--steps", "4", "--set", "fixed_dt=9"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("INVALID") && text.contains("fixed_dt"), "{text}");
    let out = bin().arg("record").arg(&demo).arg("--out").arg(&store).args(["--steps", "4", "--set"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    // play --set: overrides scenario before game session/validation/recording.
    let game = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let play = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().arg("play").arg(&game).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let (code, t1) = play(&["--steps", "10", "--no-asserts", "--set", "fixed_dt=0.02", "--set", "seed=7"]);
    assert_eq!(code, Some(0), "{t1}");
    let p1: serde_json::Value = serde_json::from_str(t1.lines().next().unwrap()).unwrap();
    assert_eq!(p1["seed"], 7);
    let (_, t2) = play(&["--steps", "10", "--no-asserts", "--set", "fixed_dt=0.02", "--set", "seed=7"]);
    let p2: serde_json::Value = serde_json::from_str(t2.lines().next().unwrap()).unwrap();
    assert_eq!(p1["final_state_hash"], p2["final_state_hash"]);
    assert_eq!(p1["run_id"], p2["run_id"]);
    let (_, tdef) = play(&["--steps", "10", "--no-asserts", "--set", "seed=7"]);
    let pdef: serde_json::Value = serde_json::from_str(tdef.lines().next().unwrap()).unwrap();
    assert_ne!(p1["final_state_hash"], pdef["final_state_hash"]);
    // Entity param override on play scenario (changes the recorded size/hash).
    let (code, tk) = play(&["--steps", "10", "--no-asserts", "--set", "entities.0.params.size=0.2"]);
    assert_eq!(code, Some(0), "{tk}");
    let pk: serde_json::Value = serde_json::from_str(tk.lines().next().unwrap()).unwrap();
    let (_, tk0) = play(&["--steps", "10", "--no-asserts"]);
    let pk0: serde_json::Value = serde_json::from_str(tk0.lines().next().unwrap()).unwrap();
    assert_ne!(pk["final_state_hash"], pk0["final_state_hash"]);
    // play errors: invalid path exit 1, validation failure exit 1, missing value exit 2.
    let (code, text) = play(&["--steps", "4", "--no-asserts", "--set", "nope=1"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("PLAY FAILED: --set nope"), "{text}");
    let (code, text) = play(&["--steps", "4", "--no-asserts", "--set", "kinds.player.params.restitution.default=5"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("restitution"), "{text}");
    let (code, _) = play(&["--steps", "4", "--no-asserts", "--set"]);
    assert_eq!(code, Some(2));

    // Usage/help mentions --set.
    for args in [vec!["--help"], vec!["record", "--help"], vec!["play", "--help"]] {
        let help = String::from_utf8(bin().args(&args).output().unwrap().stdout).unwrap();
        assert!(help.contains("--set"), "{args:?}: {help}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn assets_command_list_verify_json_and_errors() {
    let repo = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
    // Real repo manifest: list mode.
    let out = bin().arg("assets").arg(&repo).arg("--json").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["mode"], "list");
    assert_eq!(v["schema"], "sim-asset-manifest-v1");
    assert_eq!(v["asset_count"], 42);
    let names: Vec<&str> = v["assets"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    for n in ["runner", "runner_v2", "crate", "crate_rounded", "box_big", "ramp_wedge", "stairs", "wall_tall_1m"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let runner = v["assets"].as_array().unwrap().iter().find(|a| a["name"] == "runner").unwrap();
    assert_eq!(runner["kind"], "character");
    assert_eq!(runner["tris"], 572);
    assert_eq!(runner["parts"], 8);
    assert_eq!(runner["animation"]["keyframes"], 11);
    assert_eq!(runner["animation"]["name"], "run");
    let keys: Vec<&str> = runner["files"].as_array().unwrap().iter().map(|f| f["key"].as_str().unwrap()).collect();
    assert!(keys.contains(&"json") && keys.contains(&"glb") && keys.contains(&"blend"), "{keys:?}");
    // Human list output.
    let out = bin().arg("assets").arg(format!("{repo}/assets")).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("assets manifest:"), "{text}");
    assert!(text.contains("assets=42"), "{text}");
    assert!(text.contains("runner (character)  tris=572 verts=1248 parts=8  animation=run frames=20 keyframes=11"), "{text}");
    assert!(text.contains("json: assets/characters/runner/runner.json  present"), "{text}");
    assert!(text.contains("glb: assets/characters/runner/runner.glb  present"), "{text}");
    assert!(text.contains("blend: assets/characters/runner/runner.blend  present"), "{text}");
    assert!(text.contains("bytes=unstable (reference only)"), "{text}");
    assert!(text.contains("sha256=00d2bef70a76539e"), "{text}");

    // Real repo verify: all files match size/sha256, scenario references resolve.
    let out = bin().arg("assets").arg(&repo).args(["--verify", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["mode"], "verify");
    assert_eq!(v["problems"].as_array().unwrap().len(), 0);
    assert_eq!(v["scenarios_scanned"].as_array().unwrap().len(), 8);
    assert_eq!(v["asset_references"], 96);
    let unused: Vec<&str> = v["unused_assets"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert_eq!(
        unused,
        Vec::<&str>::new(),
        "unused manifest assets"
    );
    let out = bin().arg("assets").arg(&repo).arg("--verify").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("mode=verify  scenarios_scanned=8  asset_references=96  problems=0  ok=true"), "{text}");

    // Temp repo with a manifest + files + scenario refs.
    let root = std::env::temp_dir().join(format!("headless-assets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::create_dir_all(root.join("scenarios")).unwrap();
    std::fs::write(root.join("assets/good.json"), "hello").unwrap();
    std::fs::write(root.join("assets/good.glb"), "glb").unwrap();
    let manifest = serde_json::json!({
        "schema": "sim-asset-manifest-v1",
        "generator": "test",
        "blender_version": "0",
        "assets": [
            {
                "name": "good", "kind": "prop", "tris": 10, "verts": 8, "parts": 1,
                "files": {
                    "json": {"path": "assets/good.json", "bytes": 5, "sha256": "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"},
                    "glb": {"path": "assets/good.glb", "bytes": "unstable (reference only)"}
                }
            },
            {
                "name": "unused", "kind": "prop", "tris": 1, "verts": 1, "parts": 1,
                "files": {"json": {"path": "assets/good.json", "bytes": 5, "sha256": "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"}}
            }
        ]
    });
    std::fs::write(root.join("assets/manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    std::fs::write(
        root.join("scenarios/ok.toml"),
        "[kinds.good]\nbehavior = \"bounce\"\nasset = \"good\"\nparams = { size = { type = \"f32\", default = 0.05, min = 0.01, max = 0.1 } }\n[[entities]]\nkind = \"good\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["asset_count"], 2);
    assert_eq!(v["scenarios_scanned"].as_array().unwrap().len(), 1);
    assert_eq!(v["asset_references"], 1);
    assert_eq!(v["unused_assets"], serde_json::json!(["unused"]));
    assert_eq!(v["problems"].as_array().unwrap().len(), 0);

    // Corrupt file content -> sha256 mismatch (+ size mismatch) exit 1.
    std::fs::write(root.join("assets/good.json"), "HELLO").unwrap();
    let out = bin().arg("assets").arg(&root).arg("--verify").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("[file_sha256]") && text.contains("good.json") && text.contains("sha256 mismatch"), "{text}");
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["problems"].as_array().unwrap().iter().any(|p| p["code"] == "file_sha256"), "{v}");
    assert!(v["assets"][0]["files"][1]["sha256_ok"].is_boolean());

    // Missing file -> file_missing exit 1.
    std::fs::write(root.join("assets/good.json"), "hello").unwrap();
    std::fs::remove_file(root.join("assets/good.glb")).unwrap();
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v["problems"].as_array().unwrap().iter().any(|p| p["code"] == "file_missing" && p["message"].as_str().unwrap().contains("good.glb")), "{v}");
    std::fs::write(root.join("assets/good.glb"), "glb").unwrap();

    // Scenario referencing an unknown asset -> flagged exit 1.
    std::fs::write(
        root.join("scenarios/badref.toml"),
        "[kinds.ghost]\nbehavior = \"bounce\"\nasset = \"ghost\"\nparams = { size = { type = \"f32\", default = 0.05, min = 0.01, max = 0.1 } }\n[[entities]]\nkind = \"ghost\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let problems = v["problems"].as_array().unwrap();
    let unknown = problems.iter().find(|p| p["code"] == "scenario_asset_missing").expect("unknown asset problem");
    assert!(unknown["message"].as_str().unwrap().contains("unknown asset 'ghost'"), "{unknown}");
    assert!(unknown["context"].as_str().unwrap().contains("badref.toml"), "{unknown}");
    assert!(unknown["context"].as_str().unwrap().contains("kind ghost"), "{unknown}");
    // Explicit --scenario limits the scan to that file (ok.toml only => ok).
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json", "--scenario"]).arg(root.join("scenarios/ok.toml")).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["scenarios_scanned"].as_array().unwrap().len(), 1);
    assert_eq!(v["unused_assets"], serde_json::json!(["unused"]));
    // Missing explicit scenario / parse-error scenario => problems exit 1.
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json", "--scenario", "scenarios/nope.toml"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(v["problems"].as_array().unwrap().iter().any(|p| p["code"] == "scenario_missing"), "{v}");
    std::fs::write(root.join("scenarios/broken.toml"), "not valid [ toml").unwrap();
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json", "--scenario"]).arg(root.join("scenarios/broken.toml")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("scenario_parse"));
    std::fs::remove_file(root.join("scenarios/broken.toml")).unwrap();

    // Invalid manifest JSON -> exit 1 with clear error (text + json).
    std::fs::write(root.join("assets/manifest.json"), "{ not json").unwrap();
    let out = bin().arg("assets").arg(&root).args(["--verify"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("ASSETS FAILED:") && text.contains("invalid manifest JSON"), "{text}");
    let out = bin().arg("assets").arg(&root).args(["--verify", "--json"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["problems"][0]["code"], "manifest");
    // Missing manifest at all -> exit 1.
    let out = bin().arg("assets").arg(root.join("nope")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout).unwrap().contains("assets manifest not found"));

    // Bad flags => exit 2.
    for args in [
        vec!["--bogus"],
        vec!["--verify=yes"],
        vec!["--scenario"],
        vec!["--verify", "extra", "dir"],
    ] {
        let out = bin().arg("assets").arg(&root).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", String::from_utf8_lossy(&out.stdout));
    }
    let out = bin().arg("assets").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let help = String::from_utf8(bin().args(["assets", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("headless assets <repo_or_assets_dir>"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

const WIN_ROUTE_JSONL: &str = "{\"step\": 0, \"right\": true, \"forward\": true}\n";

/// Test-local sidecar with the game_demo objective (free-roam game_demo sidecar
/// has no objective).
fn objective_sidecar() -> &'static str {
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/engine-game/tests/fixtures/game_demo_objective.game.toml"
    )
}

/// Sidecar with the same goal as game_demo but a 120-step timer, so no-input
/// plays end Lost at tick 120 (the real game_demo has no max_steps).
fn lose_sidecar(root: &std::path::Path) -> String {
    let p = root.join("lose.game.toml");
    std::fs::write(
        &p,
        "[controls]\nkind = \"player\"\n[objective]\ntype = \"reach_zone\"\ncenter = [9.0, -15.76, -5.0]\nradius = 0.5\nmax_steps = 120\n",
    )
    .unwrap();
    p.display().to_string()
}

#[test]
fn run_type_manifest_flags_filters_overview_and_bad_values() {
    let root = std::env::temp_dir().join(format!("headless-runtype-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let scenario = format!("{}/../../scenarios/game_demo.toml", env!("CARGO_MANIFEST_DIR"));
    let noobj = root.join("noobj.game.toml");
    std::fs::write(&noobj, "[controls]\nkind = \"player\"\n").unwrap();

    // Play run => manifest run_type = "game".
    let out = bin()
        .arg("play")
        .arg(&scenario)
        .args(["--game"])
        .arg(&noobj)
        .args(["--steps", "10", "--no-asserts", "--out"])
        .arg(&store)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let pv: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let play_id = pv["run_id"].as_str().unwrap().to_string();
    let play_manifest = std::fs::read_to_string(store.join("runs").join(&play_id).join("manifest.toml")).unwrap();
    assert!(play_manifest.contains("run_type = \"game\""), "{play_manifest}");

    // Plain record => manifest has no run_type key (simulation default omitted).
    let out = bin()
        .arg("record")
        .arg(demo_path())
        .arg("--out")
        .arg(&store)
        .args(["--steps", "4", "--sample", "2", "--source", "experiment"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let rv: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let plain_id = rv["run_id"].as_str().unwrap().to_string();
    let plain_manifest = std::fs::read_to_string(store.join("runs").join(&plain_id).join("manifest.toml")).unwrap();
    assert!(!plain_manifest.contains("run_type"), "{plain_manifest}");

    let runs = |args: &[&str]| -> (Option<i32>, String) {
        let out = bin().arg("runs").arg(&store).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let ids = |text: &str| -> Vec<String> {
        text.lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect()
    };

    // runs --type filters game vs simulation; JSON includes run_type for game and omits it for simulation.
    let (code, text) = runs(&["--type", "game"]);
    assert_eq!(code, Some(0));
    assert_eq!(ids(&text), vec![play_id.clone()]);
    assert!(text.contains("type=game"), "{text}");
    let (code, text) = runs(&["--type", "simulation"]);
    assert_eq!(code, Some(0));
    assert_eq!(ids(&text), vec![plain_id.clone()]);
    assert!(text.contains("type=simulation"), "{text}");
    let (code, text) = runs(&["--type", "GAME", "--json"]);
    assert_eq!(code, Some(0));
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["run_id"], play_id.as_str());
    assert_eq!(arr[0]["run_type"], "game");
    let (_, text) = runs(&["--type", "simulation", "--json"]);
    let arr: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(arr[0]["run_id"], plain_id.as_str());
    assert!(arr[0].get("run_type").is_none(), "{text}");

    // runs show / stats --run print type.
    let out = bin().args(["runs", "show"]).arg(&store).arg(&play_id).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("type=game"), "{text}");
    let out = bin().args(["runs", "show"]).arg(&store).arg(&plain_id).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("type=simulation"), "{text}");
    let out = bin().arg("stats").arg(&store).args(["--run", &play_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("type=game"), "{text}");
    let out = bin().arg("stats").arg(&store).args(["--run", &plain_id]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("type=simulation"), "{text}");

    // stats --all overview counts by type (text + JSON).
    let out = bin().arg("stats").arg(&store).arg("--all").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("types: game=1 simulation=1") || text.contains("types: simulation=1 game=1"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["runs_by_type"]["game"], 1);
    assert_eq!(v["runs_by_type"]["simulation"], 1);

    // dataset create/add-run --from-type selects matching runs; coverage reports run_types.
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "games", "--kind", "other", "--from-type", "game"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("from 1 run(s)"), "{text}");
    let out = bin()
        .args(["dataset", "add-run"])
        .arg(&store)
        .args(["--name", "games", "--from-type", "simulation", "--split", "val"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("runs=2"), "{text}");
    let out = bin().arg("stats").arg(&store).args(["--dataset", "games"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("run_types: game=1 simulation=1"), "{text}");
    let v: serde_json::Value = serde_json::from_str(text.split("\njson:\n").nth(1).unwrap()).unwrap();
    assert_eq!(v["run_types"]["game"], 1);
    assert_eq!(v["run_types"]["simulation"], 1);
    let out = bin().args(["dataset", "show"]).arg(&store).args(["--name", "games", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(v["coverage"]["run_types"]["game"], 1);
    assert_eq!(v["coverage"]["run_types"]["simulation"], 1);

    // dataset export --type selects records of matching run types.
    let export = |args: &[&str], file: &str| -> (Option<i32>, String, String) {
        let path = root.join(file);
        let out = bin().args(["dataset", "export"]).arg(&store).args(["--name", "games", "--out"]).arg(&path).args(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        (out.status.code(), text, content)
    };
    let (code, text, content) = export(&["--type", "game"], "game.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported games v2 [type=game]"), "{text}");
    assert!(!content.is_empty());
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{play_id}\""))), "{content}");
    let (code, text, content) = export(&["--type", "simulation"], "sim.jsonl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("exported games v2 [type=simulation]"), "{text}");
    assert!(!content.is_empty());
    assert!(content.lines().all(|l| l.contains(&format!("\"run_id\":\"{plain_id}\""))), "{content}");

    // Bad / missing values => exit 2 across runs, create, add-run, export.
    for args in [vec!["--type", "bogus"], vec!["--type"]] {
        let (code, _) = runs(&args);
        assert_eq!(code, Some(2), "runs {args:?}");
    }
    for args in [
        vec!["--name", "bad", "--kind", "other", "--from-type", "bogus"],
        vec!["--name", "bad", "--kind", "other", "--from-type"],
    ] {
        let out = bin().args(["dataset", "create"]).arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "create {args:?}");
    }
    for args in [
        vec!["--name", "games", "--from-type", "bogus"],
        vec!["--name", "games", "--from-type"],
    ] {
        let out = bin().args(["dataset", "add-run"]).arg(&store).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "add-run {args:?}");
    }
    for args in [vec!["--type", "bogus"], vec!["--type"]] {
        let (code, _, _) = export(&args, "bad.jsonl");
        assert_eq!(code, Some(2), "export {args:?}");
    }
    let help = String::from_utf8(bin().args(["dataset", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("--from-type") && help.contains("--type game|simulation"), "{help}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn analysis_export_and_list_cli() {
    let root = std::env::temp_dir().join(format!("headless-analysis-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let out = bin()
        .arg("record")
        .arg(demo_path())
        .arg("--out")
        .arg(&store)
        .args(["--steps", "12", "--sample", "4", "--source", "experiment"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let out = bin()
        .args(["dataset", "create"])
        .arg(&store)
        .args(["--name", "demo-eval", "--kind", "evaluation", "--from-source", "experiment"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));

    // Help mentions both analysis commands.
    let help = String::from_utf8(bin().args(["analysis", "--help"]).output().unwrap().stdout).unwrap();
    assert!(
        help.contains("headless analysis export") && help.contains("headless analysis list"),
        "{help}"
    );

    // Default = latest version; human summary.
    let out = bin().args(["analysis", "export"]).arg(&store).args(["--name", "demo-eval"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("exported analysis demo-eval v1"), "{text}");
    assert!(text.contains("replaced=false"), "{text}");
    assert!(text.contains("kind=evaluation runs=1 records=4 bytes="), "{text}");
    assert!(text.contains("sources: experiment=1") && text.contains("run_types: simulation=1"), "{text}");
    assert!(text.contains("splits: train=4"), "{text}");
    assert!(text.contains("field_ranges: px="), "{text}");

    // Deterministic JSON re-export -> replaced=true, exported_unix=0, marker only.
    let out = bin()
        .args(["analysis", "export"])
        .arg(&store)
        .args(["--name", "demo-eval", "--deterministic", "--json"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["replaced"], true);
    assert_eq!(v["snapshot"]["name"], "demo-eval");
    assert_eq!(v["snapshot"]["version"], 1);
    assert_eq!(v["snapshot"]["exported_unix"], 0);
    assert_eq!(v["snapshot"]["records"], 4);
    assert!(v["snapshot"]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(v["snapshot"]["sources"]["experiment"], 1);
    assert_eq!(v["snapshot"]["splits"]["train"], 4);
    assert_eq!(v["snapshot"]["field_ranges"].as_object().unwrap().len(), 7);
    let dir = std::path::PathBuf::from(v["dir"].as_str().unwrap());
    assert!(dir.ends_with("analysis/demo-eval/v1"), "{}", dir.display());
    let entries: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["manifest.json".to_string()], "marker-only dir");
    let marker: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(marker["schema"], "engine-analysis-ref/v1");
    assert_eq!(marker["name"], "demo-eval");
    assert_eq!(marker["version"], 1);
    assert_eq!(marker["exported_unix"], 0);
    for legacy in ["records.jsonl", "coverage.json", "stats.json"] {
        assert!(!dir.join(legacy).exists(), "legacy {legacy} written");
    }

    // Explicit version + deterministic JSON is byte-identical across runs.
    let out_a = bin()
        .args(["analysis", "export"])
        .arg(&store)
        .args(["--name", "demo-eval", "--version", "1", "--deterministic", "--json"])
        .output()
        .unwrap();
    let out_b = bin()
        .args(["analysis", "export"])
        .arg(&store)
        .args(["--name", "demo-eval", "--version", "1", "--deterministic", "--json"])
        .output()
        .unwrap();
    assert!(out_a.status.success() && out_b.status.success());
    assert_eq!(out_a.stdout, out_b.stdout);

    // List text + JSON (with and without --name).
    let out = bin().args(["analysis", "list"]).arg(&store).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("demo-eval v1  kind=evaluation  runs=1  records=4"), "{text}");
    assert!(text.contains("exported_unix=0"), "{text}");
    let out = bin().args(["analysis", "list"]).arg(&store).args(["--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["name"], "demo-eval");
    let out = bin()
        .args(["analysis", "list"])
        .arg(&store)
        .args(["--name", "demo-eval", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    let out = bin().args(["analysis", "list"]).arg(&store).args(["--name", "other"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("no analysis snapshots"), "{text}");
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let out = bin().args(["analysis", "list"]).arg(&empty).output().unwrap();
    assert!(
        out.status.success()
            && String::from_utf8(out.stdout).unwrap().contains("no analysis snapshots")
    );

    // Errors: unknown dataset/version exit 1; bad flags/missing args exit 2.
    let out = bin().args(["analysis", "export"]).arg(&store).args(["--name", "nope"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("ANALYSIS FAILED: unknown dataset 'nope'"), "{text}");
    let out = bin()
        .args(["analysis", "export"])
        .arg(&store)
        .args(["--name", "demo-eval", "--version", "9"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("ANALYSIS FAILED:"), "{text}");
    for args in [
        vec!["analysis", "export"],
        vec!["analysis", "export", "--name", "demo-eval"],
        vec!["analysis", "list"],
        vec!["analysis"],
        vec!["analysis", "bogus"],
        vec!["analysis", "export", store.to_str().unwrap(), "--name"],
        vec!["analysis", "export", store.to_str().unwrap(), "--name", "demo-eval", "--bogus"],
        vec!["analysis", "list", store.to_str().unwrap(), "--bogus"],
        vec!["analysis", "export", store.to_str().unwrap(), "--name", "demo-eval", "--version", "x"],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {:?}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
