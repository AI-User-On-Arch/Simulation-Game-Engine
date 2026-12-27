//! Dataset manifests (versioned, curated sets of runs/slices) and exports.
//!
//! Stored at `<root>/datasets/<name>/v<N>/manifest.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::manifest::{RunManifest, RunSource};
use crate::record::{RECORD_SCHEMA, Record};
use crate::recorder::{RunStore, fnv1a64, hex64};

pub const DATASET_FORMAT_VERSION: u32 = 1;
pub const DATASET_MANIFEST_FILE: &str = "manifest.toml";

/// Training purpose of a dataset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetKind {
    RlTransitions,
    Demonstrations,
    SupervisedPairs,
    Evaluation,
    Other,
}

impl DatasetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DatasetKind::RlTransitions => "rl_transitions",
            DatasetKind::Demonstrations => "demonstrations",
            DatasetKind::SupervisedPairs => "supervised_pairs",
            DatasetKind::Evaluation => "evaluation",
            DatasetKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "rl_transitions" | "rl-transitions" | "rl" => DatasetKind::RlTransitions,
            "demonstrations" | "demos" => DatasetKind::Demonstrations,
            "supervised_pairs" | "supervised-pairs" | "supervised" => DatasetKind::SupervisedPairs,
            "evaluation" | "eval" => DatasetKind::Evaluation,
            "other" => DatasetKind::Other,
            _ => return None,
        })
    }
}

/// Reference to a run, optionally sliced to an inclusive step range.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberRef {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_end: Option<u64>,
}

impl MemberRef {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            step_start: None,
            step_end: None,
        }
    }

    pub fn slice(run_id: impl Into<String>, step_start: u64, step_end: u64) -> Self {
        Self {
            run_id: run_id.into(),
            step_start: Some(step_start),
            step_end: Some(step_end),
        }
    }

    pub fn contains(&self, step: u64) -> bool {
        self.step_start.is_none_or(|s| step >= s) && self.step_end.is_none_or(|e| step <= e)
    }
}

/// Train/val/test splits; each is a list of member references (by run, not random rows).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Splits {
    #[serde(default)]
    pub train: Vec<MemberRef>,
    #[serde(default)]
    pub val: Vec<MemberRef>,
    #[serde(default)]
    pub test: Vec<MemberRef>,
}

/// Computed statistics for a dataset snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetStats {
    pub run_count: usize,
    pub record_count: u64,
    /// Sum of each member run's initial `entity_count` (total entity instances
    /// across all referenced runs, NOT a per-run count; per-run counts are in
    /// `DatasetCoverage::entity_count_min/max`). Kept as the historical field
    /// name for manifest/API compatibility.
    pub entity_count_at_start: u64,
    /// Record count selected per split ("train"/"val"/"test").
    #[serde(default)]
    pub split_record_counts: BTreeMap<String, u64>,
}

/// Provenance links back to runs and scenarios.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetLineage {
    pub run_ids: Vec<String>,
    pub scenario_hashes: Vec<String>,
    pub final_state_hashes: Vec<String>,
}

/// Dataset manifest (`<root>/datasets/<name>/v<N>/manifest.toml`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetManifest {
    pub format_version: u32,
    pub name: String,
    pub version: u32,
    pub kind: DatasetKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub members: Vec<MemberRef>,
    pub splits: Splits,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    pub stats: DatasetStats,
    pub lineage: DatasetLineage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub record_schema: String,
}

impl DatasetManifest {
    pub fn to_toml_string(&self) -> Result<String, DataError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn from_toml_str(source: &str) -> Result<Self, DataError> {
        Ok(toml::from_str(source)?)
    }
}

fn validate_name(name: &str) -> Result<(), DataError> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.contains("..");
    if ok {
        Ok(())
    } else {
        Err(DataError::new(format!(
            "invalid dataset name '{name}'; expected ASCII letters, digits, '-', '_', '.'"
        )))
    }
}

pub fn dataset_dir(root: impl AsRef<Path>, name: &str, version: u32) -> PathBuf {
    root.as_ref().join("datasets").join(name).join(format!("v{version}"))
}

pub fn dataset_manifest_path(root: impl AsRef<Path>, name: &str, version: u32) -> PathBuf {
    dataset_dir(root, name, version).join(DATASET_MANIFEST_FILE)
}

/// One selected record with its split and source run.
#[derive(Clone, Debug)]
pub struct SelectedRecord {
    pub split: String,
    pub run_id: String,
    pub record: Record,
}

fn split_refs(splits: &Splits) -> [(&'static str, &Vec<MemberRef>); 3] {
    [
        ("train", &splits.train),
        ("val", &splits.val),
        ("test", &splits.test),
    ]
}

/// Resolve a manifest's splits/members into selected records (deduplicated by
/// `(run_id, step)`, first split wins; empty splits fall back to `members` as train).
pub fn select_records(
    root: impl AsRef<Path>,
    manifest: &DatasetManifest,
) -> Result<Vec<SelectedRecord>, DataError> {
    let store = RunStore::new(root.as_ref());
    let mut out = Vec::new();
    let mut seen: BTreeSet<(String, u64)> = BTreeSet::new();
    let mut cache: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let splits_empty = manifest.splits.train.is_empty()
        && manifest.splits.val.is_empty()
        && manifest.splits.test.is_empty();
    let mut groups: Vec<(&str, &Vec<MemberRef>)> = split_refs(&manifest.splits).to_vec();
    if splits_empty {
        groups = vec![("train", &manifest.members)];
    }
    for (split, refs) in groups {
        for mref in refs {
            if !cache.contains_key(&mref.run_id) {
                let loaded = store.load_run(&mref.run_id)?;
                cache.insert(mref.run_id.clone(), loaded.records);
            }
            for rec in &cache[&mref.run_id] {
                if !mref.contains(rec.step) {
                    continue;
                }
                if seen.insert((mref.run_id.clone(), rec.step)) {
                    out.push(SelectedRecord {
                        split: split.to_string(),
                        run_id: mref.run_id.clone(),
                        record: rec.clone(),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Exact byte length of the JSONL rows `dataset export` writes for `selected`
/// (each selected record is one `ExportRecordOut` line + newline).
pub(crate) fn selected_jsonl_bytes(selected: &[SelectedRecord]) -> Result<u64, DataError> {
    let mut total = 0u64;
    let mut line: Vec<u8> = Vec::new();
    for sel in selected {
        line.clear();
        serde_json::to_writer(
            &mut line,
            &ExportRecordOut {
                split: &sel.split,
                run_id: &sel.run_id,
                record: &sel.record,
            },
        )?;
        line.push(b'\n');
        total += line.len() as u64;
    }
    Ok(total)
}

/// Steps sampled by a run (recorder contract: 0, sample_every, 2*sample_every, ... <= steps).
fn sampled_steps(mref: &MemberRef, manifest: &RunManifest) -> Vec<u64> {
    let k = manifest.sample_every.max(1) as u64;
    let lo = mref.step_start.unwrap_or(0);
    let hi = mref.step_end.unwrap_or(u64::MAX).min(manifest.steps);
    if lo > hi {
        return Vec::new();
    }
    let first = if lo == 0 { 0 } else { lo.saturating_add(k - 1) / k };
    let last = hi / k;
    if last < first {
        return Vec::new();
    }
    (first..=last).map(|m| m * k).collect()
}

fn split_groups<'a>(members: &'a [MemberRef], splits: &'a Splits) -> Vec<(&'static str, &'a [MemberRef])> {
    if splits.train.is_empty() && splits.val.is_empty() && splits.test.is_empty() {
        vec![("train", members)]
    } else {
        vec![
            ("train", &splits.train),
            ("val", &splits.val),
            ("test", &splits.test),
        ]
    }
}

pub(crate) fn all_member_run_ids(members: &[MemberRef], splits: &Splits) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for m in members {
        ids.insert(m.run_id.clone());
    }
    for (_, refs) in split_refs(splits) {
        for m in refs {
            ids.insert(m.run_id.clone());
        }
    }
    ids
}

pub(crate) fn compute_stats(
    root: &Path,
    members: &[MemberRef],
    splits: &Splits,
) -> Result<(DatasetStats, DatasetLineage), DataError> {
    let store = RunStore::new(root);
    let run_ids = all_member_run_ids(members, splits);
    let mut manifests: BTreeMap<String, RunManifest> = BTreeMap::new();
    let mut scenario_hashes = BTreeSet::new();
    let mut final_hashes = BTreeSet::new();
    let mut entity_total = 0u64;
    for id in &run_ids {
        let manifest = store.load_manifest(id)?;
        // Same integrity guarantee as a full load: tampered data.jsonl is rejected.
        store.verify_run_data(&manifest)?;
        scenario_hashes.insert(manifest.scenario_hash.clone());
        final_hashes.insert(manifest.final_state_hash.clone());
        entity_total += manifest.entity_count as u64;
        manifests.insert(id.clone(), manifest);
    }

    // Record counts follow the member/slice selection and first-split-wins dedupe
    // of `select_records`, computed from manifest sampling metadata (no JSON parse).
    let mut seen: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    let mut split_counts = BTreeMap::new();
    let mut record_count = 0u64;
    for (split, refs) in split_groups(members, splits) {
        let mut n = 0u64;
        for mref in refs {
            let manifest = &manifests[&mref.run_id];
            let set = seen.entry(mref.run_id.clone()).or_default();
            for step in sampled_steps(mref, manifest) {
                if set.insert(step) {
                    n += 1;
                }
            }
        }
        record_count += n;
        if n > 0 || split == "train" {
            split_counts.insert(split.to_string(), n);
        }
    }
    let stats = DatasetStats {
        run_count: run_ids.len(),
        record_count,
        entity_count_at_start: entity_total,
        split_record_counts: split_counts,
    };
    let lineage = DatasetLineage {
        run_ids: run_ids.into_iter().collect(),
        scenario_hashes: scenario_hashes.into_iter().collect(),
        final_state_hashes: final_hashes.into_iter().collect(),
    };
    Ok((stats, lineage))
}

/// Save a dataset manifest to `<root>/datasets/<name>/v<version>/manifest.toml`.
pub fn save_dataset(root: impl AsRef<Path>, manifest: &DatasetManifest) -> Result<PathBuf, DataError> {
    validate_name(&manifest.name)?;
    let path = dataset_manifest_path(root, &manifest.name, manifest.version);
    let dir = path.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&path, manifest.to_toml_string()?)?;
    Ok(path)
}

/// Load a dataset manifest by name + version.
pub fn load_dataset(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
) -> Result<DatasetManifest, DataError> {
    validate_name(name)?;
    let path = dataset_manifest_path(root, name, version);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| DataError::new(format!("{}: {e}", path.display())))?;
    DatasetManifest::from_toml_str(&text)
        .map_err(|e| DataError::new(format!("{}: {e}", path.display())))
}

/// List datasets under `<root>/datasets`: sorted `(name, sorted versions)`.
pub fn list_datasets(root: impl AsRef<Path>) -> Result<Vec<(String, Vec<u32>)>, DataError> {
    let dir = root.as_ref().join("datasets");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let mut versions = Vec::new();
        for v in std::fs::read_dir(entry.path())? {
            let v = v?;
            if !v.path().is_dir() {
                continue;
            }
            let fname = v.file_name().to_string_lossy().to_string();
            if let Some(rest) = fname.strip_prefix('v') {
                if let Ok(n) = rest.parse::<u32>() {
                    if v.path().join(DATASET_MANIFEST_FILE).is_file() {
                        versions.push(n);
                    }
                }
            }
        }
        versions.sort_unstable();
        if !versions.is_empty() {
            out.push((name, versions));
        }
    }
    out.sort();
    Ok(out)
}

/// Highest existing version for a dataset name (`0` if none).
pub fn latest_version(root: impl AsRef<Path>, name: &str) -> Result<u32, DataError> {
    let found = list_datasets(root)?;
    Ok(found
        .into_iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, vs)| vs.into_iter().max())
        .unwrap_or(0))
}

/// Create the next version of a dataset from existing runs (all members in `train`).
pub fn create_dataset(
    root: impl AsRef<Path>,
    name: &str,
    kind: DatasetKind,
    run_ids: &[String],
    tags: &[String],
    notes: &str,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    validate_name(name)?;
    if run_ids.is_empty() {
        return Err(DataError::new("dataset needs at least one --from-run"));
    }
    let members: Vec<MemberRef> = run_ids.iter().map(MemberRef::new).collect();
    let splits = Splits {
        train: members.clone(),
        val: Vec::new(),
        test: Vec::new(),
    };
    let (stats, lineage) = compute_stats(root, &members, &splits)?;
    let version = latest_version(root, name)? + 1;
    let mut tags: Vec<String> = tags.to_vec();
    tags.sort();
    tags.dedup();
    let manifest = DatasetManifest {
        format_version: DATASET_FORMAT_VERSION,
        name: name.to_string(),
        version,
        kind,
        description: String::new(),
        members,
        splits,
        tags,
        notes: notes.to_string(),
        stats,
        lineage,
        created_at: None,
        record_schema: RECORD_SCHEMA.to_string(),
    };
    save_dataset(root, &manifest)?;
    Ok(manifest)
}

/// Summary of a dataset export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub run_count: usize,
    pub record_count: u64,
    /// Lines written excluding the CSV header (JSONL lines == records).
    pub line_count: u64,
    pub bytes: u64,
    pub content_hash: String,
}

/// Optional filter applied on top of a dataset's member/slice selection.
/// All set criteria are ANDed; game filters match on run manifest game metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportFilter {
    /// Game vs simulation run category.
    pub run_type: Option<crate::manifest::RunType>,
    /// Keep only records assigned to this split (`train`|`val`|`test`).
    pub split: Option<String>,
    /// Keep only records from this run id.
    pub run_id: Option<String>,
    /// Keep only runs whose manifest source matches (experiment/sweep/policy/...).
    pub source: Option<RunSource>,
    /// Keep only runs whose manifest tags contain all of these (`k=v`).
    pub tags: Vec<String>,
    /// Keep only runs whose `scenario_path` contains this substring.
    pub scenario_substr: Option<String>,
    /// Keep only runs with this manifest seed.
    pub seed: Option<u64>,
    /// Keep only runs whose game status matches (`Won`|`Lost`|`Running`, case-insensitive).
    pub game_status: Option<String>,
    /// Keep only runs whose game metadata has `objective == true`.
    pub objective_only: bool,
    /// Keep only runs whose game ticks are `>= min_ticks`.
    pub min_ticks: Option<u64>,
    /// Keep only runs whose game ticks are `<= max_ticks`.
    pub max_ticks: Option<u64>,
    /// Keep only records with `step >= start_step` (inclusive).
    pub start_step: Option<u64>,
    /// Keep only records with `step <= end_step` (inclusive).
    pub end_step: Option<u64>,
}

impl ExportFilter {
    pub fn has_game_filters(&self) -> bool {
        self.game_status.is_some()
            || self.objective_only
            || self.min_ticks.is_some()
            || self.max_ticks.is_some()
    }

    /// True if any run-metadata or game filter is active (excludes split/run).
    pub fn has_manifest_filters(&self) -> bool {
        self.run_type.is_some()
            || self.source.is_some()
            || !self.tags.is_empty()
            || self.scenario_substr.is_some()
            || self.seed.is_some()
            || self.has_game_filters()
    }

    /// True when a record step-range filter is active.
    pub fn has_step_range(&self) -> bool {
        self.start_step.is_some() || self.end_step.is_some()
    }

    /// True if `step` is inside the inclusive `start_step..=end_step` range.
    pub fn step_in_range(&self, step: u64) -> bool {
        self.start_step.is_none_or(|s| step >= s)
            && self.end_step.is_none_or(|e| step <= e)
    }

    /// True if no filter criterion at all is set (default export).
    pub fn is_default(&self) -> bool {
        self.split.is_none()
            && self.run_id.is_none()
            && !self.has_manifest_filters()
            && !self.has_step_range()
    }

    /// True if `manifest` passes both the run-metadata and game filters.
    pub fn matches_manifest(&self, manifest: &RunManifest) -> bool {
        self.run_type.is_none_or(|t| manifest.run_type == t)
            && self.source.is_none_or(|s| manifest.source == s)
            && self.tags.iter().all(|t| manifest.tags.iter().any(|mt| mt == t))
            && self
                .scenario_substr
                .as_deref()
                .is_none_or(|sub| manifest.scenario_path.contains(sub))
            && self.seed.is_none_or(|seed| manifest.seed == seed)
            && self.matches_game(manifest)
    }

    /// True if `manifest`'s game metadata passes the game filters.
    pub fn matches_game(&self, manifest: &RunManifest) -> bool {
        let g = manifest.game.as_ref();
        self.game_status
            .as_deref()
            .is_none_or(|st| g.is_some_and(|gm| gm.status.eq_ignore_ascii_case(st)))
            && (!self.objective_only || g.is_some_and(|gm| gm.objective))
            && self.min_ticks.is_none_or(|lo| g.is_some_and(|gm| gm.ticks >= lo))
            && self.max_ticks.is_none_or(|hi| g.is_some_and(|gm| gm.ticks <= hi))
    }

    /// True when only a split filter is active (used for clearer empty-split errors).
    pub fn is_only_split(&self) -> bool {
        self.split.is_some()
            && self.run_id.is_none()
            && !self.has_manifest_filters()
            && !self.has_step_range()
    }

    /// Human-readable description of active run-metadata/game filters.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.run_type {
            parts.push(format!("type={}", v.as_str()));
        }
        if let Some(v) = self.source {
            parts.push(format!("source={}", v.as_str()));
        }
        if !self.tags.is_empty() {
            parts.push(format!("tags={}", self.tags.join(",")));
        }
        if let Some(v) = &self.scenario_substr {
            parts.push(format!("scenario~{v}"));
        }
        if let Some(v) = self.seed {
            parts.push(format!("seed={v}"));
        }
        if let Some(v) = &self.game_status {
            parts.push(format!("game_status={}", v.to_ascii_lowercase()));
        }
        if self.objective_only {
            parts.push("objective_only".to_string());
        }
        if let Some(v) = self.min_ticks {
            parts.push(format!("min_ticks={v}"));
        }
        if let Some(v) = self.max_ticks {
            parts.push(format!("max_ticks={v}"));
        }
        if let Some(v) = self.start_step {
            parts.push(format!("start_step={v}"));
        }
        if let Some(v) = self.end_step {
            parts.push(format!("end_step={v}"));
        }
        parts.join(" ")
    }
}

fn validate_game_status(status: &str) -> Result<(), DataError> {
    match status.to_ascii_lowercase().as_str() {
        "won" | "lost" | "running" => Ok(()),
        _ => Err(DataError::new(format!(
            "unknown game status '{status}'; expected one of: won, lost, running"
        ))),
    }
}

/// Export selected records as JSONL (one line per record) or CSV (by `.csv` extension).
/// JSONL lines are the record JSON fields plus `run_id` and `split`.
pub fn export_dataset(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
    out_path: impl AsRef<Path>,
) -> Result<ExportSummary, DataError> {
    export_dataset_filtered(root, name, version, &ExportFilter::default(), out_path)
}

/// Like [`export_dataset`] but restricted by [`ExportFilter`] (`--split`, `--run`).
/// Splits are applied after member/slice selection of the manifest. Errors if the
/// split is unknown or the filter selects zero records.
pub fn export_dataset_filtered(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
    filter: &ExportFilter,
    out_path: impl AsRef<Path>,
) -> Result<ExportSummary, DataError> {
    let root = root.as_ref();
    let manifest = load_dataset(root, name, version)?;
    if let Some(split) = &filter.split {
        check_split(split)?;
    }
    if let Some(st) = &filter.game_status {
        validate_game_status(st)?;
    }
    if let (Some(a), Some(b)) = (filter.start_step, filter.end_step) {
        if a > b {
            return Err(DataError::new(format!(
                "invalid step range: start_step {a} > end_step {b}"
            )));
        }
    }
    let out_path = out_path.as_ref();
    let is_csv = out_path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    if !is_csv {
        return export_jsonl_streaming(root, &manifest, filter, out_path);
    }
    let all = select_records(root, &manifest)?;
    let mut game_cache: BTreeMap<String, bool> = BTreeMap::new();
    let mut selected: Vec<SelectedRecord> = Vec::new();
    for sel in all {
        if filter.split.as_deref().is_some_and(|sp| sel.split != sp) {
            continue;
        }
        if filter.run_id.as_deref().is_some_and(|r| sel.run_id != r) {
            continue;
        }
        if !filter.step_in_range(sel.record.step) {
            continue;
        }
        if filter.has_manifest_filters() {
            let ok = match game_cache.get(&sel.run_id) {
                Some(v) => *v,
                None => {
                    let ok = RunStore::new(root)
                        .load_manifest(&sel.run_id)
                        .map(|m| filter.matches_manifest(&m))
                        .unwrap_or(false);
                    game_cache.insert(sel.run_id.clone(), ok);
                    ok
                }
            };
            if !ok {
                continue;
            }
        }
        selected.push(sel);
    }
    if selected.is_empty() {
        return Err(empty_filter_error(&manifest, filter));
    }
    let (text, line_count) = render_csv(&selected);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out_path, text.as_bytes())?;
    let mut runs: BTreeSet<&str> = BTreeSet::new();
    for r in &selected {
        runs.insert(&r.run_id);
    }
    Ok(ExportSummary {
        path: out_path.to_path_buf(),
        run_count: runs.len(),
        record_count: selected.len() as u64,
        line_count,
        bytes: text.len() as u64,
        content_hash: hex64(fnv1a64(text.as_bytes())),
    })
}

fn empty_filter_error(manifest: &DatasetManifest, filter: &ExportFilter) -> DataError {
    let mut parts = Vec::new();
    if let Some(s) = &filter.split {
        parts.push(format!("split={s}"));
    }
    if let Some(r) = &filter.run_id {
        parts.push(format!("run={r}"));
    }
    let game_desc = filter.describe();
    if !game_desc.is_empty() {
        parts.push(game_desc);
    }
    DataError::new(format!(
        "no records match {} in dataset '{}' v{}{}",
        if parts.is_empty() { "selection".to_string() } else { parts.join(" ") },
        manifest.name,
        manifest.version,
        if filter.split.is_some() && filter.is_only_split() { " (that split has no records)" } else { "" }
    ))
}

const CSV_HEADER: &str = "run_id,split,step,sim_tick,time,state_hash,mean_speed,max_speed,entity_count,id,px,py,pz,vx,vy,vz,size,speed,events_count";

fn render_csv(selected: &[SelectedRecord]) -> (String, u64) {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    let mut rows = 0u64;
    for sel in selected {
        let r = &sel.record;
        if r.entities.is_empty() {
            continue;
        }
        for e in &r.entities {
            out.push_str(&format!(
                "{},{},{},{},{:.6},{},{:.6},{:.6},{},{},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{}\n",
                sel.run_id, sel.split, r.step, r.sim_tick, r.time, r.state_hash,
                r.mean_speed, r.max_speed, r.entity_count,
                e.id, e.px, e.py, e.pz, e.vx, e.vy, e.vz, e.size, e.speed,
                r.events.len()
            ));
            rows += 1;
        }
    }
    (out, rows)
}

// --- Versioned editing (each operation writes vN+1, old versions stay intact) ---

/// Load the newest version of a named dataset.
pub fn load_latest_dataset(root: impl AsRef<Path>, name: &str) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    validate_name(name)?;
    let v = latest_version(root, name)?;
    if v == 0 {
        return Err(DataError::new(format!(
            "unknown dataset '{name}': no versions in {}",
            root.join("datasets").display()
        )));
    }
    load_dataset(root, name, v)
}

fn split_names() -> [&'static str; 3] {
    ["train", "val", "test"]
}

fn check_split(split: &str) -> Result<(), DataError> {
    if split_names().contains(&split) {
        Ok(())
    } else {
        Err(DataError::new(format!(
            "unknown split '{split}'; expected one of: train, val, test"
        )))
    }
}

fn split_mut<'a>(splits: &'a mut Splits, name: &str) -> Result<&'a mut Vec<MemberRef>, DataError> {
    check_split(name)?;
    Ok(match name {
        "train" => &mut splits.train,
        "val" => &mut splits.val,
        _ => &mut splits.test,
    })
}

fn split_ref<'a>(splits: &'a Splits, name: &str) -> &'a Vec<MemberRef> {
    match name {
        "train" => &splits.train,
        "val" => &splits.val,
        _ => &splits.test,
    }
}

/// Recompute stats/lineage, bump the version, and save as a new version directory.
fn commit_next_version(root: &Path, mut manifest: DatasetManifest) -> Result<DatasetManifest, DataError> {
    let (stats, lineage) = compute_stats(root, &manifest.members, &manifest.splits)?;
    manifest.stats = stats;
    manifest.lineage = lineage;
    manifest.format_version = DATASET_FORMAT_VERSION;
    manifest.version = latest_version(root, &manifest.name)? + 1;
    save_dataset(root, &manifest)?;
    Ok(manifest)
}

fn require_run(root: &Path, run_id: &str) -> Result<(), DataError> {
    if !RunStore::new(root)
        .run_dir(run_id)
        .join(crate::recorder::MANIFEST_FILE)
        .is_file()
    {
        return Err(DataError::new(format!(
            "unknown run '{run_id}': no run manifest in {}",
            root.join("runs").join(run_id).display()
        )));
    }
    Ok(())
}

/// Add one or more runs to a dataset as a single new version (vN+1). Each run
/// is appended to `members` and to `split` (default `"train"`); optional
/// inclusive step slice restricts which recorded steps each member contributes.
/// All runs are validated first; duplicates (already members or repeated in
/// `run_ids`) are rejected.
pub fn add_runs_to_dataset(
    root: impl AsRef<Path>,
    name: &str,
    run_ids: &[String],
    split: &str,
    slice: Option<(u64, u64)>,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    check_split(split)?;
    if run_ids.is_empty() {
        return Err(DataError::new("add_runs_to_dataset: no run ids given"));
    }
    if let Some((a, b)) = slice {
        if a > b {
            return Err(DataError::new(format!(
                "invalid slice {a}..={b}; expected start <= end"
            )));
        }
    }
    let mut manifest = load_latest_dataset(root, name)?;
    for run_id in run_ids {
        require_run(root, run_id)?;
        if manifest.members.iter().any(|m| &m.run_id == run_id)
            || split_ref(&manifest.splits, split).iter().any(|m| &m.run_id == run_id)
        {
            return Err(DataError::new(format!(
                "run '{run_id}' is already in dataset '{name}' v{}; use split/slice to modify it",
                manifest.version
            )));
        }
        if run_ids.iter().filter(|r| *r == run_id).count() > 1 {
            return Err(DataError::new(format!(
                "run '{run_id}' is listed more than once"
            )));
        }
    }
    for run_id in run_ids {
        let mref = match slice {
            Some((a, b)) => MemberRef::slice(run_id.clone(), a, b),
            None => MemberRef::new(run_id.clone()),
        };
        manifest.members.push(mref.clone());
        split_mut(&mut manifest.splits, split)?.push(mref);
    }
    commit_next_version(root, manifest)
}

/// Add a run to a dataset as a new version (vN+1). The run is added to `members`
/// and to `split` (default `"train"`). Optional inclusive step slice restricts
/// which recorded steps the member contributes.
pub fn add_run_to_dataset(
    root: impl AsRef<Path>,
    name: &str,
    run_id: &str,
    split: &str,
    slice: Option<(u64, u64)>,
) -> Result<DatasetManifest, DataError> {
    add_runs_to_dataset(root, name, &[run_id.to_string()], split, slice)
}

/// Remove a run from a dataset (members and all splits) as a new version (vN+1).
/// Errors if the run is not a member of the dataset.
pub fn remove_run_from_dataset(
    root: impl AsRef<Path>,
    name: &str,
    run_id: &str,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    let mut manifest = load_latest_dataset(root, name)?;
    let has = manifest.members.iter().any(|m| m.run_id == run_id)
        || split_names()
            .iter()
            .any(|s| split_ref(&manifest.splits, s).iter().any(|m| m.run_id == run_id));
    if !has {
        return Err(DataError::new(format!(
            "run '{run_id}' is not in dataset '{name}' v{}",
            manifest.version
        )));
    }
    manifest.members.retain(|m| m.run_id != run_id);
    manifest.splits.train.retain(|m| m.run_id != run_id);
    manifest.splits.val.retain(|m| m.run_id != run_id);
    manifest.splits.test.retain(|m| m.run_id != run_id);
    commit_next_version(root, manifest)
}

/// Move all of a run's records in a dataset to `split` (`train`|`val`|`test`) as a
/// new version (vN+1). Existing slice bounds on the run's member refs are kept; if
/// the run is a member but had no split refs, an unsliced ref is added.
pub fn assign_run_split(
    root: impl AsRef<Path>,
    name: &str,
    run_id: &str,
    split: &str,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    check_split(split)?;
    let mut manifest = load_latest_dataset(root, name)?;
    let mut refs: Vec<MemberRef> = Vec::new();
    for m in &manifest.members {
        if m.run_id == run_id {
            refs.push(m.clone());
        }
    }
    for s in split_names() {
        for m in split_ref(&manifest.splits, s) {
            if m.run_id == run_id && !refs.iter().any(|r| r.step_start == m.step_start && r.step_end == m.step_end) {
                refs.push(m.clone());
            }
        }
    }
    if refs.is_empty() {
        return Err(DataError::new(format!(
            "run '{run_id}' is not in dataset '{name}' v{}",
            manifest.version
        )));
    }
    manifest.splits.train.retain(|m| m.run_id != run_id);
    manifest.splits.val.retain(|m| m.run_id != run_id);
    manifest.splits.test.retain(|m| m.run_id != run_id);
    split_mut(&mut manifest.splits, split)?.extend(refs);
    // Keep split refs deterministic (dedup preserving member order by run then slice).
    let target = split_mut(&mut manifest.splits, split)?;
    target.sort_by(|a, b| a.run_id.cmp(&b.run_id).then(a.step_start.cmp(&b.step_start)).then(a.step_end.cmp(&b.step_end)));
    target.dedup();
    commit_next_version(root, manifest)
}

/// Replace a dataset's tags and/or notes (and optional description) as a new
/// version (vN+1). `None` leaves the field unchanged. Tags are sorted + deduped.
pub fn set_dataset_metadata(
    root: impl AsRef<Path>,
    name: &str,
    tags: Option<&[String]>,
    notes: Option<&str>,
    description: Option<&str>,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    let mut manifest = load_latest_dataset(root, name)?;
    if let Some(t) = tags {
        let mut t: Vec<String> = t.to_vec();
        t.sort();
        t.dedup();
        manifest.tags = t;
    }
    if let Some(n) = notes {
        manifest.notes = n.to_string();
    }
    if let Some(d) = description {
        manifest.description = d.to_string();
    }
    commit_next_version(root, manifest)
}

/// Set/clear the inclusive step slice for a run in a dataset as a new version
/// (vN+1). `start`/`end` `None` clears that bound (both `None` = unsliced).
/// Errors if the run is not a member or `start > end`.
pub fn set_member_slice(
    root: impl AsRef<Path>,
    name: &str,
    run_id: &str,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<DatasetManifest, DataError> {
    let root = root.as_ref();
    if let (Some(a), Some(b)) = (start, end) {
        if a > b {
            return Err(DataError::new(format!(
                "invalid slice {a}..={b}; expected start <= end"
            )));
        }
    }
    let mut manifest = load_latest_dataset(root, name)?;
    let mut found = false;
    for m in manifest.members.iter_mut().filter(|m| m.run_id == run_id) {
        m.step_start = start;
        m.step_end = end;
        found = true;
    }
    for split in split_names() {
        let list = split_mut(&mut manifest.splits, split)?;
        let mut updated: Vec<MemberRef> = Vec::new();
        let mut seen = false;
        for m in list.iter() {
            if m.run_id == run_id {
                found = true;
                if !seen {
                    let mut c = m.clone();
                    c.step_start = start;
                    c.step_end = end;
                    updated.push(c);
                    seen = true;
                }
            } else if !updated.contains(m) {
                updated.push(m.clone());
            }
        }
        *list = updated;
    }
    if !found {
        return Err(DataError::new(format!(
            "run '{run_id}' is not in dataset '{name}' v{}",
            manifest.version
        )));
    }
    commit_next_version(root, manifest)
}

// --- Streaming JSONL export (same bytes as Value-based export, no Value tree) ---

struct RefPlan<'a> {
    split: &'a str,
    mref: &'a MemberRef,
    emit_steps: BTreeSet<u64>,
}

fn record_step_from_line(line: &str) -> Result<u64, String> {
    // Fast path: our serializer writes `"schema":"...","step":N,` near the start.
    if let Some(pos) = line.find("\"step\":") {
        let rest = line[pos + 7..].trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if end > 0 {
            if let Ok(v) = rest[..end].parse::<u64>() {
                return Ok(v);
            }
        }
    }
    #[derive(Deserialize)]
    struct StepProbe {
        step: u64,
    }
    serde_json::from_str::<StepProbe>(line)
        .map(|s| s.step)
        .map_err(|e| e.to_string())
}

fn export_jsonl_streaming(
    root: &Path,
    manifest: &DatasetManifest,
    filter: &ExportFilter,
    out_path: &Path,
) -> Result<ExportSummary, DataError> {
    let store = RunStore::new(root);
    let mut manifests: BTreeMap<String, RunManifest> = BTreeMap::new();
    for id in all_member_run_ids(&manifest.members, &manifest.splits) {
        let m = store.load_manifest(&id)?;
        manifests.insert(id, m);
    }
    let groups = split_groups(&manifest.members, &manifest.splits);
    let mut seen_all: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    let mut plans: Vec<RefPlan> = Vec::new();
    let mut count = 0u64;
    for (split, refs) in &groups {
        for mref in refs.iter() {
            let m = &manifests[&mref.run_id];
            let passes = filter.split.as_deref().is_none_or(|s| s == *split)
                && filter.run_id.as_deref().is_none_or(|r| r == mref.run_id)
                && filter.matches_manifest(m);
            let set = seen_all.entry(mref.run_id.clone()).or_default();
            let mut emit_steps = BTreeSet::new();
            for step in sampled_steps(mref, m) {
                if set.insert(step) && passes && filter.step_in_range(step) {
                    emit_steps.insert(step);
                }
            }
            if !emit_steps.is_empty() {
                count += emit_steps.len() as u64;
                plans.push(RefPlan { split, mref, emit_steps });
            }
        }
    }
    if count == 0 {
        return Err(empty_filter_error(manifest, filter));
    }
    // Runs not streamed below are still verified, so tampered data fails the export.
    let needed: BTreeSet<&str> = plans.iter().map(|p| p.mref.run_id.as_str()).collect();
    for (id, m) in &manifests {
        if !needed.contains(id.as_str()) {
            store.verify_run_data(m)?;
        }
    }

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = std::fs::File::create(out_path)?;
    let mut writer = std::io::BufWriter::with_capacity(256 * 1024, file);
    let mut data_cache: BTreeMap<String, String> = BTreeMap::new();
    let mut line_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut bytes = 0u64;
    let mut written = 0u64;
    let mut runs: BTreeSet<String> = BTreeSet::new();
    for plan in &plans {
        let run_id = &plan.mref.run_id;
        if !data_cache.contains_key(run_id) {
            let data = store.read_run_data(&manifests[run_id])?;
            data_cache.insert(run_id.clone(), data);
        }
        let data = &data_cache[run_id];
        let mut remaining = plan.emit_steps.clone();
        for (li, line) in data.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let step = record_step_from_line(line).map_err(|e| {
                DataError::new(format!("{}:{}: {e}", run_id, li + 1))
            })?;
            if !remaining.remove(&step) {
                continue;
            }
            let rec: Record = Record::from_json_line(line).map_err(|e| {
                DataError::new(format!("{}:{}: {e}", run_id, li + 1))
            })?;
            line_buf.clear();
            serde_json::to_writer(
                &mut line_buf,
                &ExportRecordOut {
                    split: plan.split,
                    run_id,
                    record: &rec,
                },
            )?;
            line_buf.push(b'\n');
            for &b in &line_buf {
                hash ^= b as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
            }
            std::io::Write::write_all(&mut writer, &line_buf)?;
            bytes += line_buf.len() as u64;
            written += 1;
            runs.insert(run_id.clone());
            if remaining.is_empty() {
                break;
            }
        }
    }
    std::io::Write::flush(&mut writer)?;
    if written != count {
        return Err(DataError::new(format!(
            "export selected {count} record(s) but wrote {written}; run data does not match manifest sampling metadata"
        )));
    }
    Ok(ExportSummary {
        path: out_path.to_path_buf(),
        run_count: runs.len(),
        record_count: written,
        line_count: written,
        bytes,
        content_hash: hex64(hash),
    })
}

struct WidenF32(f32);

impl Serialize for WidenF32 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.0 as f64)
    }
}

struct WidenVec3([f32; 3]);

impl Serialize for WidenVec3 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut t = s.serialize_tuple(3)?;
        t.serialize_element(&WidenF32(self.0[0]))?;
        t.serialize_element(&WidenF32(self.0[1]))?;
        t.serialize_element(&WidenF32(self.0[2]))?;
        t.end()
    }
}

struct EntityOut<'a>(&'a crate::record::EntityRecord);

impl Serialize for EntityOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let e = self.0;
        let mut m = s.serialize_map(Some(9))?;
        m.serialize_entry("id", &e.id)?;
        m.serialize_entry("px", &WidenF32(e.px))?;
        m.serialize_entry("py", &WidenF32(e.py))?;
        m.serialize_entry("pz", &WidenF32(e.pz))?;
        m.serialize_entry("size", &WidenF32(e.size))?;
        m.serialize_entry("speed", &WidenF32(e.speed))?;
        m.serialize_entry("vx", &WidenF32(e.vx))?;
        m.serialize_entry("vy", &WidenF32(e.vy))?;
        m.serialize_entry("vz", &WidenF32(e.vz))?;
        m.end()
    }
}

struct EventOut<'a>(&'a crate::record::EventRecord);

impl Serialize for EventOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let e = self.0;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("a", &e.a)?;
        if let Some(axis) = &e.axis {
            m.serialize_entry("axis", axis)?;
        }
        if let Some(b) = &e.b {
            m.serialize_entry("b", b)?;
        }
        m.serialize_entry("kind", &e.kind)?;
        if let Some(normal) = &e.normal {
            m.serialize_entry("normal", &WidenVec3(*normal))?;
        }
        if let Some(point) = &e.point {
            m.serialize_entry("point", &WidenVec3(*point))?;
        }
        if let Some(side) = &e.side {
            m.serialize_entry("side", side)?;
        }
        m.serialize_entry("speed", &WidenF32(e.speed))?;
        m.end()
    }
}

struct ActionOut<'a>(&'a crate::record::ActionRecord);

impl Serialize for ActionOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use crate::record::ActionRecord;
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        match self.0 {
            ActionRecord::Impulse { entity, delta } => {
                m.serialize_entry("delta", &WidenVec3(*delta))?;
                m.serialize_entry("entity", entity)?;
                m.serialize_entry("kind", "impulse")?;
            }
            ActionRecord::SetVelocity { entity, velocity } => {
                m.serialize_entry("entity", entity)?;
                m.serialize_entry("kind", "set_velocity")?;
                m.serialize_entry("velocity", &WidenVec3(*velocity))?;
            }
            ActionRecord::SetVelocityComponent { entity, axis, value } => {
                m.serialize_entry("axis", axis)?;
                m.serialize_entry("entity", entity)?;
                m.serialize_entry("kind", "set_velocity_component")?;
                m.serialize_entry("value", &WidenF32(*value))?;
            }
            ActionRecord::SetSize { entity, size } => {
                m.serialize_entry("entity", entity)?;
                m.serialize_entry("kind", "set_size")?;
                m.serialize_entry("size", &WidenF32(*size))?;
            }
            ActionRecord::SetSpeed { entity, speed } => {
                m.serialize_entry("entity", entity)?;
                m.serialize_entry("kind", "set_speed")?;
                m.serialize_entry("speed", &WidenF32(*speed))?;
            }
        }
        m.end()
    }
}

struct ExportRecordOut<'a> {
    split: &'a str,
    run_id: &'a str,
    record: &'a Record,
}

impl Serialize for ExportRecordOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let r = self.record;
        let n = 13 + usize::from(r.events_dropped != 0);
        let mut m = s.serialize_map(Some(n))?;
        // Keys in alphabetical order (matches serde_json Value/BTreeMap order).
        m.serialize_entry("actions", &ActionsOut(&r.actions))?;
        m.serialize_entry("entities", &EntitiesOut(&r.entities))?;
        m.serialize_entry("entity_count", &r.entity_count)?;
        m.serialize_entry("events", &EventsOut(&r.events))?;
        if r.events_dropped != 0 {
            m.serialize_entry("events_dropped", &r.events_dropped)?;
        }
        m.serialize_entry("max_speed", &WidenF32(r.max_speed))?;
        m.serialize_entry("mean_speed", &WidenF32(r.mean_speed))?;
        m.serialize_entry("run_id", self.run_id)?;
        m.serialize_entry("schema", &r.schema)?;
        m.serialize_entry("sim_tick", &r.sim_tick)?;
        m.serialize_entry("split", self.split)?;
        m.serialize_entry("state_hash", &r.state_hash)?;
        m.serialize_entry("step", &r.step)?;
        m.serialize_entry("time", &r.time)?;
        m.end()
    }
}

struct EntitiesOut<'a>(&'a [crate::record::EntityRecord]);

impl Serialize for EntitiesOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for e in self.0 {
            seq.serialize_element(&EntityOut(e))?;
        }
        seq.end()
    }
}

struct EventsOut<'a>(&'a [crate::record::EventRecord]);

impl Serialize for EventsOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for e in self.0 {
            seq.serialize_element(&EventOut(e))?;
        }
        seq.end()
    }
}

struct ActionsOut<'a>(&'a [crate::record::ActionRecord]);

impl Serialize for ActionsOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.0.len()))?;
        for a in self.0 {
            seq.serialize_element(&ActionOut(a))?;
        }
        seq.end()
    }
}
