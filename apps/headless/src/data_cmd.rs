//! Data collection subcommands: `record`, `runs`, `dataset ...`.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use engine_core::Scenario;
use std::collections::BTreeMap;
use std::path::PathBuf;

use engine_data::{
    DatasetKind, DatasetManifest, ExportFilter, NumericSummary, RecorderConfig, RunManifest,
    Record, RunFilter, RunSource, RunType, RunStore, add_runs_to_dataset, diff_datasets, assign_run_split,
    create_dataset, dataset_coverage,
    dataset_manifest_path, dataset_timeseries, export_dataset, export_dataset_filtered,
    export_for_analysis, export_for_analysis_at, list_analysis_exports, list_datasets,
    load_action_script, load_dataset, record_scenario, record_scenario_with_actions,
    remove_run_from_dataset, replay_run, run_stats, run_timeseries, runs_group_timeseries,
    set_dataset_metadata, set_member_slice, store_overview, summarize_runs, verify_dataset,
    verify_run, StoreOverview, VerifyReport,
};
use engine_sweep::{EXPERIMENT_MANIFEST_FILE, ExperimentManifest, load_experiment_manifest};

pub const DATA_USAGE: &str = "\
usage: headless record <scenario.toml> --out <dir> [--steps N] [--sample K] [--seed N]
                        [--source kind] [--tag k=v]... [--notes text] [--run-id id]
                        [--action-script <file.jsonl>] [--no-asserts] [--set path=value]...
       headless runs <dir> [--experiment <id>] [--source kind] [--type game|simulation]
                        [--tag k=v]... [--scenario substr] [--seed N] [--json]
                        [--game-status won|lost|running] [--objective-only]
                        [--min-ticks N] [--max-ticks N]
       headless runs show <dir> <run_id> [--samples N] [--json]
       headless runs <dir> --run <run_id> [--samples N] [--json]
       headless experiments <store_dir>
       headless dataset create <dir> --name <name> --kind <kind>
                               (--from-run <run_id>... | --from-experiment <id>
                                | --from-source kind | --from-type game|simulation
                                | --from-tag k=v... | --from-scenario substr | --from-seed N
                                | --from-game-status won|lost|running [--objective-only]
                                  [--min-ticks N] [--max-ticks N])...
                               [--tag k=v]... [--notes text]
       headless dataset export <dir> --name <name> [--version N] [--split train|val|test]
                               [--run <run_id>] [--source kind] [--type game|simulation]
                               [--tag k=v]... [--scenario substr] [--seed N] [--game-status won|lost|running]
                               [--objective-only] [--min-ticks N] [--max-ticks N]
                               [--start-step N] [--end-step M] --out <file.jsonl|.csv>
       headless dataset list <dir>
       headless dataset show <dir> --name <name> [--version N] [--json]
       headless dataset diff <dir> --name <name> --from <v1> --to <v2> [--json]
       headless dataset add-run <dir> --name <n> [--run <id>]... [--split s] [--start N --end M]
                               [--from-source kind] [--from-type game|simulation]
                               [--from-tag k=v]... [--from-scenario substr] [--from-seed N]
                               [--from-game-status won|lost|running]
                               [--objective-only] [--min-ticks N] [--max-ticks N]
       headless dataset remove-run <dir> --name <n> --run <id>
       headless dataset split <dir> --name <n> --run <id> --split train|val|test
       headless dataset slice <dir> --name <n> --run <id> [--start N] [--end M]
       headless dataset set <dir> --name <n> [--tag k=v]... [--notes t] [--description t]
       headless stats <dir> --all
       headless stats <dir> (--run <run_id> | --dataset <name> [--version N] | --experiment <id>)
                             [--timeseries]
       headless sweep <experiment.toml> --out <store_dir> [--json]
       headless verify <store> --run <id> [--replay [--action-script <file>] [--scenario <file>]]
       headless verify <store> --dataset <name> [--version N]
       headless verify <store> --all [--json]
       headless analysis export <store> --name <dataset> [--version N] [--deterministic] [--json]
                             (writes reference marker analysis/<name>/v<N>/manifest.json only)
       headless analysis list <store> [--name <dataset>] [--json]";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {msg}\n\n{DATA_USAGE}");
    ExitCode::from(2)
}

fn parse_kv(flags: &[String], key: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < flags.len() {
        if flags[i] == key {
            let val = flags.get(i + 1).ok_or_else(|| format!("missing value for {key}"))?;
            out.push(val.clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn parse_one(flags: &[String], key: &str) -> Result<Option<String>, String> {
    Ok(parse_kv(flags, key)?.into_iter().last())
}

fn positionals(args: &[String], value_flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.starts_with("--") {
            if value_flags.contains(&a.as_str()) {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            out.push(a.clone());
            i += 1;
        }
    }
    out
}


fn valid_experiment_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !id.contains("..")
}

/// Load an experiment manifest by id, mapping errors to a clear message.
fn experiment_manifest(root: &str, id: &str) -> Result<ExperimentManifest, String> {
    if !valid_experiment_id(id) {
        return Err(format!(
            "unknown experiment '{id}': invalid experiment id (expected letters, digits, '-', '_', '.')"
        ));
    }
    load_experiment_manifest(root, id).map_err(|err| format!("unknown experiment '{id}': {err}"))
}

/// All run ids belonging to an experiment: manifest run ids plus any stored run
/// carrying the `experiment=<id>` tag (deduplicated, manifest order first).
fn experiment_run_ids(root: &str, manifest: &ExperimentManifest) -> Result<Vec<String>, String> {
    let mut ids = manifest.run_ids.clone();
    let tag = format!("experiment={}", manifest.experiment_id);
    if let Ok(runs) = RunStore::new(root).list_runs() {
        for r in runs {
            if r.tags.iter().any(|t| t == &tag) && !ids.contains(&r.run_id) {
                ids.push(r.run_id);
            }
        }
    }
    Ok(ids)
}

/// Scan `<root>/experiments/*/manifest.toml`, sorted by experiment id.
fn list_experiments(root: &str) -> Result<Vec<(PathBuf, ExperimentManifest)>, String> {
    let dir = Path::new(root).join("experiments");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.join(EXPERIMENT_MANIFEST_FILE);
        if !path.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let manifest = ExperimentManifest::from_toml_str(&text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        out.push((path, manifest));
    }
    Ok(out)
}

fn format_run_line(m: &RunManifest) -> String {
    format!(
        "{}  seed={}  steps={}  samples={}  source={}  type={}  scenario={}  final={}  tags={}",
        m.run_id,
        m.seed,
        m.steps,
        m.sample_count,
        m.source.as_str(),
        m.run_type.as_str(),
        if m.scenario_path.is_empty() { "-" } else { &m.scenario_path },
        m.final_state_hash,
        if m.tags.is_empty() { "-".to_string() } else { m.tags.join(",") },
    )
}

fn cmd_record(args: &[String]) -> ExitCode {
    let flags: Vec<String> = args[1..].to_vec();
    let allowed = [
        "--out", "--steps", "--sample", "--source", "--tag", "--notes", "--run-id",
        "--no-asserts", "--action-script", "--seed", "--set",
    ];
    let mut i = 0;
    while i < flags.len() {
        let a = flags[i].as_str();
        if a.starts_with("--") {
            if !allowed.contains(&a) {
                return fail(format!("unknown record argument: {a}"));
            }
            if a == "--no-asserts" {
                i += 1;
            } else {
                i += 2;
            }
        } else {
            i += 1;
        }
    }
    let no_asserts = flags.iter().any(|f| f == "--no-asserts");
    let pos = positionals(
        &flags,
        &["--out", "--steps", "--sample", "--seed", "--source", "--tag", "--notes", "--run-id", "--action-script", "--set"],
    );
    let Some(scenario_path) = pos.first() else {
        return fail("record requires <scenario.toml>");
    };
    let action_script_path = match parse_one(&flags, "--action-script") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let out = match parse_one(&flags, "--out") {
        Ok(Some(v)) => v,
        Ok(None) => return fail("record requires --out <dir>"),
        Err(e) => return fail(e),
    };
    let steps: u64 = match parse_one(&flags, "--steps") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) => n,
            Err(_) => return fail(format!("--steps: invalid integer '{v}'")),
        },
        _ => 60,
    };
    let sample: u32 = match parse_one(&flags, "--sample") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) if n >= 1 => n,
            _ => return fail(format!("--sample: invalid K '{v}' (expected integer >= 1)")),
        },
        _ => 1,
    };
    let set_specs = match crate::scenario_set::option_values(&flags, "--set") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let seed_override: Option<u64> = match parse_one(&flags, "--seed") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) => Some(n),
            Err(_) => return fail(format!("--seed: invalid integer '{v}'")),
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let source = match parse_one(&flags, "--source") {
        Ok(Some(v)) => match RunSource::parse(&v) {
            Some(s) => s,
            None => return fail(format!("--source: unknown kind '{v}' (experiment|sweep|policy|human_demo|manual|other)")),
        },
        _ => RunSource::Manual,
    };
    let tags = match parse_kv(&flags, "--tag") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let notes = parse_one(&flags, "--notes").unwrap_or_default().unwrap_or_default();
    let run_id = parse_one(&flags, "--run-id").unwrap_or_default();

    let mut scenario = match Scenario::load(scenario_path) {
        Ok(sc) => sc,
        Err(err) => {
            println!("INVALID {scenario_path}: {err}");
            return ExitCode::from(1);
        }
    };
    if let Err(err) = crate::scenario_set::apply_set_specs(&mut scenario, &set_specs) {
        println!("RECORD FAILED: {err}");
        return ExitCode::from(1);
    }
    if let Some(seed) = seed_override {
        scenario.seed = seed;
    }
    let issues = scenario.validate();
    if !issues.is_empty() {
        println!("INVALID {scenario_path}: {} issue(s)", issues.len());
        for issue in &issues {
            println!("  - {issue}");
        }
        return ExitCode::from(1);
    }
    let config = RecorderConfig {
        steps,
        sample_every: sample,
        source,
        tags,
        notes,
        scenario_path: scenario_path.clone(),
        created_at: None,
        run_id,
    };
    let actions = match &action_script_path {
        Some(path) => match load_action_script(path) {
            Ok(a) => a,
            Err(err) => {
                println!("RECORD FAILED: {err}");
                return ExitCode::from(1);
            }
        },
        None => Vec::new(),
    };
    let started = Instant::now();
    let recorded = if actions.is_empty() {
        record_scenario(&scenario, &config, &out)
    } else {
        record_scenario_with_actions(&scenario, &config, &actions, &out)
    };
    match recorded {
        Ok(run) => {
            let actions_applied: usize = run.records.iter().map(|r| r.actions.len()).sum();
            let wall_ms = started.elapsed().as_secs_f64() * 1_000.0;

            // Record first (manifest + data.jsonl are identical regardless of asserts),
            // then evaluate the scenario's [[asserts]] on a fresh deterministic build
            // stepped to each assertion's declared step (same semantics as `run`).
            let eval = if no_asserts || scenario.asserts.is_empty() {
                None
            } else {
                Some(scenario.evaluate_asserts())
            };
            let (checked, failed, passed, skipped) = match &eval {
                None => (0usize, 0usize, true, no_asserts),
                Some(Ok(r)) => (r.checked, r.failed, r.passed, false),
                Some(Err(_)) => (scenario.asserts.len(), scenario.asserts.len(), false, false),
            };
            println!(
                "{{\"run_id\":\"{}\",\"dir\":\"{}\",\"scenario\":\"{}\",\"seed\":{},\"steps\":{},\"sample_every\":{},\"samples\":{},\"entity_count\":{},\"final_state_hash\":\"{}\",\"data_hash\":\"{}\",\"asserts_checked\":{},\"asserts_failed\":{},\"asserts_passed\":{},\"asserts_skipped\":{},\"actions_applied\":{},\"wall_ms\":{:.3}}}",
                run.manifest.run_id,
                run.dir.display().to_string().escape_default(),
                scenario_path.escape_default(),
                run.manifest.seed,
                run.manifest.steps,
                run.manifest.sample_every,
                run.manifest.sample_count,
                run.manifest.entity_count,
                run.manifest.final_state_hash,
                run.manifest.data_hash,
                checked,
                failed,
                passed,
                skipped,
                actions_applied,
                wall_ms,
            );
            match eval {
                None => ExitCode::SUCCESS,
                Some(Err(err)) => {
                    println!("assert evaluation error: {err}");
                    ExitCode::from(1)
                }
                Some(Ok(report)) => {
                    for out in &report.results {
                        println!(
                            "assert[{}] {} step={} {} {} expected={} actual={}",
                            out.index,
                            if out.passed { "PASS" } else { "FAIL" },
                            out.step,
                            out.target,
                            out.op.as_str(),
                            out.expected,
                            out.actual,
                        );
                    }
                    println!(
                        "asserts: {}/{} passed, {} failed (evaluated to tick {}, {} step(s) run)",
                        report.checked.saturating_sub(report.failed),
                        report.checked,
                        report.failed,
                        report.final_tick,
                        report.steps_run,
                    );
                    if report.passed {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
            }
        }
        Err(err) => {
            println!("RECORD FAILED: {err}");
            ExitCode::from(1)
        }
    }
}

fn cmd_experiments(args: &[String]) -> ExitCode {
    let Some(root) = args.get(1) else {
        return fail("experiments requires <store_dir>");
    };
    if args.len() > 2 {
        return fail(format!("unexpected argument: {}", args[2]));
    }
    match list_experiments(root) {
        Ok(list) => {
            if list.is_empty() {
                println!("no experiments in {root}");
            }
            for (path, m) in list {
                println!(
                    "{}  status={}  variants={}  run_count={}  name={}  base={}  runs=[{}]  manifest={}",
                    m.experiment_id,
                    m.status.as_str(),
                    m.variant_count,
                    m.run_ids.len(),
                    m.name,
                    m.base_scenario,
                    m.run_ids.join(","),
                    path.display(),
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            println!("EXPERIMENTS FAILED: {err}");
            ExitCode::from(1)
        }
    }
}

fn cmd_run_show(args: &[String]) -> ExitCode {
    // Accepts both `runs show <store> <run_id> ...` and `runs <store> --run <id> ...`.
    let allowed = ["--run", "--samples", "--json"];
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "show" {
            i += 1;
        } else if a.starts_with("--") {
            if !allowed.contains(&a) {
                return fail(format!("unknown runs show argument: {a}"));
            }
            i += if a == "--json" { 1 } else { 2 };
        } else {
            i += 1;
        }
    }
    let mut root: Option<String> = None;
    let mut pos_run: Option<String> = None;
    let mut flag_run: Option<String> = None;
    let mut samples_n: usize = 3;
    let mut json_only = false;
    let mut k = 0;
    while k < args.len() {
        let a = args[k].as_str();
        if a == "show" {
            k += 1;
        } else if a.starts_with("--") {
            match a {
                "--json" => {
                    json_only = true;
                    k += 1;
                }
                "--run" => {
                    let v = match args.get(k + 1) {
                        Some(v) => v.clone(),
                        None => return fail("missing value for --run"),
                    };
                    flag_run = Some(v);
                    k += 2;
                }
                "--samples" => {
                    let v = match args.get(k + 1) {
                        Some(v) => v,
                        None => return fail("missing value for --samples"),
                    };
                    samples_n = match v.parse::<usize>() {
                        Ok(n) => n,
                        Err(_) => return fail(format!("--samples: invalid integer '{v}'")),
                    };
                    k += 2;
                }
                other => return fail(format!("unknown runs show argument: {other}")),
            }
        } else if root.is_none() {
            root = Some(args[k].clone());
            k += 1;
        } else if pos_run.is_none() {
            pos_run = Some(args[k].clone());
            k += 1;
        } else {
            return fail(format!("unexpected argument: {}", args[k]));
        }
    }
    let Some(root) = root else {
        return fail("runs show requires <store> <run_id>");
    };
    let run_id = pos_run.or(flag_run);
    let Some(run_id) = run_id else {
        return fail("runs show requires <run_id> (or --run <id>)");
    };
    let store = RunStore::new(&root);
    let manifest_path = store.run_dir(&run_id).join(engine_data::MANIFEST_FILE);
    if !manifest_path.is_file() {
        println!("RUNS FAILED: unknown run '{run_id}': no manifest at {}", manifest_path.display());
        return ExitCode::from(1);
    }
    let loaded = match store.load_run(&run_id) {
        Ok(r) => r,
        Err(err) => {
            println!("RUNS FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    let stats = match run_stats(&root, &run_id) {
        Ok(s) => s,
        Err(err) => {
            println!("RUNS FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    // Preview selection: first N and last N records (deduplicated, file order).
    let total = loaded.records.len();
    let n = samples_n.min(total);
    let mut idx: Vec<usize> = (0..n).collect();
    for j in (total.saturating_sub(n))..total {
        if !idx.contains(&j) {
            idx.push(j);
        }
    }
    idx.sort_unstable();
    let samples: Vec<Record> = idx
        .iter()
        .map(|&j| loaded.records[j].clone())
        .collect();

    let payload = serde_json::json!({
        "manifest": &loaded.manifest,
        "stats": &stats,
        "samples": &samples,
    });
    let json_text = match serde_json::to_string_pretty(&payload) {
        Ok(t) => t,
        Err(err) => {
            println!("JSON FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    if json_only {
        println!("{json_text}");
        return ExitCode::SUCCESS;
    }
    let m = &loaded.manifest;
    println!("run {}", m.run_id);
    println!(
        "  scenario: {}  source={}  type={}  seed={}  steps={}  sample_every={}  samples={}  entities={}",
        if m.scenario_path.is_empty() { "-" } else { &m.scenario_path },
        m.source.as_str(),
        m.run_type.as_str(),
        m.seed,
        m.steps,
        m.sample_every,
        m.sample_count,
        m.entity_count
    );
    println!(
        "  created: {}  record_schema={}  engine_version={}",
        m.created_at.as_deref().unwrap_or("-"),
        m.record_schema,
        m.engine_version
    );
    println!(
        "  tags: {}  notes: {}",
        if m.tags.is_empty() { "-".to_string() } else { m.tags.join(", ") },
        if m.notes.is_empty() { "-" } else { &m.notes }
    );
    println!(
        "  hashes: scenario={} initial={} final={} data={} action_script={}",
        m.scenario_hash,
        m.initial_state_hash,
        m.final_state_hash,
        m.data_hash,
        m.action_script_hash.as_deref().unwrap_or("-")
    );
    if let Some(g) = &m.game {
        println!(
            "  game: {} ticks={} objective={}",
            g.status, g.ticks, g.objective
        );
    }
    println!(
        "  stats: samples={} steps={}..={} (span {}) time_span={:.6}s entities={}..={} last={}",
        stats.sample_count,
        stats.step_min,
        stats.step_max,
        stats.step_span,
        stats.time_span,
        stats.entity_count_min,
        stats.entity_count_max,
        stats.entity_count_last
    );
    println!("  mean_speed {}", fmt_summary(&stats.mean_speed));
    println!("  max_speed  {}", fmt_summary(&stats.max_speed));
    println!(
        "  state_hash distinct={} changes={}",
        stats.state_hash_distinct, stats.state_hash_changes
    );
    if stats.event_count > 0 || !stats.event_counts.is_empty() {
        let kinds: Vec<String> = stats
            .event_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        println!(
            "  events: total={} ({}) dropped={}",
            stats.event_count,
            if kinds.is_empty() { "-".to_string() } else { kinds.join(" ") },
            stats.events_dropped
        );
    }
    if stats.action_count > 0 || !stats.action_counts.is_empty() {
        let kinds: Vec<String> = stats
            .action_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        println!(
            "  actions: total={} ({})",
            stats.action_count,
            if kinds.is_empty() { "-".to_string() } else { kinds.join(" ") }
        );
    }
    println!(
        "  preview: {} sample(s) of {total} (first/last {n})",
        samples.len()
    );
    for rec in &samples {
        let mut ev_kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &rec.events {
            *ev_kinds.entry(e.kind.as_str()).or_insert(0) += 1;
        }
        let mut ac_kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for a in &rec.actions {
            *ac_kinds.entry(a.kind()).or_insert(0) += 1;
        }
        let ev_desc: Vec<String> = ev_kinds.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let ac_desc: Vec<String> = ac_kinds.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!(
            "    step={} time={:.6} entities={} mean_speed={:.4} max_speed={:.4} events={}({}) actions={}({})",
            rec.step,
            rec.time,
            rec.entity_count,
            rec.mean_speed,
            rec.max_speed,
            rec.events.len(),
            ev_desc.join(" "),
            rec.actions.len(),
            ac_desc.join(" "),
        );
        for e in rec.entities.iter().take(2) {
            println!(
                "      entity[{}]: pos=[{:.3}, {:.3}, {:.3}] vel=[{:.3}, {:.3}, {:.3}] size={:.3} speed={:.3}",
                e.id, e.px, e.py, e.pz, e.vx, e.vy, e.vz, e.size, e.speed
            );
        }
    }
    println!("\njson:\n{json_text}");
    ExitCode::SUCCESS
}

fn cmd_runs(args: &[String]) -> ExitCode {
    if args.get(1).map(String::as_str) == Some("show") {
        return cmd_run_show(&args[2..]);
    }
    if args[1..].iter().any(|f| f == "--run") {
        return cmd_run_show(&args[1..]);
    }
    let flags: Vec<String> = args[1..].to_vec();
    let allowed = [
        "--experiment", "--source", "--type", "--tag", "--scenario", "--seed", "--json",
        "--game-status", "--objective-only", "--min-ticks", "--max-ticks",
    ];
    let is_bool = |a: &str| a == "--json" || a == "--objective-only";
    let mut i = 0;
    while i < flags.len() {
        let a = flags[i].as_str();
        if a.starts_with("--") {
            if !allowed.contains(&a) {
                return fail(format!("unknown runs argument: {a}"));
            }
            i += if is_bool(a) { 1 } else { 2 };
        } else {
            i += 1;
        }
    }
    let pos = positionals(
        &flags,
        &[
            "--experiment", "--source", "--type", "--tag", "--scenario", "--seed",
            "--game-status", "--min-ticks", "--max-ticks",
        ],
    );
    let Some(root) = pos.first() else {
        return fail("runs requires <dir>");
    };
    let experiment = match parse_one(&flags, "--experiment") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let source_filter = match parse_one(&flags, "--source") {
        Ok(Some(v)) => match RunSource::parse(&v) {
            Some(s) => Some(s),
            None => {
                return fail(format!(
                    "--source: unknown kind '{v}' (experiment|sweep|policy|human_demo|manual|other)"
                ));
            }
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let type_filter = match parse_one(&flags, "--type") {
        Ok(Some(v)) => match RunType::parse(&v.to_ascii_lowercase()) {
            Some(t) => Some(t),
            None => return fail(format!("--type: unknown type '{v}' (expected game|simulation)")),
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let tag_filters = match parse_kv(&flags, "--tag") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    for t in &tag_filters {
        match t.split_once('=') {
            Some((k, _)) if !k.is_empty() => {}
            _ => return fail(format!("--tag: expected key=value, got '{t}'")),
        }
    }
    let scenario_filter = match parse_one(&flags, "--scenario") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let seed_filter: Option<u64> = match parse_one(&flags, "--seed") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) => Some(n),
            Err(_) => return fail(format!("--seed: invalid integer '{v}'")),
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let json_out = flags.iter().any(|f| f == "--json");
    let objective_only = flags.iter().any(|f| f == "--objective-only");
    // Game outcome filters (play runs carry manifest.game metadata).
    let game_status_filter: Option<String> = match parse_one(&flags, "--game-status") {
        Ok(Some(v)) => match v.to_ascii_lowercase().as_str() {
            "won" => Some("Won".to_string()),
            "lost" => Some("Lost".to_string()),
            "running" => Some("Running".to_string()),
            _ => {
                return fail(format!(
                    "--game-status: unknown status '{v}' (expected won|lost|running)"
                ));
            }
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let parse_ticks = |key: &str| -> Result<Option<u64>, String> {
        match parse_one(&flags, key)? {
            Some(v) => v
                .parse::<u64>()
                .map(Some)
                .map_err(|_| format!("{key}: invalid integer '{v}'")),
            None => Ok(None),
        }
    };
    let min_ticks = match parse_ticks("--min-ticks") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let max_ticks = match parse_ticks("--max-ticks") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if let (Some(lo), Some(hi)) = (min_ticks, max_ticks) {
        if lo > hi {
            return fail(format!("--min-ticks {lo} is greater than --max-ticks {hi}"));
        }
    }
    let has_game_filter = game_status_filter.is_some()
        || objective_only
        || min_ticks.is_some()
        || max_ticks.is_some();
    let has_extra_filters = source_filter.is_some()
        || type_filter.is_some()
        || !tag_filters.is_empty()
        || scenario_filter.is_some()
        || seed_filter.is_some()
        || has_game_filter;

    let store = RunStore::new(root);
    let all = match store.list_runs() {
        Ok(r) => r,
        Err(err) => {
            println!("RUNS FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    let mut selected: Vec<RunManifest> = match experiment.as_deref() {
        None => all,
        Some(exp_id) => {
            let manifest = match experiment_manifest(root, exp_id) {
                Ok(m) => m,
                Err(err) => {
                    println!("RUNS FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let ids = match experiment_run_ids(root, &manifest) {
                Ok(v) => v,
                Err(err) => {
                    println!("RUNS FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let by_id: BTreeMap<String, RunManifest> =
                all.into_iter().map(|m| (m.run_id.clone(), m)).collect();
            let mut ordered = Vec::new();
            for id in &ids {
                if let Some(m) = by_id.get(id) {
                    ordered.push(m.clone());
                } else {
                    eprintln!("warning: run {id} referenced by experiment {exp_id} is missing from store");
                }
            }
            ordered
        }
    };
    // Apply filters (AND): --source, repeated --tag k=v, --scenario substring,
    // --seed, --game-status, --objective-only, --min-ticks/--max-ticks.
    selected.retain(|m| {
        source_filter.is_none_or(|s| m.source == s)
            && type_filter.is_none_or(|t| m.run_type == t)
            && tag_filters.iter().all(|t| m.tags.iter().any(|mt| mt == t))
            && scenario_filter
                .as_deref()
                .is_none_or(|sub| m.scenario_path.contains(sub))
            && seed_filter.is_none_or(|seed| m.seed == seed)
            && game_status_filter
                .as_deref()
                .is_none_or(|st| m.game.as_ref().is_some_and(|g| g.status == st))
            && (!objective_only
                || m.game.as_ref().is_some_and(|g| g.objective))
            && min_ticks.is_none_or(|lo| m.game.as_ref().is_some_and(|g| g.ticks >= lo))
            && max_ticks.is_none_or(|hi| m.game.as_ref().is_some_and(|g| g.ticks <= hi))
    });

    if json_out {
        match serde_json::to_string_pretty(&selected) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                println!("RUNS FAILED: cannot serialize runs: {err}");
                ExitCode::from(1)
            }
        }
    } else {
        if selected.is_empty() {
            match (&experiment, has_extra_filters) {
                (Some(exp_id), false) => println!("no runs for experiment {exp_id} in {root}"),
                (_, true) => println!("no runs in {root} matching filters"),
                _ => println!("no runs in {root}"),
            }
        }
        for m in selected {
            println!("{}", format_run_line(&m));
        }
        ExitCode::SUCCESS
    }
}

/// Parse the generic `--from-*` run-selection filter flags shared by
/// `dataset create` and `dataset add-run`.
fn parse_from_filter(flags: &[String]) -> Result<RunFilter, String> {
    let one = |key: &str| -> Result<Option<String>, String> {
        let mut found = None;
        let mut k = 0;
        while k < flags.len() {
            if flags[k] == key {
                let v = flags
                    .get(k + 1)
                    .ok_or_else(|| format!("missing value for {key}"))?;
                found = Some(v.clone());
                k += 2;
            } else {
                k += 1;
            }
        }
        Ok(found)
    };
    let many = |key: &str| -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mut k = 0;
        while k < flags.len() {
            if flags[k] == key {
                let v = flags
                    .get(k + 1)
                    .ok_or_else(|| format!("missing value for {key}"))?;
                out.push(v.clone());
                k += 2;
            } else {
                k += 1;
            }
        }
        Ok(out)
    };
    let u64_flag = |key: &str| -> Result<Option<u64>, String> {
        match one(key)? {
            Some(v) => v
                .parse::<u64>()
                .map(Some)
                .map_err(|_| format!("{key}: invalid integer '{v}'")),
            None => Ok(None),
        }
    };
    let source = match one("--from-source")? {
        Some(v) => match RunSource::parse(&v) {
            Some(s) => Some(s),
            None => {
                return Err(format!(
                    "--from-source: unknown kind '{v}' (experiment|sweep|policy|human_demo|manual|other)"
                ));
            }
        },
        None => None,
    };
    let run_type = match one("--from-type")? {
        Some(v) => match RunType::parse(&v.to_ascii_lowercase()) {
            Some(t) => Some(t),
            None => {
                return Err(format!(
                    "--from-type: unknown type '{v}' (expected game|simulation)"
                ));
            }
        },
        None => None,
    };
    let tags = many("--from-tag")?;
    for t in &tags {
        match t.split_once('=') {
            Some((k, _)) if !k.is_empty() => {}
            _ => return Err(format!("--from-tag: expected key=value, got '{t}'")),
        }
    }
    let scenario_substr = one("--from-scenario")?;
    let seed = u64_flag("--from-seed")?;
    let game_status = match one("--from-game-status")? {
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "won" => Some("Won".to_string()),
            "lost" => Some("Lost".to_string()),
            "running" => Some("Running".to_string()),
            _ => {
                return Err(format!(
                    "--from-game-status: unknown status '{v}' (expected won|lost|running)"
                ));
            }
        },
        None => None,
    };
    let min_ticks = u64_flag("--min-ticks")?;
    let max_ticks = u64_flag("--max-ticks")?;
    if let (Some(lo), Some(hi)) = (min_ticks, max_ticks) {
        if lo > hi {
            return Err(format!("--min-ticks {lo} is greater than --max-ticks {hi}"));
        }
    }
    Ok(RunFilter {
        source,
        run_type,
        tags,
        scenario_substr,
        seed,
        game_status,
        objective_only: flags.iter().any(|f| f == "--objective-only"),
        min_ticks,
        max_ticks,
    })
}

fn filter_message_word(f: &RunFilter) -> &'static str {
    if f.has_game_filters()
        && f.source.is_none()
        && f.tags.is_empty()
        && f.scenario_substr.is_none()
        && f.seed.is_none()
    {
        "game filters"
    } else {
        "filters"
    }
}

fn cmd_dataset(args: &[String]) -> ExitCode {
    let Some(sub) = args.get(1).map(String::as_str) else {
        return fail("dataset requires a subcommand: create | export | list");
    };
    let rest = &args[2.min(args.len())..];
    match sub {
        "create" => {
            let flags: Vec<String> = rest.to_vec();
            let pos = positionals(&flags, &[
                "--name", "--kind", "--from-run", "--from-experiment", "--tag", "--notes",
                "--from-game-status", "--min-ticks", "--max-ticks", "--from-source",
                "--from-type", "--from-tag", "--from-scenario", "--from-seed",
            ]);
            let Some(root) = pos.first() else {
                return fail("dataset create requires <dir>");
            };
            let (Ok(Some(name)), Ok(Some(kind_s))) = (parse_one(&flags, "--name"), parse_one(&flags, "--kind")) else {
                return fail("dataset create requires --name and --kind");
            };
            let Some(kind) = DatasetKind::parse(&kind_s) else {
                return fail(format!("--kind: unknown kind '{kind_s}' (rl_transitions|demonstrations|supervised_pairs|evaluation|other)"));
            };
            let mut run_ids: Vec<String> = Vec::new();
            for id in match parse_kv(&flags, "--from-run") {
                Ok(v) => v,
                Err(e) => return fail(e),
            } {
                if !run_ids.contains(&id) {
                    run_ids.push(id);
                }
            }
            // Generic run-selection filters (--from-source/--from-tag/--from-scenario/
            // --from-seed/--from-game-status/--objective-only/--min-ticks/--max-ticks):
            // matching runs from the store are unioned + deduped.
            let from_filter = match parse_from_filter(&flags) {
                Ok(f) => f,
                Err(e) => return fail(e),
            };
            let has_filter = !from_filter.is_empty();
            let from_experiments = match parse_kv(&flags, "--from-experiment") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            for exp_id in &from_experiments {
                let manifest = match experiment_manifest(root, exp_id) {
                    Ok(m) => m,
                    Err(err) => {
                        println!("DATASET FAILED: {err}");
                        return ExitCode::from(1);
                    }
                };
                let ids = match experiment_run_ids(root, &manifest) {
                    Ok(v) => v,
                    Err(err) => {
                        println!("DATASET FAILED: {err}");
                        return ExitCode::from(1);
                    }
                };
                for id in ids {
                    if !run_ids.contains(&id) {
                        run_ids.push(id);
                    }
                }
            }
            if has_filter {
                let matched = match RunStore::new(root).list_runs_filtered(&from_filter) {
                    Ok(v) => v,
                    Err(err) => {
                        println!("DATASET FAILED: {err}");
                        return ExitCode::from(1);
                    }
                };
                if matched.is_empty() {
                    println!(
                        "DATASET FAILED: no runs match {} ({}) in {root}",
                        filter_message_word(&from_filter),
                        from_filter.describe()
                    );
                    return ExitCode::from(1);
                }
                for m in matched {
                    if !run_ids.contains(&m.run_id) {
                        run_ids.push(m.run_id);
                    }
                }
            }
            if run_ids.is_empty() && from_experiments.is_empty() && !has_filter {
                return fail("dataset create requires --from-run <id>, --from-experiment <id>, game filters, or --from-* filters");
            }
            let tags = parse_kv(&flags, "--tag").unwrap_or_default();
            let notes = parse_one(&flags, "--notes").unwrap_or_default().unwrap_or_default();
            match create_dataset(root, &name, kind, &run_ids, &tags, &notes) {
                Ok(m) => {
                    println!(
                        "created {} v{} at {}: {} records from {} run(s) [{}]",
                        m.name,
                        m.version,
                        dataset_manifest_path(root, &m.name, m.version).display(),
                        m.stats.record_count,
                        m.stats.run_count,
                        m.kind.as_str(),
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    println!("DATASET FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        "export" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed = [
                "--name", "--version", "--out", "--split", "--run", "--source", "--type",
                "--tag", "--scenario", "--seed", "--game-status", "--objective-only",
                "--min-ticks", "--max-ticks", "--start-step", "--end-step",
            ];
            let is_bool = |a: &str| a == "--objective-only";
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown dataset export argument: {a}"));
                    }
                    i += if is_bool(a) { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(
                &flags,
                &[
                    "--name", "--version", "--out", "--split", "--run", "--source", "--type",
                    "--tag", "--scenario", "--seed", "--game-status", "--min-ticks",
                    "--max-ticks", "--start-step", "--end-step",
                ],
            );
            let Some(root) = pos.first() else {
                return fail("dataset export requires <dir>");
            };
            let (Ok(Some(name)), Ok(Some(out))) = (parse_one(&flags, "--name"), parse_one(&flags, "--out")) else {
                return fail("dataset export requires --name and --out");
            };
            let split = match parse_one(&flags, "--split") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            if let Some(sp) = &split {
                if !matches!(sp.as_str(), "train" | "val" | "test") {
                    return fail(format!("--split: unknown split '{sp}' (expected train|val|test)"));
                }
            }
            let run_filter = match parse_one(&flags, "--run") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let source_filter = match parse_one(&flags, "--source") {
                Ok(Some(v)) => match RunSource::parse(&v) {
                    Some(s) => Some(s),
                    None => {
                        return fail(format!(
                            "--source: unknown kind '{v}' (experiment|sweep|policy|human_demo|manual|other)"
                        ));
                    }
                },
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            let type_filter = match parse_one(&flags, "--type") {
                Ok(Some(v)) => match RunType::parse(&v.to_ascii_lowercase()) {
                    Some(t) => Some(t),
                    None => {
                        return fail(format!(
                            "--type: unknown type '{v}' (expected game|simulation)"
                        ));
                    }
                },
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            let tag_filters = match parse_kv(&flags, "--tag") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            for t in &tag_filters {
                match t.split_once('=') {
                    Some((k, _)) if !k.is_empty() => {}
                    _ => return fail(format!("--tag: expected key=value, got '{t}'")),
                }
            }
            let scenario_filter = match parse_one(&flags, "--scenario") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let seed_filter: Option<u64> = match parse_one(&flags, "--seed") {
                Ok(Some(v)) => match v.parse() {
                    Ok(n) => Some(n),
                    Err(_) => return fail(format!("--seed: invalid integer '{v}'")),
                },
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            let game_status = match parse_one(&flags, "--game-status") {
                Ok(Some(v)) => match v.to_ascii_lowercase().as_str() {
                    "won" => Some("Won".to_string()),
                    "lost" => Some("Lost".to_string()),
                    "running" => Some("Running".to_string()),
                    _ => {
                        return fail(format!(
                            "--game-status: unknown status '{v}' (expected won|lost|running)"
                        ));
                    }
                },
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            let objective_only = flags.iter().any(|f| f == "--objective-only");
            let parse_ticks = |key: &str| -> Result<Option<u64>, String> {
                match parse_one(&flags, key)? {
                    Some(v) => v
                        .parse::<u64>()
                        .map(Some)
                        .map_err(|_| format!("{key}: invalid integer '{v}'")),
                    None => Ok(None),
                }
            };
            let min_ticks = match parse_ticks("--min-ticks") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let max_ticks = match parse_ticks("--max-ticks") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            if let (Some(lo), Some(hi)) = (min_ticks, max_ticks) {
                if lo > hi {
                    return fail(format!("--min-ticks {lo} is greater than --max-ticks {hi}"));
                }
            }
            let start_step = match parse_ticks("--start-step") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let end_step = match parse_ticks("--end-step") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            if let (Some(a), Some(b)) = (start_step, end_step) {
                if a > b {
                    return fail(format!("--start-step {a} is greater than --end-step {b}"));
                }
            }
            let version: u32 = match parse_one(&flags, "--version") {
                Ok(Some(v)) => match v.parse() {
                    Ok(n) => n,
                    Err(_) => return fail(format!("--version: invalid integer '{v}'")),
                },
                _ => match engine_data::latest_version(root, &name) {
                    Ok(0) => {
                        println!("EXPORT FAILED: unknown dataset '{name}': no versions in {root}");
                        return ExitCode::from(1);
                    }
                    Ok(n) => n,
                    Err(e) => return fail(e),
                },
            };
            let filter = ExportFilter {
                run_type: type_filter,
                split,
                run_id: run_filter,
                source: source_filter,
                tags: tag_filters,
                scenario_substr: scenario_filter,
                seed: seed_filter,
                game_status,
                objective_only,
                min_ticks,
                max_ticks,
                start_step,
                end_step,
            };
            let result = if filter.is_default() {
                export_dataset(root, &name, version, &out)
            } else {
                export_dataset_filtered(root, &name, version, &filter, &out)
            };
            match result {
                Ok(s) => {
                    let mut scope_parts: Vec<String> = Vec::new();
                    if let Some(sp) = &filter.split {
                        scope_parts.push(format!("split={sp}"));
                    }
                    if let Some(r) = &filter.run_id {
                        scope_parts.push(format!("run={r}"));
                    }
                    let game_desc = filter.describe();
                    if !game_desc.is_empty() {
                        scope_parts.push(game_desc);
                    }
                    let scope = if scope_parts.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", scope_parts.join(" "))
                    };
                    println!(
                        "exported {} v{}{} -> {}: {} lines ({} records, {} runs, {} bytes, hash {})",
                        name, version, scope, s.path.display(), s.line_count, s.record_count,
                        s.run_count, s.bytes, s.content_hash
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    println!("EXPORT FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        "diff" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed = ["--name", "--from", "--to", "--json"];
            let is_bool = |a: &str| a == "--json";
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown dataset diff argument: {a}"));
                    }
                    i += if is_bool(a) { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(&flags, &["--name", "--from", "--to"]);
            let Some(root) = pos.first() else {
                return fail("dataset diff requires <dir>");
            };
            let (Ok(Some(name)), Ok(Some(from_s)), Ok(Some(to_s))) = (
                parse_one(&flags, "--name"),
                parse_one(&flags, "--from"),
                parse_one(&flags, "--to"),
            ) else {
                return fail("dataset diff requires --name <n> --from <v1> --to <v2>");
            };
            let parse_version = |flag: &str, v: &str| -> Result<u32, String> {
                v.parse::<u32>()
                    .map_err(|_| format!("{flag}: invalid version '{v}' (expected integer)"))
            };
            let from_v = match parse_version("--from", &from_s) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let to_v = match parse_version("--to", &to_s) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let diff = match diff_datasets(root, &name, from_v, to_v) {
                Ok(d) => d,
                Err(err) => {
                    println!("DATASET FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let json_text = match diff.to_json_pretty() {
                Ok(t) => t,
                Err(err) => {
                    println!("JSON FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            if flags.iter().any(|f| f == "--json") {
                println!("{json_text}");
                return ExitCode::SUCCESS;
            }
            let fmt_slice = |s: &Option<engine_data::SliceRange>| -> String {
                match s {
                    None => "all".to_string(),
                    Some(r) => match (r.step_start, r.step_end) {
                        (Some(a), Some(b)) => format!("{a}..={b}"),
                        (Some(a), None) => format!("{a}.."),
                        (None, Some(b)) => format!("..={b}"),
                        (None, None) => "all".to_string(),
                    },
                }
            };
            if diff.identical {
                println!(
                    "dataset diff {} v{} -> v{}: identical (no changes)",
                    diff.name, diff.from_version, diff.to_version
                );
            } else {
                println!(
                    "dataset diff {} v{} -> v{}: differs",
                    diff.name, diff.from_version, diff.to_version
                );
            }
            if !diff.runs_added.is_empty() {
                println!("  runs added: {}", diff.runs_added.join(", "));
            }
            if !diff.runs_removed.is_empty() {
                println!("  runs removed: {}", diff.runs_removed.join(", "));
            }
            for c in &diff.split_changes {
                println!(
                    "  split changed: {} [{}] -> [{}]",
                    c.run_id,
                    c.from.join(","),
                    c.to.join(",")
                );
            }
            for c in &diff.slice_changes {
                println!(
                    "  slice changed: {} {} -> {}",
                    c.run_id,
                    fmt_slice(&c.from),
                    fmt_slice(&c.to)
                );
            }
            if !diff.tag_diff.added.is_empty() || !diff.tag_diff.removed.is_empty() {
                println!(
                    "  tags: added=[{}] removed=[{}]",
                    diff.tag_diff.added.join(", "),
                    diff.tag_diff.removed.join(", ")
                );
            }
            if diff.notes.changed {
                println!("  notes: {:?} -> {:?}", diff.notes.from, diff.notes.to);
            }
            if diff.description.changed {
                println!(
                    "  description: {:?} -> {:?}",
                    diff.description.from, diff.description.to
                );
            }
            if diff.kind_changed {
                println!("  kind: {} -> {}", diff.kind_from, diff.kind_to);
            }
            println!(
                "  runs: {} -> {} ({:+})  records: {} -> {} ({:+})  entity_count_total: {} -> {} ({:+})",
                diff.runs.from, diff.runs.to, diff.runs.delta,
                diff.records.from, diff.records.to, diff.records.delta,
                diff.entity_count_at_start.from, diff.entity_count_at_start.to, diff.entity_count_at_start.delta
            );
            if diff.games.from.is_some() || diff.games.to.is_some() || diff.games.won_delta != 0 {
                let gv = |g: &Option<engine_data::GameOutcomeSummary>| {
                    (
                        g.as_ref().map(|x| x.won).unwrap_or(0),
                        g.as_ref().map(|x| x.lost).unwrap_or(0),
                        g.as_ref().map(|x| x.running).unwrap_or(0),
                        g.as_ref().map(|x| x.win_rate).unwrap_or(0.0),
                        g.as_ref().map(|x| x.avg_ticks).unwrap_or(0.0),
                    )
                };
                let (fw, fl, fr, fwr, fat) = gv(&diff.games.from);
                let (tw, tl, tr, twr, tat) = gv(&diff.games.to);
                println!(
                    "  games: won {fw}->{tw} ({:+}) lost {fl}->{tl} ({:+}) running {fr}->{tr} ({:+}) win_rate {fwr:.2}->{twr:.2} ({:+.2}) avg_ticks {fat:.1}->{tat:.1} ({:+.1})",
                    diff.games.won_delta,
                    diff.games.lost_delta,
                    diff.games.running_delta,
                    diff.games.win_rate_delta,
                    diff.games.avg_ticks_delta
                );
            }
            println!("\njson:\n{json_text}");
            ExitCode::SUCCESS
        }
        "show" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed = ["--name", "--version", "--json"];
            let is_bool = |a: &str| a == "--json";
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown dataset show argument: {a}"));
                    }
                    i += if is_bool(a) { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(&flags, &["--name", "--version"]);
            let Some(root) = pos.first() else {
                return fail("dataset show requires <dir>");
            };
            let Ok(Some(name)) = parse_one(&flags, "--name") else {
                return fail("dataset show requires --name <name>");
            };
            let version_arg = match parse_one(&flags, "--version") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let version: u32 = match version_arg {
                Some(v) => match v.parse::<u32>() {
                    Ok(n) => n,
                    Err(_) => return fail(format!("--version: invalid integer '{v}'")),
                },
                None => match engine_data::latest_version(root, &name) {
                    Ok(0) => {
                        println!("DATASET FAILED: unknown dataset '{name}': no versions in {root}");
                        return ExitCode::from(1);
                    }
                    Ok(n) => n,
                    Err(e) => return fail(e),
                },
            };
            let manifest = match load_dataset(root, &name, version) {
                Ok(m) => m,
                Err(err) => {
                    println!("DATASET FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let coverage = match dataset_coverage(root, &name, version) {
                Ok(c) => c,
                Err(err) => {
                    println!("DATASET FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let json_only = flags.iter().any(|f| f == "--json");
            let payload = serde_json::json!({ "manifest": &manifest, "coverage": &coverage });
            let json_text = match serde_json::to_string_pretty(&payload) {
                Ok(t) => t,
                Err(err) => {
                    println!("JSON FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            if json_only {
                println!("{json_text}");
                return ExitCode::SUCCESS;
            }
            println!(
                "dataset {} v{}  kind={}  runs={}  records={}  entity_count_total={}  per_run_entities={}..{}",
                manifest.name,
                manifest.version,
                manifest.kind.as_str(),
                coverage.run_count,
                coverage.record_count,
                manifest.stats.entity_count_at_start,
                coverage.entity_count_min,
                coverage.entity_count_max
            );
            if !manifest.description.is_empty() {
                println!("  description: {}", manifest.description);
            }
            if !manifest.notes.is_empty() {
                println!("  notes: {}", manifest.notes);
            }
            println!(
                "  tags: {}",
                if manifest.tags.is_empty() { "-".to_string() } else { manifest.tags.join(", ") }
            );
            println!(
                "  created: {}",
                manifest.created_at.as_deref().unwrap_or("-")
            );
            println!(
                "  lineage: runs=[{}] scenario_hashes=[{}] final_state_hashes=[{}]",
                manifest.lineage.run_ids.join(","),
                manifest.lineage.scenario_hashes.join(","),
                manifest.lineage.final_state_hashes.join(",")
            );
            println!("  splits:");
            for (split, sc) in &coverage.splits {
                let steps = match (sc.step_min, sc.step_max) {
                    (Some(a), Some(b)) => format!("{a}..={b}"),
                    _ => "-".to_string(),
                };
                println!(
                    "    {split}: runs={} records={} steps={steps} [{}]",
                    sc.run_count,
                    sc.record_count,
                    sc.runs.join(",")
                );
            }
            println!("  members:");
            for m in &manifest.members {
                let slice = match (m.step_start, m.step_end) {
                    (None, None) => "all".to_string(),
                    (Some(a), None) => format!("{a}.."),
                    (None, Some(b)) => format!("..={b}"),
                    (Some(a), Some(b)) => format!("{a}..={b}"),
                };
                let mut splits: Vec<&str> = Vec::new();
                for (sp, refs) in [
                    ("train", &manifest.splits.train),
                    ("val", &manifest.splits.val),
                    ("test", &manifest.splits.test),
                ] {
                    if refs.iter().any(|r| {
                        r.run_id == m.run_id
                            && r.step_start == m.step_start
                            && r.step_end == m.step_end
                    }) {
                        splits.push(sp);
                    }
                }
                let split_label = if splits.is_empty() { "-".to_string() } else { splits.join(",") };
                println!("    run {}  slice={slice}  split={split_label}", m.run_id);
            }
            println!(
                "  stats: run_count={} record_count={} entity_count_total={} split_record_counts={:?}",
                manifest.stats.run_count,
                manifest.stats.record_count,
                manifest.stats.entity_count_at_start,
                manifest.stats.split_record_counts
            );
            if !coverage.run_types.is_empty() {
                println!("  run_types: {}", fmt_counts(&coverage.run_types, "="));
            }
            if let Some(g) = &coverage.games {
                println!(
                    "  games: won={} lost={} running={} win_rate={:.2} avg_ticks={:.1}",
                    g.won, g.lost, g.running, g.win_rate, g.avg_ticks
                );
            }
            println!("\njson:\n{json_text}");
            ExitCode::SUCCESS
        }
        "add-run" | "remove-run" | "split" | "slice" | "set" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed: &[&str] = match sub {
                "add-run" => &[
                    "--name", "--run", "--split", "--start", "--end", "--from-game-status",
                    "--objective-only", "--min-ticks", "--max-ticks", "--from-source",
                    "--from-type", "--from-tag", "--from-scenario", "--from-seed",
                ],
                "remove-run" => &["--name", "--run"],
                "split" => &["--name", "--run", "--split"],
                "slice" => &["--name", "--run", "--start", "--end"],
                _ => &["--name", "--tag", "--notes", "--description"],
            };
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown dataset {sub} argument: {a}"));
                    }
                    i += if a == "--objective-only" { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(
                &flags,
                &[
                    "--name", "--run", "--split", "--start", "--end", "--tag", "--notes",
                    "--description", "--from-game-status", "--min-ticks", "--max-ticks",
                    "--from-source", "--from-type", "--from-tag", "--from-scenario",
                    "--from-seed",
                ],
            );
            let Some(root) = pos.first() else {
                return fail(format!("dataset {sub} requires <dir>"));
            };
            let Ok(Some(name)) = parse_one(&flags, "--name") else {
                return fail(format!("dataset {sub} requires --name"));
            };
            let parse_split_arg = |flags: &[String], required: bool| -> Result<Option<String>, String> {
                let split = parse_one(flags, "--split")?;
                if split.is_none() && required {
                    return Err(format!("dataset {sub} requires --split train|val|test"));
                }
                if let Some(s) = &split {
                    if !matches!(s.as_str(), "train" | "val" | "test") {
                        return Err(format!("--split: unknown split '{s}' (expected train|val|test)"));
                    }
                }
                Ok(split)
            };
            let parse_u64_arg = |flags: &[String], key: &str| -> Result<Option<u64>, String> {
                match parse_one(flags, key)? {
                    Some(v) => v
                        .parse::<u64>()
                        .map(Some)
                        .map_err(|_| format!("{key}: invalid integer '{v}'")),
                    None => Ok(None),
                }
            };
            let report = |res: Result<DatasetManifest, engine_data::DataError>, action: &str| -> ExitCode {
                match res {
                    Ok(m) => {
                        println!(
                            "dataset {} v{}  {}  records={} runs={}  manifest={}",
                            m.name,
                            m.version,
                            action,
                            m.stats.record_count,
                            m.stats.run_count,
                            dataset_manifest_path(root, &m.name, m.version).display(),
                        );
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        println!("DATASET FAILED: {err}");
                        ExitCode::from(1)
                    }
                }
            };
            match sub {
                "add-run" => {
                    let mut run_ids: Vec<String> = Vec::new();
                    for id in match parse_kv(&flags, "--run") {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    } {
                        if !run_ids.contains(&id) {
                            run_ids.push(id);
                        }
                    }
                    // Generic run-selection filters (--from-* + game filters): matching
                    // runs from the store are unioned/deduped with --run ids.
                    let from_filter = match parse_from_filter(&flags) {
                        Ok(f) => f,
                        Err(e) => return fail(e),
                    };
                    if !from_filter.is_empty() {
                        let matched = match RunStore::new(root).list_runs_filtered(&from_filter) {
                            Ok(v) => v,
                            Err(err) => {
                                println!("DATASET FAILED: {err}");
                                return ExitCode::from(1);
                            }
                        };
                        if matched.is_empty() {
                            println!(
                                "DATASET FAILED: no runs match {} ({}) in {root}",
                                filter_message_word(&from_filter),
                                from_filter.describe()
                            );
                            return ExitCode::from(1);
                        }
                        for m in matched {
                            if !run_ids.contains(&m.run_id) {
                                run_ids.push(m.run_id);
                            }
                        }
                    }
                    if run_ids.is_empty() {
                        return fail("dataset add-run requires --run <id>, game filters, or --from-* filters");
                    }
                    let split = match parse_split_arg(&flags, false) {
                        Ok(v) => v.unwrap_or_else(|| "train".to_string()),
                        Err(e) => return fail(e),
                    };
                    let start = match parse_u64_arg(&flags, "--start") {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    let end = match parse_u64_arg(&flags, "--end") {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    let slice = match (start, end) {
                        (None, None) => None,
                        (Some(a), Some(b)) => Some((a, b)),
                        _ => return fail("--start and --end must be given together"),
                    };
                    let res = add_runs_to_dataset(root, &name, &run_ids, &split, slice);
                    report(res, &format!("add-run {} split={split}", run_ids.join(",")))
                }
                "remove-run" => {
                    let Ok(Some(run_id)) = parse_one(&flags, "--run") else {
                        return fail("dataset remove-run requires --run <id>");
                    };
                    let res = remove_run_from_dataset(root, &name, &run_id);
                    report(res, &format!("remove-run {run_id}"))
                }
                "split" => {
                    let Ok(Some(run_id)) = parse_one(&flags, "--run") else {
                        return fail("dataset split requires --run <id>");
                    };
                    let split = match parse_split_arg(&flags, true) {
                        Ok(Some(s)) => s,
                        Ok(None) => unreachable!(),
                        Err(e) => return fail(e),
                    };
                    let res = assign_run_split(root, &name, &run_id, &split);
                    report(res, &format!("split {run_id} -> {split}"))
                }
                "slice" => {
                    let Ok(Some(run_id)) = parse_one(&flags, "--run") else {
                        return fail("dataset slice requires --run <id>");
                    };
                    let start = match parse_u64_arg(&flags, "--start") {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    let end = match parse_u64_arg(&flags, "--end") {
                        Ok(v) => v,
                        Err(e) => return fail(e),
                    };
                    let res = set_member_slice(root, &name, &run_id, start, end);
                    report(res, &format!("slice {run_id} start={start:?} end={end:?}"))
                }
                "set" => {
                    let has = |k: &str| flags.iter().any(|f| f == k);
                    let tags = if has("--tag") {
                        match parse_kv(&flags, "--tag") {
                            Ok(v) => Some(v),
                            Err(e) => return fail(e),
                        }
                    } else {
                        None
                    };
                    let notes = parse_one(&flags, "--notes").unwrap_or_default();
                    let description = parse_one(&flags, "--description").unwrap_or_default();
                    if tags.is_none() && notes.is_none() && description.is_none() {
                        return fail("dataset set requires at least one of --tag, --notes, --description");
                    }
                    let res = set_dataset_metadata(
                        root,
                        &name,
                        tags.as_deref(),
                        notes.as_deref(),
                        description.as_deref(),
                    );
                    report(res, "set metadata")
                }
                _ => unreachable!(),
            }
        }
        "list" => {
            let Some(root) = rest.first() else {
                return fail("dataset list requires <dir>");
            };
            match list_datasets(root) {
                Ok(list) => {
                    if list.is_empty() {
                        println!("no datasets in {root}");
                    }
                    for (name, versions) in list {
                        let vs: Vec<String> = versions.iter().map(|v| format!("v{v}")).collect();
                        println!("{name}  {}", vs.join(" "));
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    println!("DATASET LIST FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        other => fail(format!("unknown dataset subcommand: {other}")),
    }
}

fn fmt_summary(s: &NumericSummary) -> String {
    format!("min={:.4} mean={:.4} max={:.4} (n={})", s.min, s.mean, s.max, s.count)
}

fn fmt_counts<T: std::fmt::Display>(map: &BTreeMap<String, T>, sep: &str) -> String {
    map.iter().map(|(k, v)| format!("{k}{sep}{v}")).collect::<Vec<_>>().join(" ")
}

fn print_overview(root: &str, o: &StoreOverview) {
    if o.is_empty() {
        println!("store {root}: empty (0 runs, 0 datasets, 0 experiments)");
        return;
    }
    println!(
        "store {root}  runs={}  records~{}  datasets={} ({} version(s))  experiments={}",
        o.run_count, o.record_count_estimated, o.dataset_count, o.dataset_version_count, o.experiment_count
    );
    if !o.by_source.is_empty() {
        println!("  sources: {}", fmt_counts(&o.by_source, "="));
    }
    if !o.runs_by_type.is_empty() {
        println!("  types: {}", fmt_counts(&o.runs_by_type, "="));
    }
    if !o.by_scenario.is_empty() {
        println!("  scenarios: {}", fmt_counts(&o.by_scenario, "="));
    }
    if let (Some(lo), Some(hi)) = (o.seed_min, o.seed_max) {
        println!("  seeds: {} distinct ({}..{})", o.distinct_seeds, lo, hi);
    }
    if let (Some(lo), Some(hi)) = (o.steps_min, o.steps_max) {
        println!(
            "  steps: min={} median={:.0} max={}  entity_count={}..{}",
            lo,
            o.steps_median.unwrap_or(0.0),
            hi,
            o.entity_count_min,
            o.entity_count_max
        );
    }
    if !o.tags.is_empty() {
        println!("  tags: {}", fmt_counts(&o.tags, "="));
    }
    println!(
        "  game_meta_runs={}  action_script_runs={}  runs_without_totals={}",
        o.runs_with_game_meta, o.runs_with_action_script, o.runs_without_totals
    );
    if o.events_total > 0 || !o.events_by_kind.is_empty() {
        println!(
            "  events_total={} ({})",
            o.events_total,
            if o.events_by_kind.is_empty() { "-".to_string() } else { fmt_counts(&o.events_by_kind, "=") }
        );
    }
    if o.actions_total > 0 || !o.actions_by_kind.is_empty() {
        println!(
            "  actions_total={} ({})",
            o.actions_total,
            if o.actions_by_kind.is_empty() { "-".to_string() } else { fmt_counts(&o.actions_by_kind, "=") }
        );
    }
    if let Some(g) = &o.games {
        println!(
            "  games: won={} lost={} running={} win_rate={:.2} avg_ticks={:.1}",
            g.won, g.lost, g.running, g.win_rate, g.avg_ticks
        );
    }
    for d in &o.datasets {
        println!(
            "  dataset {} latest=v{} versions={:?} runs={} records={}",
            d.name, d.latest_version, d.versions, d.run_count, d.record_count
        );
    }
    for e in &o.experiments {
        println!(
            "  experiment {} status={} variants={} runs={} name={}",
            e.experiment_id, e.status, e.variant_count, e.run_count, e.name
        );
    }
}

fn cmd_stats(args: &[String]) -> ExitCode {
    let flags: Vec<String> = args[1..].to_vec();
    let pos = positionals(&flags, &["--run", "--dataset", "--experiment", "--version"]);
    let Some(root) = pos.first() else {
        return fail("stats requires <dir>");
    };
    let run_id = match parse_one(&flags, "--run") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let dataset = match parse_one(&flags, "--dataset") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let experiment = match parse_one(&flags, "--experiment") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let timeseries = flags.iter().any(|f| f == "--timeseries");
    let all = flags.iter().any(|f| f == "--all");
    if all && (run_id.is_some() || dataset.is_some() || experiment.is_some()) {
        return fail("stats: --all cannot be combined with --run, --dataset, or --experiment");
    }
    if all {
        let overview = match store_overview(root) {
            Ok(o) => o,
            Err(err) => {
                println!("STATS FAILED: {err}");
                return ExitCode::from(1);
            }
        };
        print_overview(root, &overview);
        return match overview.to_json_pretty() {
            Ok(json) => {
                println!("\njson:\n{json}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                println!("JSON FAILED: {err}");
                ExitCode::from(1)
            }
        };
    }
    let chosen = [run_id.is_some(), dataset.is_some(), experiment.is_some()]
        .iter()
        .filter(|b| **b)
        .count();
    if chosen == 0 {
        return fail("stats: requires --run <run_id>, --dataset <name>, or --experiment <id>");
    }
    if chosen > 1 {
        return fail("stats: pass only one of --run, --dataset, --experiment");
    }
    match (run_id, dataset, experiment) {
        (Some(run_id), None, None) if timeseries => match run_timeseries(root, &run_id) {
            Err(err) => {
                println!("STATS FAILED: {err}");
                ExitCode::from(1)
            }
            Ok(ts) => {
                println!("timeseries run {}  samples={}", run_id, ts.steps.len());
                match ts.to_json_pretty() {
                    Ok(json) => {
                        println!("\njson:\n{json}");
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        println!("JSON FAILED: {err}");
                        ExitCode::from(1)
                    }
                }
            }
        },
        (Some(run_id), None, None) => match run_stats(root, &run_id) {
            Err(err) => {
                println!("STATS FAILED: {err}");
                ExitCode::from(1)
            }
            Ok(s) => {
                println!(
                    "run {}  seed={}  source={}  type={}  dt={}  samples={}  steps={}..{} (span {})  time_span={:.6}s",
                    s.run_id, s.seed, s.source, s.run_type.as_str(), s.fixed_dt, s.sample_count,
                    s.step_min, s.step_max, s.step_span, s.time_span
                );
                println!(
                    "  entity_count min={} max={} last={}",
                    s.entity_count_min, s.entity_count_max, s.entity_count_last
                );
                println!("  mean_speed {}", fmt_summary(&s.mean_speed));
                println!("  max_speed  {}", fmt_summary(&s.max_speed));
                println!(
                    "  state_hash distinct={} changes={}",
                    s.state_hash_distinct, s.state_hash_changes
                );
                if let Some(g) = &s.game {
                    if g.objective {
                        println!("  game: {} ticks={}", g.status, g.ticks);
                    } else {
                        println!("  game: {} ticks={} (no objective)", g.status, g.ticks);
                    }
                }
                if s.action_count > 0 {
                    let kinds: Vec<String> = s
                        .action_counts
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    println!("  actions total={} ({})", s.action_count, kinds.join(" "));
                }
                if s.event_count > 0 || !s.event_counts.is_empty() {
                    let kinds: Vec<String> = s
                        .event_counts
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    println!(
                        "  events total={} ({}), dropped={}",
                        s.event_count,
                        if kinds.is_empty() { "-".to_string() } else { kinds.join(" ") },
                        s.events_dropped,
                    );
                }
                for (field, sum) in &s.entity_fields {
                    println!("  entity.{field} {}", fmt_summary(sum));
                }
                for d in &s.datasets {
                    println!(
                        "  dataset {} v{} [{}]{}",
                        d.dataset,
                        d.version,
                        d.splits.join(","),
                        if d.sliced { " (sliced)" } else { "" }
                    );
                }
                match s.to_json_pretty() {
                    Ok(json) => println!("\njson:\n{json}"),
                    Err(err) => {
                        println!("JSON FAILED: {err}");
                        return ExitCode::from(1);
                    }
                }
                ExitCode::SUCCESS
            }
        },
        (None, Some(name), None) => {
            let version = match parse_one(&flags, "--version") {
                Ok(Some(v)) => match v.parse::<u32>() {
                    Ok(n) => n,
                    Err(_) => return fail(format!("--version: invalid integer '{v}'")),
                },
                Ok(None) => match engine_data::latest_version(root, &name) {
                    Ok(0) => {
                        println!("STATS FAILED: unknown dataset '{name}': no versions in {root}");
                        return ExitCode::from(1);
                    }
                    Ok(n) => n,
                    Err(err) => return fail(err),
                },
                Err(e) => return fail(e),
            };
            if timeseries {
                return match dataset_timeseries(root, &name, version) {
                    Err(err) => {
                        println!("STATS FAILED: {err}");
                        ExitCode::from(1)
                    }
                    Ok(g) => {
                        println!("timeseries dataset {} v{}  samples={}", name, version, g.steps.len());
                        match g.to_json_pretty() {
                            Ok(json) => {
                                println!("\njson:\n{json}");
                                ExitCode::SUCCESS
                            }
                            Err(err) => {
                                println!("JSON FAILED: {err}");
                                ExitCode::from(1)
                            }
                        }
                    }
                };
            }
            match dataset_coverage(root, &name, version) {
                Err(err) => {
                    println!("STATS FAILED: {err}");
                    ExitCode::from(1)
                }
                Ok(c) => {
                    println!(
                        "dataset {} v{}  kind={}  runs={}  records={}  seeds={:?}  steps={:?}..{:?}  run_steps={:?}..{:?}  entity_count={}..{}",
                        c.name, c.version, c.kind.as_str(), c.run_count, c.record_count,
                        c.seeds, c.step_min, c.step_max, c.run_steps_min, c.run_steps_max,
                        c.entity_count_min, c.entity_count_max
                    );
                    for (split, sc) in &c.splits {
                        println!(
                            "  split {}: runs={} records={} steps={:?}..{:?} [{}]",
                            split, sc.run_count, sc.record_count, sc.step_min, sc.step_max,
                            sc.runs.join(",")
                        );
                    }
                    let sources: Vec<String> = c.run_sources.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    println!("  run_sources: {}", if sources.is_empty() { "-".to_string() } else { sources.join(" ") });
                    if !c.run_types.is_empty() {
                        println!("  run_types: {}", fmt_counts(&c.run_types, "="));
                    }
                    println!("  scenario_hashes: {}", c.scenario_hashes.join(","));
                    println!("  final_state_hashes: {}", c.final_state_hashes.join(","));
                    if let Some(gm) = &c.games {
                        println!(
                            "  games: won={} lost={} running={} win_rate={:.2} avg_ticks={:.1}",
                            gm.won, gm.lost, gm.running, gm.win_rate, gm.avg_ticks
                        );
                    }
                    match c.to_json_pretty() {
                        Ok(json) => println!("\njson:\n{json}"),
                        Err(err) => {
                            println!("JSON FAILED: {err}");
                            return ExitCode::from(1);
                        }
                    }
                    ExitCode::SUCCESS
                }
            }
        }
        (None, None, Some(exp_id)) => {
            let manifest = match experiment_manifest(root, &exp_id) {
                Ok(m) => m,
                Err(err) => {
                    println!("STATS FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let run_ids = match experiment_run_ids(root, &manifest) {
                Ok(v) => v,
                Err(err) => {
                    println!("STATS FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            if timeseries {
                return match runs_group_timeseries(root, &run_ids) {
                    Err(err) => {
                        println!("STATS FAILED: {err}");
                        ExitCode::from(1)
                    }
                    Ok(g) => {
                        println!("timeseries experiment {}  samples={}", exp_id, g.steps.len());
                        match g.to_json_pretty() {
                            Ok(json) => {
                                println!("\njson:\n{json}");
                                ExitCode::SUCCESS
                            }
                            Err(err) => {
                                println!("JSON FAILED: {err}");
                                ExitCode::from(1)
                            }
                        }
                    }
                };
            }
            match summarize_runs(root, &run_ids) {
                Err(err) => {
                    println!("STATS FAILED: {err}");
                    ExitCode::from(1)
                }
                Ok(g) => {
                    println!(
                        "experiment {}  runs={}  records={}  seeds={:?}  steps={:?}..{:?}  entity_count={}..{}  distinct_final_hashes={}  distinct_scenario_hashes={}",
                        exp_id, g.run_count, g.record_count, g.seeds, g.step_min, g.step_max,
                        g.entity_count_min, g.entity_count_max,
                        g.distinct_final_state_hashes, g.distinct_scenario_hashes
                    );
                    println!("  mean_speed {}", fmt_summary(&g.mean_speed));
                    println!("  max_speed  {}", fmt_summary(&g.max_speed));
                    println!(
                        "  state_hash distinct_total={} changes_total={}",
                        g.state_hash_distinct_total, g.state_hash_changes_total
                    );
                    if g.event_count > 0 {
                        let kinds: Vec<String> = g
                            .event_counts
                            .iter()
                            .map(|(k, v)| format!("{k}={v}"))
                            .collect();
                        println!("  events total={} ({})", g.event_count, kinds.join(" "));
                    }
                    if let Some(gm) = &g.games {
                        println!(
                            "  games: won={} lost={} running={} win_rate={:.2} avg_ticks={:.1}",
                            gm.won, gm.lost, gm.running, gm.win_rate, gm.avg_ticks
                        );
                    }
                    println!("  scenario_hashes: {}", g.scenario_hashes.join(","));
                    println!("  final_state_hashes: {}", g.final_state_hashes.join(","));
                    for r in &g.runs {
                        println!(
                            "  run {}  seed={}  source={}  samples={}  steps={}..{}  state_hash distinct={} changes={}  entity_count={}..{}",
                            r.run_id, r.seed, r.source, r.sample_count, r.step_min, r.step_max,
                            r.state_hash_distinct, r.state_hash_changes,
                            r.entity_count_min, r.entity_count_max
                        );
                    }
                    match g.to_json_pretty() {
                        Ok(json) => println!("\njson:\n{json}"),
                        Err(err) => {
                            println!("JSON FAILED: {err}");
                            return ExitCode::from(1);
                        }
                    }
                    ExitCode::SUCCESS
                }
            }
        }
        _ => fail("stats: pass only one of --run, --dataset, --experiment"),
    }
}

fn cmd_sweep(args: &[String]) -> ExitCode {
    let flags: Vec<String> = args[1..].to_vec();
    let mut json_only = false;
    let mut i = 0;
    while i < flags.len() {
        let a = flags[i].as_str();
        if a == "--out" {
            i += 2;
        } else if a == "--json" {
            json_only = true;
            i += 1;
        } else if a.starts_with("--") {
            return fail(format!("unknown sweep argument: {a}"));
        } else {
            i += 1;
        }
    }
    let pos = positionals(&flags, &["--out"]);
    let Some(exp_path) = pos.first() else {
        return fail("sweep requires <experiment.toml>");
    };
    if pos.len() > 1 {
        return fail(format!("unexpected argument: {}", pos[1]));
    }
    let out = match parse_one(&flags, "--out") {
        Ok(Some(v)) => v,
        Ok(None) => return fail("sweep requires --out <store_dir>"),
        Err(e) => return fail(e),
    };
    match engine_sweep::run_experiment_file(exp_path, &out) {
        Err(err) => {
            println!("INVALID {exp_path}: {err}");
            ExitCode::from(1)
        }
        Ok(summary) => {
            if json_only {
                let variants: Vec<serde_json::Value> = summary
                    .manifest
                    .variants
                    .iter()
                    .map(|v| {
                        serde_json::json!({
                            "index": v.index,
                            "name": v.name,
                            "origin": v.origin,
                            "seed": v.seed,
                            "overrides": v.overrides,
                            "run_id": v.run_id,
                            "scenario_hash": v.scenario_hash,
                            "initial_state_hash": v.initial_state_hash,
                            "final_state_hash": v.final_state_hash,
                            "data_hash": v.data_hash,
                            "sample_count": v.sample_count,
                            "status": summary.status.as_str(),
                        })
                    })
                    .collect();
                let payload = serde_json::json!({
                    "experiment_id": summary.experiment_id,
                    "name": summary.name,
                    "status": summary.status.as_str(),
                    "base_scenario_hash": summary.base_scenario_hash,
                    "variant_count": summary.variant_count,
                    "run_ids": summary.run_ids,
                    "manifest_path": summary.manifest_path.display().to_string(),
                    "variants": variants,
                    "manifest": summary.manifest,
                });
                match serde_json::to_string_pretty(&payload) {
                    Ok(json) => {
                        println!("{json}");
                        return ExitCode::SUCCESS;
                    }
                    Err(err) => {
                        println!("JSON FAILED: {err}");
                        return ExitCode::from(1);
                    }
                }
            }
            println!(
                "experiment {}  name={}  status={}  variants={}  manifest={}",
                summary.experiment_id,
                summary.name,
                summary.status.as_str(),
                summary.variant_count,
                summary.manifest_path.display(),
            );
            for v in &summary.manifest.variants {
                println!(
                    "  variant[{}] {}  seed={}  run={}  final={}  samples={}  status={}",
                    v.index,
                    v.name,
                    v.seed,
                    v.run_id,
                    v.final_state_hash,
                    v.sample_count,
                    summary.status.as_str(),
                );
            }
            ExitCode::SUCCESS
        }
    }
}


fn print_verify_report(rep: &VerifyReport) -> ExitCode {
    let label = match (&rep.run_id, &rep.dataset, rep.version) {
        (Some(id), _, _) => format!("run {id}"),
        (_, Some(name), Some(v)) => format!("dataset {name} v{v}"),
        (_, Some(name), None) => format!("dataset {name}"),
        _ => rep.kind.clone(),
    };
    let passed = rep.checks.iter().filter(|c| c.ok).count();
    if rep.ok {
        println!(
            "verify {}: OK ({} check(s) passed, {} record(s))",
            label,
            passed,
            rep.records.unwrap_or(rep.samples.unwrap_or(0))
        );
    } else {
        println!(
            "verify {}: FAILED ({} problem(s))",
            label,
            rep.problems.len()
        );
        for p in &rep.problems {
            if p.path.is_empty() {
                println!("  - [{}] {}", p.code, p.message);
            } else {
                println!("  - [{}] {}: {}", p.code, p.path, p.message);
            }
        }
    }
    match rep.to_json_pretty() {
        Ok(json) => println!("\njson:\n{json}"),
        Err(err) => {
            println!("JSON FAILED: {err}");
            return ExitCode::from(1);
        }
    }
    if rep.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_verify(args: &[String]) -> ExitCode {
    let flags: Vec<String> = args[1..].to_vec();
    let allowed = [
        "--run", "--dataset", "--version", "--replay", "--action-script", "--scenario",
        "--all", "--json",
    ];
    let is_bool = |a: &str| a == "--replay" || a == "--all" || a == "--json";
    let mut i = 0;
    while i < flags.len() {
        let a = flags[i].as_str();
        if a.starts_with("--") {
            if !allowed.contains(&a) {
                return fail(format!("unknown verify argument: {a}"));
            }
            i += if is_bool(a) { 1 } else { 2 };
        } else {
            i += 1;
        }
    }
    let pos = positionals(&flags, &["--run", "--dataset", "--version", "--action-script", "--scenario"]);
    let Some(root) = pos.first() else {
        return fail("verify requires <store_dir>");
    };
    let run_id = match parse_one(&flags, "--run") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let dataset = match parse_one(&flags, "--dataset") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let version_arg = match parse_one(&flags, "--version") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let replay = flags.iter().any(|f| f == "--replay");
    let action_script = match parse_one(&flags, "--action-script") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let scenario_override = match parse_one(&flags, "--scenario") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let verify_all = flags.iter().any(|f| f == "--all");
    let json_only = flags.iter().any(|f| f == "--json");
    if verify_all {
        if run_id.is_some()
            || dataset.is_some()
            || replay
            || action_script.is_some()
            || scenario_override.is_some()
        {
            return fail("verify: --all cannot be combined with --run/--dataset/--replay/--action-script/--scenario");
        }
        let rep = match engine_data::verify_store(root) {
            Ok(r) => r,
            Err(err) => {
                println!("VERIFY FAILED: {err}");
                return ExitCode::from(1);
            }
        };
        let json_text = match rep.to_json_pretty() {
            Ok(t) => t,
            Err(err) => {
                println!("JSON FAILED: {err}");
                return ExitCode::from(1);
            }
        };
        if json_only {
            println!("{json_text}");
            return if rep.ok { ExitCode::SUCCESS } else { ExitCode::from(1) };
        }
        for item in rep.runs.iter().chain(rep.datasets.iter()) {
            let label = if let Some(id) = &item.run_id {
                format!("run {id}")
            } else if let Some(ds) = &item.dataset {
                format!("dataset {ds} v{}", item.version.unwrap_or(0))
            } else {
                item.kind.clone()
            };
            if item.ok {
                println!(
                    "verify {label}: OK ({} check(s), {} record(s))",
                    item.checks.len(),
                    item.records.unwrap_or(item.samples.unwrap_or(0))
                );
            } else {
                println!("verify {label}: FAILED ({} problem(s))", item.problems.len());
                for p in &item.problems {
                    if p.path.is_empty() {
                        println!("  - [{}] {}", p.code, p.message);
                    } else {
                        println!("  - [{}] {}: {}", p.code, p.path, p.message);
                    }
                }
            }
        }
        println!(
            "store: ok={} failed={}  (runs: {} ok / {} failed, datasets: {} ok / {} failed)",
            rep.ok_count,
            rep.failed_count,
            rep.run_ok,
            rep.run_failed,
            rep.dataset_ok,
            rep.dataset_failed
        );
        println!("\njson:\n{json_text}");
        return if rep.ok { ExitCode::SUCCESS } else { ExitCode::from(1) };
    }
    if run_id.is_some() == dataset.is_some() {
        return fail("verify requires exactly one of --run <id> or --dataset <name>");
    }
    if dataset.is_some() && (replay || action_script.is_some() || scenario_override.is_some()) {
        return fail("--replay/--action-script/--scenario are only valid with --run");
    }
    match (run_id, dataset) {
        (Some(run_id), None) => {
            let mut rep = match verify_run(root, &run_id) {
                Ok(r) => r,
                Err(err) => {
                    println!("VERIFY FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            if replay {
                let store = RunStore::new(root);
                let manifest = match store.load_manifest(&run_id) {
                    Ok(m) => m,
                    Err(err) => {
                        println!("VERIFY FAILED: {err}");
                        return ExitCode::from(1);
                    }
                };
                let script_path_opt = action_script.clone();
                let actions = match &script_path_opt {
                    Some(path) => match load_action_script(path) {
                        Ok(a) => a,
                        Err(err) => {
                            println!("VERIFY FAILED: replay: {err}");
                            return ExitCode::from(1);
                        }
                    },
                    None => Vec::new(),
                };
                let path_str = scenario_override
                    .clone()
                    .or_else(|| (!manifest.scenario_path.is_empty()).then(|| manifest.scenario_path.clone()));
                let Some(path_str) = path_str else {
                    println!("VERIFY FAILED: replay: run manifest has no scenario_path; pass --scenario <file>");
                    return ExitCode::from(1);
                };
                let resolved = if Path::new(&path_str).is_file() {
                    Some(PathBuf::from(&path_str))
                } else {
                    let alt = Path::new(root).join(&path_str);
                    alt.is_file().then_some(alt)
                };
                let Some(scenario_path) = resolved else {
                    println!(
                        "VERIFY FAILED: replay: cannot resolve scenario path '{path_str}' (pass --scenario <file>)"
                    );
                    return ExitCode::from(1);
                };
                let scenario = match Scenario::load(&scenario_path) {
                    Ok(s) => s,
                    Err(err) => {
                        println!("VERIFY FAILED: replay: {err}");
                        return ExitCode::from(1);
                    }
                };
                match replay_run(&manifest, &scenario, &actions) {
                    Err(err) => {
                        println!("VERIFY FAILED: replay: {err}");
                        return ExitCode::from(1);
                    }
                    Ok(rr) => {
                        println!(
                            "replay: steps={} final_state_hash={} manifest={} match={} script_hash={} script_match={}",
                            rr.steps,
                            rr.actual_final_hash,
                            rr.expected_final_hash,
                            rr.final_hash_matched,
                            rr.actual_action_script_hash.as_deref().unwrap_or("-"),
                            rr.script_hash_matched,
                        );
                        if !rr.final_hash_matched {
                            rep.problems.push(engine_data::VerifyProblem {
                                code: "replay_final_hash".to_string(),
                                path: format!("runs/{run_id}/manifest.toml: final_state_hash"),
                                message: format!(
                                    "replay final hash {}, manifest {}",
                                    rr.actual_final_hash, rr.expected_final_hash
                                ),
                            });
                            rep.ok = false;
                        }
                        if !rr.script_hash_matched {
                            rep.problems.push(engine_data::VerifyProblem {
                                code: "replay_action_script_hash".to_string(),
                                path: format!("runs/{run_id}/manifest.toml: action_script_hash"),
                                message: format!(
                                    "replay action script hash {}, manifest {}",
                                    rr.actual_action_script_hash.as_deref().unwrap_or("none"),
                                    rr.expected_action_script_hash.as_deref().unwrap_or("none")
                                ),
                            });
                            rep.ok = false;
                        }
                    }
                }
            }
            print_verify_report(&rep)
        }
        (None, Some(name)) => {
            let version = match version_arg {
                Some(v) => match v.parse::<u32>() {
                    Ok(n) => n,
                    Err(_) => return fail(format!("--version: invalid integer '{v}'")),
                },
                None => match engine_data::latest_version(root, &name) {
                    Ok(0) => {
                        println!("VERIFY FAILED: unknown dataset '{name}': no versions in {root}");
                        return ExitCode::from(1);
                    }
                    Ok(n) => n,
                    Err(err) => return fail(err),
                },
            };
            match verify_dataset(root, &name, version) {
                Ok(rep) => print_verify_report(&rep),
                Err(err) => {
                    println!("VERIFY FAILED: {err}");
                    ExitCode::from(1)
                }
            }
        }
        _ => unreachable!(),
    }
}

fn fmt_counts_or_dash<T: std::fmt::Display>(map: &BTreeMap<String, T>, sep: &str) -> String {
    if map.is_empty() { "-".to_string() } else { fmt_counts(map, sep) }
}

fn cmd_analysis(args: &[String]) -> ExitCode {
    let Some(sub) = args.get(1).map(String::as_str) else {
        return fail("analysis requires a subcommand: export | list");
    };
    let rest = &args[2.min(args.len())..];
    match sub {
        "export" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed = ["--name", "--version", "--deterministic", "--json"];
            let is_bool = |a: &str| matches!(a, "--deterministic" | "--json");
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown analysis export argument: {a}"));
                    }
                    i += if is_bool(a) { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(&flags, &["--name", "--version"]);
            let Some(root) = pos.first() else {
                return fail("analysis export requires <store_dir>");
            };
            let Ok(Some(name)) = parse_one(&flags, "--name") else {
                return fail("analysis export requires --name <dataset>");
            };
            let version_arg = match parse_one(&flags, "--version") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let version: u32 = match version_arg {
                Some(v) => match v.parse::<u32>() {
                    Ok(n) => n,
                    Err(_) => return fail(format!("--version: invalid integer '{v}'")),
                },
                None => match engine_data::latest_version(root, &name) {
                    Ok(0) => {
                        println!("ANALYSIS FAILED: unknown dataset '{name}': no versions in {root}");
                        return ExitCode::from(1);
                    }
                    Ok(n) => n,
                    Err(err) => return fail(err),
                },
            };
            let res = if flags.iter().any(|f| f == "--deterministic") {
                export_for_analysis_at(root, &name, version, 0)
            } else {
                export_for_analysis(root, &name, version)
            };
            let res = match res {
                Ok(r) => r,
                Err(err) => {
                    println!("ANALYSIS FAILED: {err}");
                    return ExitCode::from(1);
                }
            };
            let json_only = flags.iter().any(|f| f == "--json");
            if json_only {
                let payload = serde_json::json!({
                    "dir": res.dir.display().to_string(),
                    "replaced": res.replaced,
                    "snapshot": &res.snapshot,
                });
                match serde_json::to_string_pretty(&payload) {
                    Ok(t) => {
                        println!("{t}");
                        return ExitCode::SUCCESS;
                    }
                    Err(err) => {
                        println!("JSON FAILED: {err}");
                        return ExitCode::from(1);
                    }
                }
            }
            let s = &res.snapshot;
            println!(
                "exported analysis {} v{} -> {} (replaced={})",
                s.name,
                s.version,
                res.dir.display(),
                res.replaced
            );
            println!(
                "  kind={} runs={} records={} bytes={} exported_unix={}",
                s.kind, s.runs, s.records, s.bytes, s.exported_unix
            );
            let win_rate = s.win_rate.map(|r| format!("{r:.2}")).unwrap_or_else(|| "-".to_string());
            println!(
                "  outcome: {}  win_rate={win_rate}",
                fmt_counts_or_dash(&s.outcome, "=")
            );
            println!(
                "  sources: {}  run_types: {}",
                fmt_counts_or_dash(&s.sources, "="),
                fmt_counts_or_dash(&s.run_types, "=")
            );
            println!("  splits: {}", fmt_counts_or_dash(&s.splits, "="));
            let ranges: Vec<String> = s
                .field_ranges
                .iter()
                .map(|(k, (lo, hi))| format!("{k}={lo:.4}..{hi:.4}"))
                .collect();
            println!("  field_ranges: {}", ranges.join(" "));
            ExitCode::SUCCESS
        }
        "list" => {
            let flags: Vec<String> = rest.to_vec();
            let allowed = ["--name", "--json"];
            let is_bool = |a: &str| a == "--json";
            let mut i = 0;
            while i < flags.len() {
                let a = flags[i].as_str();
                if a.starts_with("--") {
                    if !allowed.contains(&a) {
                        return fail(format!("unknown analysis list argument: {a}"));
                    }
                    i += if is_bool(a) { 1 } else { 2 };
                } else {
                    i += 1;
                }
            }
            let pos = positionals(&flags, &["--name"]);
            let Some(root) = pos.first() else {
                return fail("analysis list requires <store_dir>");
            };
            let name_filter = match parse_one(&flags, "--name") {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let mut snaps = list_analysis_exports(root);
            if let Some(n) = &name_filter {
                snaps.retain(|s| &s.name == n);
            }
            if flags.iter().any(|f| f == "--json") {
                match serde_json::to_string_pretty(&snaps) {
                    Ok(t) => {
                        println!("{t}");
                        return ExitCode::SUCCESS;
                    }
                    Err(err) => {
                        println!("JSON FAILED: {err}");
                        return ExitCode::from(1);
                    }
                }
            }
            if snaps.is_empty() {
                println!("no analysis snapshots in {root}");
                return ExitCode::SUCCESS;
            }
            for s in &snaps {
                let win_rate = s.win_rate.map(|r| format!("{r:.2}")).unwrap_or_else(|| "-".to_string());
                println!(
                    "{} v{}  kind={}  runs={}  records={}  bytes={}  exported_unix={}  outcome={}  win_rate={}  sources={}  splits={}  run_types={}",
                    s.name,
                    s.version,
                    s.kind,
                    s.runs,
                    s.records,
                    s.bytes,
                    s.exported_unix,
                    fmt_counts_or_dash(&s.outcome, "="),
                    win_rate,
                    fmt_counts_or_dash(&s.sources, "="),
                    fmt_counts_or_dash(&s.splits, "="),
                    fmt_counts_or_dash(&s.run_types, "="),
                );
            }
            ExitCode::SUCCESS
        }
        other => fail(format!("unknown analysis subcommand: {other}")),
    }
}

/// Entry point for `record`, `runs`, `dataset`, `stats`, `sweep`, `verify`, and `analysis` subcommands.
pub fn data_cmd(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("record") => cmd_record(args),
        Some("experiments") => cmd_experiments(args),
        Some("runs") => cmd_runs(args),
        Some("dataset") => cmd_dataset(args),
        Some("stats") => cmd_stats(args),
        Some("sweep") => cmd_sweep(args),
        Some("verify") => cmd_verify(args),
        Some("analysis") => cmd_analysis(args),
        _ => ExitCode::from(2),
    }
}
