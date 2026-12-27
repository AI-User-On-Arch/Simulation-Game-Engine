//! Data integrity verification for stored runs and dataset manifests.
//!
//! Checks are collected into a structured [`VerifyReport`] (every check result +
//! clear problems with paths/messages) so CLI and GUI can show exactly what failed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::dataset::{
    DATASET_FORMAT_VERSION, compute_stats, dataset_dir, load_dataset,
};
use crate::manifest::RunManifest;
use crate::record::Record;
use crate::recorder::{RunStore, fnv1a64, hex64};
use crate::script::ActionScriptEntry;

/// One named verification check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// One integrity problem (code + path + human message).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyProblem {
    pub code: String,
    pub path: String,
    pub message: String,
}

/// Structured verification report for a run or dataset version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    /// `"run"` or `"dataset"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    pub checks: Vec<VerifyCheck>,
    pub problems: Vec<VerifyProblem>,
    /// Expected sample count (manifest) when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<u64>,
    /// Records actually found in `data.jsonl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_hash: Option<String>,
}

impl VerifyReport {
    fn new(kind: &str) -> Self {
        Self {
            ok: true,
            kind: kind.to_string(),
            run_id: None,
            dataset: None,
            version: None,
            checks: Vec::new(),
            problems: Vec::new(),
            samples: None,
            records: None,
            data_hash: None,
        }
    }

    fn check(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        if !ok {
            self.ok = false;
        }
        self.checks.push(VerifyCheck {
            name: name.to_string(),
            ok,
            detail,
        });
    }

    fn problem(&mut self, code: &str, path: impl Into<String>, message: impl Into<String>) {
        self.ok = false;
        self.problems.push(VerifyProblem {
            code: code.to_string(),
            path: path.into(),
            message: message.into(),
        });
    }

    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

/// Verify a stored run: manifest sanity, data file presence, data hash, sample
/// count, record JSON/step sequence, initial/final state hashes.
/// Returns `Err` only if the manifest itself is missing/unreadable.
pub fn verify_run(root: impl AsRef<Path>, run_id: &str) -> Result<VerifyReport, DataError> {
    let store = RunStore::new(root.as_ref());
    let manifest = store.load_manifest(run_id)?;
    Ok(verify_run_manifest(root.as_ref(), &manifest))
}

/// Verify a run from its already-loaded manifest.
pub fn verify_run_manifest(root: &Path, manifest: &RunManifest) -> VerifyReport {
    let store = RunStore::new(root);
    let mut rep = VerifyReport::new("run");
    rep.run_id = Some(manifest.run_id.clone());
    rep.samples = Some(manifest.sample_count);

    // Manifest field sanity.
    let k = manifest.sample_every as u64;
    let mut sane = true;
    if manifest.sample_every == 0 {
        rep.problem(
            "manifest_sample_every",
            format!("runs/{}/manifest.toml: sample_every", manifest.run_id),
            "sample_every is 0; expected >= 1",
        );
        sane = false;
    } else {
        let expected_samples = manifest.steps / k + 1;
        if expected_samples != manifest.sample_count {
            rep.problem(
                "manifest_sample_count",
                format!("runs/{}/manifest.toml: sample_count", manifest.run_id),
                format!(
                    "sample_count {} does not match steps {} / sample_every {} + 1 = {}",
                    manifest.sample_count, manifest.steps, manifest.sample_every, expected_samples
                ),
            );
            sane = false;
        }
    }
    if !(manifest.fixed_dt.is_finite() && manifest.fixed_dt > 0.0) {
        rep.problem(
            "manifest_fixed_dt",
            format!("runs/{}/manifest.toml: fixed_dt", manifest.run_id),
            format!("fixed_dt {} is not a finite positive timestep", manifest.fixed_dt),
        );
        sane = false;
    }
    if manifest.data_file.is_empty() {
        rep.problem(
            "manifest_data_file",
            format!("runs/{}/manifest.toml: data_file", manifest.run_id),
            "data_file is empty",
        );
        sane = false;
    }
    rep.check("manifest", sane, if sane { "fields sane" } else { "manifest field problems" });

    // Data file read + hash.
    let data_path = store.run_dir(&manifest.run_id).join(&manifest.data_file);
    let data = match std::fs::read(&data_path) {
        Ok(d) => d,
        Err(e) => {
            rep.problem(
                "data_missing",
                data_path.display().to_string(),
                format!("cannot read data file: {e}"),
            );
            rep.check("data_hash", false, "data file unreadable");
            return rep;
        }
    };
    let actual_hash = hex64(fnv1a64(&data));
    rep.data_hash = Some(actual_hash.clone());
    let hash_ok = actual_hash == manifest.data_hash;
    rep.check(
        "data_hash",
        hash_ok,
        if hash_ok {
            format!("{actual_hash} matches manifest")
        } else {
            format!("manifest {}, actual {actual_hash}", manifest.data_hash)
        },
    );
    if !hash_ok {
        rep.problem(
            "data_hash",
            data_path.display().to_string(),
            format!(
                "data hash mismatch: manifest {}, actual {actual_hash}",
                manifest.data_hash
            ),
        );
    }

    // Decode + line-by-line checks.
    let text = match String::from_utf8(data) {
        Ok(t) => t,
        Err(e) => {
            rep.problem(
                "data_encoding",
                data_path.display().to_string(),
                format!("data file is not valid UTF-8: {e}"),
            );
            return rep;
        }
    };
    let mut records = 0u64;
    let mut parse_errors = 0usize;
    let mut step_errors = 0usize;
    let mut entity_errors = 0usize;
    let mut hashes_ok = true;
    let mut last_step = 0u64;
    let mut last_hash = String::new();
    let mut first_hash: Option<String> = None;
    let kk = manifest.sample_every.max(1) as u64;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let line_no = i + 1;
        let rec = match Record::from_json_line(line) {
            Ok(r) => r,
            Err(e) => {
                parse_errors += 1;
                if parse_errors <= 5 {
                    rep.problem(
                        "record_parse",
                        format!("{}:{line_no}", data_path.display()),
                        format!("invalid record JSON: {e}"),
                    );
                }
                continue;
            }
        };
        let idx = records;
        if rec.step != idx * kk {
            step_errors += 1;
            if step_errors <= 5 {
                rep.problem(
                    "record_step",
                    format!("{}:{line_no}", data_path.display()),
                    format!(
                        "record step {} at position {} (expected {})",
                        rec.step,
                        idx,
                        idx * kk
                    ),
                );
            }
        }
        if rec.entity_count != manifest.entity_count || rec.entities.len() != rec.entity_count {
            entity_errors += 1;
            if entity_errors <= 5 {
                rep.problem(
                    "record_entity_count",
                    format!("{}:{line_no}", data_path.display()),
                    format!(
                        "record entity_count {} (entities {}), manifest entity_count {}",
                        rec.entity_count,
                        rec.entities.len(),
                        manifest.entity_count
                    ),
                );
            }
        }
        if idx == 0 {
            first_hash = Some(rec.state_hash.clone());
            if rec.state_hash != manifest.initial_state_hash {
                hashes_ok = false;
                rep.problem(
                    "initial_state_hash",
                    format!("{}:{line_no}", data_path.display()),
                    format!(
                        "first record state_hash {}, manifest initial_state_hash {}",
                        rec.state_hash, manifest.initial_state_hash
                    ),
                );
            }
        }
        last_step = rec.step;
        last_hash = rec.state_hash;
        records += 1;
    }
    if parse_errors > 5 {
        rep.problem(
            "record_parse",
            data_path.display().to_string(),
            format!("{parse_errors} records failed to parse (first 5 shown)"),
        );
    }
    let count_ok = records == manifest.sample_count;
    rep.records = Some(records);
    rep.check(
        "sample_count",
        count_ok,
        format!("{records} records, manifest sample_count {}", manifest.sample_count),
    );
    if !count_ok {
        rep.problem(
            "sample_count",
            data_path.display().to_string(),
            format!(
                "record count mismatch: found {records} records, manifest sample_count {}",
                manifest.sample_count
            ),
        );
    }
    rep.check(
        "record_steps",
        step_errors == 0 && parse_errors == 0,
        format!("{} record step/parse problem(s)", step_errors + parse_errors),
    );
    rep.check(
        "record_entity_counts",
        entity_errors == 0,
        format!("{entity_errors} record(s) with mismatched entity_count"),
    );
    // Final state hash is directly checkable only when the last sampled step is `steps`.
    let final_note;
    if records > 0 && last_step == manifest.steps {
        let ok = last_hash == manifest.final_state_hash;
        if !ok {
            rep.problem(
                "final_state_hash",
                data_path.display().to_string(),
                format!(
                    "last record state_hash {}, manifest final_state_hash {}",
                    last_hash, manifest.final_state_hash
                ),
            );
        }
        rep.check(
            "final_state_hash",
            ok,
            if ok { "matches last record".to_string() } else { format!("{last_hash} != {}", manifest.final_state_hash) },
        );
        final_note = String::new();
    } else {
        rep.check(
            "final_state_hash",
            true,
            format!("not sampled (last sampled step {last_step} < steps {}); use --replay to verify", manifest.steps),
        );
        final_note = String::new();
    }
    if !hashes_ok {
        rep.check("initial_state_hash", false, "mismatch");
    } else if first_hash.is_some() {
        rep.check("initial_state_hash", true, "matches first record");
    }
    if !final_note.is_empty() {
        rep.problem("unreachable", "", final_note);
    }
    rep
}

/// Result of replaying a scenario (+ optional action script) to compare with a manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayReport {
    pub steps: u64,
    pub expected_final_hash: String,
    pub actual_final_hash: String,
    pub final_hash_matched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_action_script_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_action_script_hash: Option<String>,
    pub script_hash_matched: bool,
}

/// Re-run `scenario` (with `actions`) using the manifest's steps/sample_every and
/// compare the resulting final state hash + action script hash. Deterministic.
pub fn replay_run(
    manifest: &RunManifest,
    scenario: &engine_core::Scenario,
    actions: &[ActionScriptEntry],
) -> Result<ReplayReport, DataError> {
    let cfg = crate::recorder::RecorderConfig {
        steps: manifest.steps,
        sample_every: manifest.sample_every,
        source: manifest.source,
        tags: manifest.tags.clone(),
        notes: String::new(),
        scenario_path: String::new(),
        created_at: None,
        run_id: Some("replay".to_string()),
    };
    let (replayed, _, _) = crate::recorder::record_in_memory_with_actions(scenario, &cfg, actions)?;
    let final_hash_matched = replayed.final_state_hash == manifest.final_state_hash;
    let script_hash_matched =
        replayed.action_script_hash == manifest.action_script_hash;
    Ok(ReplayReport {
        steps: manifest.steps,
        expected_final_hash: manifest.final_state_hash.clone(),
        actual_final_hash: replayed.final_state_hash,
        final_hash_matched,
        expected_action_script_hash: manifest.action_script_hash.clone(),
        actual_action_script_hash: replayed.action_script_hash,
        script_hash_matched,
    })
}

/// Verify a stored dataset version: manifest sanity, slices, member runs (existence
/// + their own integrity), recomputed stats and lineage. Returns `Err` only if the
/// dataset manifest itself is missing/unreadable.
pub fn verify_dataset(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
) -> Result<VerifyReport, DataError> {
    let root = root.as_ref();
    let manifest = load_dataset(root, name, version)?;
    let mut rep = VerifyReport::new("dataset");
    rep.dataset = Some(manifest.name.clone());
    rep.version = Some(manifest.version);

    let manifest_ok = manifest.name == name
        && manifest.version == version
        && manifest.format_version == DATASET_FORMAT_VERSION
        && manifest.kind == manifest.kind;
    if manifest.version != version {
        rep.problem(
            "manifest_version",
            format!("datasets/{name}/v{version}/manifest.toml: version"),
            format!("manifest version {} != directory version {version}", manifest.version),
        );
    }
    if manifest.format_version != DATASET_FORMAT_VERSION {
        rep.problem(
            "manifest_format_version",
            format!("datasets/{name}/v{version}/manifest.toml: format_version"),
            format!(
                "format_version {} != supported {DATASET_FORMAT_VERSION}",
                manifest.format_version
            ),
        );
    }
    rep.check(
        "manifest",
        manifest_ok,
        format!("dataset '{}' v{} kind={}", manifest.name, manifest.version, manifest.kind.as_str()),
    );

    // Member/split structure checks.
    let member_ids: BTreeSet<String> = manifest.members.iter().map(|m| m.run_id.clone()).collect();
    let mut slice_problems = 0usize;
    let all_refs = || {
        manifest
            .members
            .iter()
            .flat_map(|m| std::iter::once(("members", m)))
            .chain(manifest.splits.train.iter().map(|m| ("splits.train", m)))
            .chain(manifest.splits.val.iter().map(|m| ("splits.val", m)))
            .chain(manifest.splits.test.iter().map(|m| ("splits.test", m)))
    };
    for (scope, mref) in all_refs() {
        if let (Some(a), Some(b)) = (mref.step_start, mref.step_end) {
            if a > b {
                slice_problems += 1;
                rep.problem(
                    "slice_invalid",
                    format!("{scope}.{}", mref.run_id),
                    format!("slice {a}..={b} has start > end"),
                );
            }
        }
        if scope.starts_with("splits.") && !member_ids.contains(&mref.run_id) {
            rep.problem(
                "split_not_member",
                format!("{scope}.{}", mref.run_id),
                format!(
                    "run '{}' is referenced in {scope} but not listed in members",
                    mref.run_id
                ),
            );
        }
    }
    rep.check(
        "structure",
        slice_problems == 0 && rep.problems.is_empty(),
        format!("{} member(s), slices checked", manifest.members.len()),
    );

    // Member runs exist + verify each referenced run.
    let store = RunStore::new(root);
    let run_ids = crate::dataset::all_member_run_ids(&manifest.members, &manifest.splits);
    let mut missing = 0usize;
    let mut run_problems = 0usize;
    for id in &run_ids {
        let m = match store.load_manifest(id) {
            Ok(m) => m,
            Err(_) => {
                missing += 1;
                rep.problem(
                    "missing_run",
                    format!("runs/{id}"),
                    format!(
                        "run '{id}' referenced by dataset '{}' v{} does not exist in the store",
                        manifest.name, manifest.version
                    ),
                );
                continue;
            }
        };
        // Slice start bound must fall within the run.
        for (scope, mref) in all_refs() {
            if &mref.run_id == id {
                if let Some(start) = mref.step_start {
                    if start > m.steps {
                        rep.problem(
                            "slice_start",
                            format!("{scope}.{id}"),
                            format!("slice start {start} is beyond run steps {}", m.steps),
                        );
                    }
                }
            }
        }
        let sub = verify_run_manifest(root, &m);
        for p in &sub.problems {
            run_problems += 1;
            rep.problem(
                &format!("run:{}", p.code),
                format!("runs/{id}: {}", p.path),
                format!("run '{id}': {}", p.message),
            );
        }
    }
    rep.check(
        "member_runs",
        missing == 0 && run_problems == 0,
        format!(
            "{} run(s) checked, {missing} missing, {run_problems} run problem(s)",
            run_ids.len()
        ),
    );

    // Stats + lineage consistency.
    match compute_stats(root, &manifest.members, &manifest.splits) {
        Err(e) => {
            rep.problem(
                "stats",
                format!("datasets/{name}/v{version}/manifest.toml: stats"),
                format!("cannot recompute stats: {e}"),
            );
            rep.check("stats", false, "recompute failed");
        }
        Ok((stats, lineage)) => {
            let mut diffs: Vec<(&str, String, String)> = Vec::new();
            if manifest.stats.run_count != stats.run_count {
                diffs.push(("stats.run_count", manifest.stats.run_count.to_string(), stats.run_count.to_string()));
            }
            if manifest.stats.record_count != stats.record_count {
                diffs.push(("stats.record_count", manifest.stats.record_count.to_string(), stats.record_count.to_string()));
            }
            if manifest.stats.entity_count_at_start != stats.entity_count_at_start {
                diffs.push(("stats.entity_count_at_start", manifest.stats.entity_count_at_start.to_string(), stats.entity_count_at_start.to_string()));
            }
            if manifest.stats.split_record_counts != stats.split_record_counts {
                diffs.push(("stats.split_record_counts", format!("{:?}", manifest.stats.split_record_counts), format!("{:?}", stats.split_record_counts)));
            }
            if manifest.lineage.run_ids != lineage.run_ids {
                diffs.push(("lineage.run_ids", format!("{:?}", manifest.lineage.run_ids), format!("{:?}", lineage.run_ids)));
            }
            if manifest.lineage.scenario_hashes != lineage.scenario_hashes {
                diffs.push(("lineage.scenario_hashes", format!("{:?}", manifest.lineage.scenario_hashes), format!("{:?}", lineage.scenario_hashes)));
            }
            if manifest.lineage.final_state_hashes != lineage.final_state_hashes {
                diffs.push(("lineage.final_state_hashes", format!("{:?}", manifest.lineage.final_state_hashes), format!("{:?}", lineage.final_state_hashes)));
            }
            for (field, got, expected) in &diffs {
                rep.problem(
                    if field.starts_with("lineage") { "lineage_mismatch" } else { "stats_mismatch" },
                    format!("datasets/{name}/v{version}/manifest.toml: {field}"),
                    format!("manifest {got}, recomputed {expected}"),
                );
            }
            rep.samples = Some(stats.record_count);
            rep.records = Some(stats.record_count);
            rep.check(
                "stats_lineage",
                diffs.is_empty(),
                if diffs.is_empty() {
                    format!("{} record(s), {} run(s) consistent", stats.record_count, stats.run_count)
                } else {
                    format!("{} mismatch(es)", diffs.len())
                },
            );
        }
    }
    let _ = dataset_dir(root, name, version);
    Ok(rep)
}

/// Store-wide verification report (`verify --all`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoreVerifyReport {
    pub ok: bool,
    pub run_count: usize,
    pub run_ok: usize,
    pub run_failed: usize,
    pub dataset_count: usize,
    pub dataset_ok: usize,
    pub dataset_failed: usize,
    /// ok_count = run_ok + dataset_ok; failed_count = run_failed + dataset_failed.
    pub ok_count: usize,
    pub failed_count: usize,
    /// Total individual problems across all failed items.
    pub problem_count: usize,
    pub runs: Vec<VerifyReport>,
    pub datasets: Vec<VerifyReport>,
}

impl StoreVerifyReport {
    fn finish(&mut self) {
        self.run_count = self.runs.len();
        self.run_ok = self.runs.iter().filter(|r| r.ok).count();
        self.run_failed = self.run_count - self.run_ok;
        self.dataset_count = self.datasets.len();
        self.dataset_ok = self.datasets.iter().filter(|r| r.ok).count();
        self.dataset_failed = self.dataset_count - self.dataset_ok;
        self.ok_count = self.run_ok + self.dataset_ok;
        self.failed_count = self.run_failed + self.dataset_failed;
        self.problem_count = self
            .runs
            .iter()
            .chain(self.datasets.iter())
            .map(|r| r.problems.len())
            .sum();
        self.ok = self.failed_count == 0;
    }

    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

fn failed_report(kind: &str, run_id: Option<String>, dataset: Option<String>, version: Option<u32>, path: String, message: String) -> VerifyReport {
    let mut rep = VerifyReport::new(kind);
    rep.run_id = run_id;
    rep.dataset = dataset;
    rep.version = version;
    rep.problem("manifest", path, message);
    rep
}

/// Verify every run under `<root>/runs/` and every dataset version under
/// `<root>/datasets/` (read-only). Malformed/missing manifests are reported as
/// failed items instead of aborting the scan.
pub fn verify_store(root: impl AsRef<Path>) -> Result<StoreVerifyReport, DataError> {
    let root = root.as_ref();
    let store = RunStore::new(root);
    let mut runs = Vec::new();
    let runs_dir = root.join("runs");
    if runs_dir.exists() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&runs_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        entries.sort();
        for dir in entries {
            let run_id = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            match store.load_manifest(&run_id) {
                Ok(manifest) => runs.push(verify_run_manifest(root, &manifest)),
                Err(err) => runs.push(failed_report(
                    "run",
                    Some(run_id.clone()),
                    None,
                    None,
                    dir.join(crate::recorder::MANIFEST_FILE).display().to_string(),
                    err.message,
                )),
            }
        }
    }
    let mut datasets = Vec::new();
    let datasets_dir = root.join("datasets");
    if datasets_dir.exists() {
        let mut names: Vec<(String, PathBuf)> = std::fs::read_dir(&datasets_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .filter_map(|p| p.file_name().map(|n| (n.to_string_lossy().to_string(), p.clone())))
            .collect();
        names.sort();
        for (name, name_dir) in names {
            let mut version_dirs: Vec<(u32, PathBuf)> = std::fs::read_dir(&name_dir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .filter_map(|p| {
                    let fname = p.file_name()?.to_string_lossy().to_string();
                    let n = fname.strip_prefix('v')?.parse::<u32>().ok()?;
                    Some((n, p))
                })
                .collect();
            version_dirs.sort_by_key(|(v, _)| *v);
            for (version, vdir) in version_dirs {
                let manifest_path = vdir.join(crate::dataset::DATASET_MANIFEST_FILE);
                if !manifest_path.is_file() {
                    datasets.push(failed_report(
                        "dataset",
                        None,
                        Some(name.clone()),
                        Some(version),
                        manifest_path.display().to_string(),
                        "dataset version directory has no manifest.toml".to_string(),
                    ));
                    continue;
                }
                match verify_dataset(root, &name, version) {
                    Ok(rep) => datasets.push(rep),
                    Err(err) => datasets.push(failed_report(
                        "dataset",
                        None,
                        Some(name.clone()),
                        Some(version),
                        manifest_path.display().to_string(),
                        err.message,
                    )),
                }
            }
        }
    }
    let mut report = StoreVerifyReport {
        ok: true,
        run_count: 0,
        run_ok: 0,
        run_failed: 0,
        dataset_count: 0,
        dataset_ok: 0,
        dataset_failed: 0,
        ok_count: 0,
        failed_count: 0,
        problem_count: 0,
        runs,
        datasets,
    };
    report.finish();
    Ok(report)
}
