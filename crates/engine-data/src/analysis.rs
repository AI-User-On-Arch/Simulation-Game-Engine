//! Analysis/statistics layer: reads stored runs and datasets only (no live
//! simulation, no recorder).
//!
//! Everything here is generic over the stored [`Record`] / [`EntityRecord`] fields:
//! numeric summaries are computed from whatever numeric fields records carry.
//! Simulation-specific statistics (e.g. collision counts or domain metrics) will be
//! added once an example simulation exists; until then these are data-shape and
//! motion summaries.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::dataset::{DatasetKind, list_datasets, load_dataset, select_records};
use crate::manifest::{GameRunMeta, RunManifest, RunType};
use crate::record::Record;
use crate::recorder::RunStore;

/// Min/mean/max summary of one numeric field over samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NumericSummary {
    pub count: u64,
    pub min: f32,
    pub mean: f32,
    pub max: f32,
}

impl NumericSummary {
    pub fn from_values(values: impl IntoIterator<Item = f32>) -> Self {
        let mut count = 0u64;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0f64;
        for v in values {
            if !v.is_finite() {
                continue;
            }
            count += 1;
            min = min.min(v);
            max = max.max(v);
            sum += v as f64;
        }
        if count == 0 {
            return Self::default();
        }
        Self {
            count,
            min,
            mean: (sum / count as f64) as f32,
            max,
        }
    }
}

#[derive(Default)]
struct Acc {
    count: u64,
    min: f32,
    max: f32,
    sum: f64,
}

impl Acc {
    fn push(&mut self, v: f32) {
        if !v.is_finite() {
            return;
        }
        if self.count == 0 {
            self.min = v;
            self.max = v;
        } else {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
        }
        self.count += 1;
        self.sum += v as f64;
    }

    fn finish(&self) -> NumericSummary {
        if self.count == 0 {
            NumericSummary::default()
        } else {
            NumericSummary {
                count: self.count,
                min: self.min,
                mean: (self.sum / self.count as f64) as f32,
                max: self.max,
            }
        }
    }
}

/// Where a run is referenced in a dataset (dataset/split context).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDatasetRef {
    pub dataset: String,
    pub version: u32,
    pub kind: DatasetKind,
    /// Splits ("train"/"val"/"test") that reference this run.
    pub splits: Vec<String>,
    /// True if any reference slices the run (step_start/step_end set).
    pub sliced: bool,
}

/// Per-run statistics computed from its stored records + manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunStats {
    pub run_id: String,
    pub seed: u64,
    pub source: String,
    /// Run category (`simulation` or `game`).
    #[serde(default)]
    pub run_type: RunType,
    pub fixed_dt: f32,
    /// Fixed steps executed when recording (from the manifest).
    pub steps: u64,
    pub sample_every: u32,
    /// Records present in `data.jsonl`.
    pub sample_count: u64,
    pub step_min: u64,
    pub step_max: u64,
    pub step_span: u64,
    pub time_span: f64,
    pub entity_count_min: usize,
    pub entity_count_max: usize,
    pub entity_count_last: usize,
    /// Summary of record-level field `mean_speed`.
    pub mean_speed: NumericSummary,
    /// Summary of record-level field `max_speed`.
    pub max_speed: NumericSummary,
    /// Distinct `state_hash` values across records.
    pub state_hash_distinct: usize,
    /// Number of adjacent record pairs whose `state_hash` changed.
    pub state_hash_changes: u64,
    /// Total contact events stored across records.
    #[serde(default)]
    pub event_count: u64,
    /// Event counts by kind (`wall`, `static_obstacle`, `dynamic_pair`).
    #[serde(default)]
    pub event_counts: BTreeMap<String, u64>,
    /// Contact events dropped by the core per-step cap.
    #[serde(default)]
    pub events_dropped: u64,
    /// Total entity actions applied across records.
    #[serde(default)]
    pub action_count: u64,
    /// Applied action counts by kind (`impulse`, `set_speed`, ...).
    #[serde(default)]
    pub action_counts: BTreeMap<String, u64>,
    /// Game outcome metadata, when the run was produced by `headless play`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameRunMeta>,
    /// Per-entity numeric field summaries (keys: `id`, `px`, `py`, `pz`, `vx`,
    /// `vy`, `vz`, `size`, `speed`; present fields depend on the record schema).
    pub entity_fields: BTreeMap<String, NumericSummary>,
    /// Datasets that reference this run (filled by [`run_stats`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasets: Vec<RunDatasetRef>,
}

impl RunStats {
    /// Analyze a manifest + its records (pure; no I/O).
    pub fn from_run(manifest: &RunManifest, records: &[Record]) -> Self {
        let sample_count = records.len() as u64;
        let step_min = records.iter().map(|r| r.step).min().unwrap_or(0);
        let step_max = records.iter().map(|r| r.step).max().unwrap_or(0);
        let time_min = records.iter().map(|r| r.time).fold(f64::INFINITY, f64::min);
        let time_max = records.iter().map(|r| r.time).fold(f64::NEG_INFINITY, f64::max);
        let time_span = if records.is_empty() {
            0.0
        } else {
            (time_max - time_min).max(0.0)
        };
        let entity_count_min = records.iter().map(|r| r.entity_count).min().unwrap_or(0);
        let entity_count_max = records.iter().map(|r| r.entity_count).max().unwrap_or(0);
        let entity_count_last = records.last().map(|r| r.entity_count).unwrap_or(0);

        let mut mean_speed = Acc::default();
        let mut max_speed = Acc::default();
        let mut entity_fields: BTreeMap<&'static str, Acc> = BTreeMap::new();
        let mut hashes: BTreeSet<&str> = BTreeSet::new();
        let mut changes = 0u64;
        let mut prev_hash: Option<&str> = None;
        let mut event_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut event_count = 0u64;
        let mut events_dropped = 0u64;
        let mut action_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut action_count = 0u64;
        for rec in records {
            for ev in &rec.events {
                event_count += 1;
                *event_counts.entry(ev.kind.clone()).or_insert(0) += 1;
            }
            events_dropped += rec.events_dropped;
            for act in &rec.actions {
                action_count += 1;
                *action_counts.entry(act.kind().to_string()).or_insert(0) += 1;
            }
            mean_speed.push(rec.mean_speed);
            max_speed.push(rec.max_speed);
            hashes.insert(rec.state_hash.as_str());
            if let Some(prev) = prev_hash {
                if prev != rec.state_hash {
                    changes += 1;
                }
            }
            prev_hash = Some(rec.state_hash.as_str());
            for e in &rec.entities {
                entity_fields.entry("id").or_default().push(e.id as f32);
                entity_fields.entry("px").or_default().push(e.px);
                entity_fields.entry("py").or_default().push(e.py);
                entity_fields.entry("pz").or_default().push(e.pz);
                entity_fields.entry("vx").or_default().push(e.vx);
                entity_fields.entry("vy").or_default().push(e.vy);
                entity_fields.entry("vz").or_default().push(e.vz);
                entity_fields.entry("size").or_default().push(e.size);
                entity_fields.entry("speed").or_default().push(e.speed);
            }
        }

        Self {
            run_id: manifest.run_id.clone(),
            seed: manifest.seed,
            source: manifest.source.as_str().to_string(),
            run_type: manifest.run_type,
            fixed_dt: manifest.fixed_dt,
            steps: manifest.steps,
            sample_every: manifest.sample_every,
            sample_count,
            step_min,
            step_max,
            step_span: step_max - step_min,
            time_span,
            entity_count_min,
            entity_count_max,
            entity_count_last,
            mean_speed: mean_speed.finish(),
            max_speed: max_speed.finish(),
            state_hash_distinct: hashes.len(),
            state_hash_changes: changes,
            event_count,
            event_counts,
            events_dropped,
            action_count,
            action_counts,
            game: manifest.game.clone(),
            entity_fields: entity_fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.finish()))
                .collect(),
            datasets: Vec::new(),
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

fn run_dataset_refs(root: &std::path::Path, run_id: &str) -> Result<Vec<RunDatasetRef>, DataError> {
    let mut out = Vec::new();
    for (name, versions) in list_datasets(root)? {
        for version in versions {
            let manifest = load_dataset(root, &name, version)?;
            let mut splits = Vec::new();
            let mut sliced = false;
            let mut check = |split: &str, refs: &[crate::dataset::MemberRef]| {
                for m in refs {
                    if m.run_id == run_id {
                        if !splits.iter().any(|s: &String| s == split) {
                            splits.push(split.to_string());
                        }
                        sliced |= m.step_start.is_some() || m.step_end.is_some();
                    }
                }
            };
            check("train", &manifest.splits.train);
            check("val", &manifest.splits.val);
            check("test", &manifest.splits.test);
            if splits.is_empty() && manifest.members.iter().any(|m| m.run_id == run_id) {
                splits.push("train".to_string());
                sliced = manifest
                    .members
                    .iter()
                    .any(|m| m.run_id == run_id && (m.step_start.is_some() || m.step_end.is_some()));
            }
            if !splits.is_empty() {
                out.push(RunDatasetRef {
                    dataset: name.clone(),
                    version,
                    kind: manifest.kind,
                    splits,
                    sliced,
                });
            }
        }
    }
    Ok(out)
}

/// Load a run from `<root>/runs/<run_id>` and analyze it, attaching dataset/split context.
pub fn run_stats(root: impl AsRef<std::path::Path>, run_id: &str) -> Result<RunStats, DataError> {
    let root = root.as_ref();
    let store = RunStore::new(root);
    if !store.run_dir(run_id).join(crate::recorder::MANIFEST_FILE).is_file() {
        return Err(DataError::new(format!(
            "unknown run '{run_id}': no manifest at {}",
            store.run_dir(run_id).join(crate::recorder::MANIFEST_FILE).display()
        )));
    }
    let loaded = store.load_run(run_id)?;
    let mut stats = RunStats::from_run(&loaded.manifest, &loaded.records);
    stats.datasets = run_dataset_refs(root, run_id)?;
    Ok(stats)
}

/// Coverage of one split in a dataset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SplitCoverage {
    pub run_count: usize,
    pub record_count: u64,
    pub runs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_max: Option<u64>,
}

/// Coverage statistics of a stored dataset version (computed from its selected records).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatasetCoverage {
    pub name: String,
    pub version: u32,
    pub kind: DatasetKind,
    pub format_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    pub run_count: usize,
    pub runs: Vec<String>,
    pub record_count: u64,
    /// Per split ("train"/"val"/"test"); only splits with refs are listed.
    pub splits: BTreeMap<String, SplitCoverage>,
    /// Run manifest source counts (e.g. experiment, human_demo).
    pub run_sources: BTreeMap<String, usize>,
    /// Run manifest type counts (`simulation`, `game`).
    #[serde(default)]
    pub run_types: BTreeMap<String, usize>,
    /// Distinct scenario seeds present, sorted.
    pub seeds: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_max: Option<u64>,
    /// Step range of selected records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_max: Option<u64>,
    /// Step range of full recorded runs (manifest `steps`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_steps_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_steps_max: Option<u64>,
    pub entity_count_min: usize,
    pub entity_count_max: usize,
    pub scenario_hashes: Vec<String>,
    pub final_state_hashes: Vec<String>,
    /// Game outcome summary across the dataset's runs (None if no objective runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<GameOutcomeSummary>,
}

impl DatasetCoverage {
    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

/// Analyze a stored dataset version (`<root>/datasets/<name>/v<N>`).
pub fn dataset_coverage(
    root: impl AsRef<std::path::Path>,
    name: &str,
    version: u32,
) -> Result<DatasetCoverage, DataError> {
    let root = root.as_ref();
    if !crate::dataset::dataset_manifest_path(root, name, version).is_file() {
        return Err(DataError::new(format!(
            "unknown dataset '{name}' v{version}: no manifest at {}",
            crate::dataset::dataset_manifest_path(root, name, version).display()
        )));
    }
    let manifest = load_dataset(root, name, version)?;
    let selected = select_records(root, &manifest)?;
    let store = RunStore::new(root);

    let mut split_refs: BTreeMap<&str, &Vec<crate::dataset::MemberRef>> = BTreeMap::new();
    if manifest.members.is_empty()
        && manifest.splits.train.is_empty()
        && manifest.splits.val.is_empty()
        && manifest.splits.test.is_empty()
    {
    } else {
        split_refs.insert("train", &manifest.splits.train);
        split_refs.insert("val", &manifest.splits.val);
        split_refs.insert("test", &manifest.splits.test);
    }
    let mut splits = BTreeMap::new();
    for (split, refs) in split_refs {
        let mut runs: Vec<String> = refs.iter().map(|m| m.run_id.clone()).collect();
        runs.sort();
        runs.dedup();
        let recs: Vec<_> = selected.iter().filter(|s| s.split == split).collect();
        let step_min = recs.iter().map(|s| s.record.step).min();
        let step_max = recs.iter().map(|s| s.record.step).max();
        splits.insert(
            split.to_string(),
            SplitCoverage {
                run_count: runs.len(),
                record_count: recs.len() as u64,
                runs,
                step_min,
                step_max,
            },
        );
    }
    // Include splits without refs only when members exist and are used as fallback.
    if splits.values().all(|s| s.run_count == 0) && !manifest.members.is_empty() {
        let recs: Vec<_> = selected.iter().collect();
        let mut runs: Vec<String> = manifest.members.iter().map(|m| m.run_id.clone()).collect();
        runs.sort();
        runs.dedup();
        splits.insert(
            "train".to_string(),
            SplitCoverage {
                run_count: runs.len(),
                record_count: recs.len() as u64,
                runs,
                step_min: recs.iter().map(|s| s.record.step).min(),
                step_max: recs.iter().map(|s| s.record.step).max(),
            },
        );
    }

    let mut runs_set: BTreeSet<String> = BTreeSet::new();
    for s in &manifest.splits.train { runs_set.insert(s.run_id.clone()); }
    for s in &manifest.splits.val { runs_set.insert(s.run_id.clone()); }
    for s in &manifest.splits.test { runs_set.insert(s.run_id.clone()); }
    if runs_set.is_empty() {
        for m in &manifest.members { runs_set.insert(m.run_id.clone()); }
    }
    let mut run_sources = BTreeMap::new();
    let mut run_types = BTreeMap::new();
    let mut seeds = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    let mut finals = BTreeSet::new();
    let mut game_metas: Vec<GameRunMeta> = Vec::new();
    let mut run_steps_min: Option<u64> = None;
    let mut run_steps_max: Option<u64> = None;
    for id in &runs_set {
        let run = store.load_run(id)?;
        if let Some(g) = &run.manifest.game {
            game_metas.push(g.clone());
        }
        *run_sources.entry(run.manifest.source.as_str().to_string()).or_insert(0) += 1;
        *run_types.entry(run.manifest.run_type.as_str().to_string()).or_insert(0) += 1;
        seeds.insert(run.manifest.seed);
        hashes.insert(run.manifest.scenario_hash.clone());
        finals.insert(run.manifest.final_state_hash.clone());
        run_steps_min = Some(run_steps_min.map_or(run.manifest.steps, |v| v.min(run.manifest.steps)));
        run_steps_max = Some(run_steps_max.map_or(run.manifest.steps, |v| v.max(run.manifest.steps)));
    }
    let seed_vec: Vec<u64> = seeds.into_iter().collect();
    let entity_min = selected.iter().map(|s| s.record.entity_count).min().unwrap_or(0);
    let entity_max = selected.iter().map(|s| s.record.entity_count).max().unwrap_or(0);

    Ok(DatasetCoverage {
        name: manifest.name.clone(),
        version: manifest.version,
        kind: manifest.kind,
        format_version: manifest.format_version,
        created_at: manifest.created_at.clone(),
        tags: manifest.tags.clone(),
        notes: manifest.notes.clone(),
        run_count: runs_set.len(),
        runs: runs_set.into_iter().collect(),
        record_count: selected.len() as u64,
        splits,
        run_sources,
        run_types,
        seed_min: seed_vec.first().copied(),
        seed_max: seed_vec.last().copied(),
        seeds: seed_vec,
        step_min: selected.iter().map(|s| s.record.step).min(),
        step_max: selected.iter().map(|s| s.record.step).max(),
        run_steps_min,
        run_steps_max,
        entity_count_min: entity_min,
        entity_count_max: entity_max,
        scenario_hashes: hashes.into_iter().collect(),
        final_state_hashes: finals.into_iter().collect(),
        games: summarize_games(game_metas.iter()),
    })
}

/// Summary of game outcomes over runs that have objective game metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameOutcomeSummary {
    /// Runs carrying game metadata with an objective.
    pub runs: usize,
    pub won: usize,
    pub lost: usize,
    pub running: usize,
    /// won / runs (0.0 when no objective runs).
    pub win_rate: f32,
    /// Mean game ticks per objective run.
    pub avg_ticks: f32,
    pub total_ticks: u64,
}

/// Summarize game outcomes from run game metadata. Only runs with
/// `objective == true` participate; returns `None` when there are none.
pub fn summarize_games<'a>(games: impl IntoIterator<Item = &'a GameRunMeta>) -> Option<GameOutcomeSummary> {
    let mut runs = 0usize;
    let (mut won, mut lost, mut running) = (0usize, 0usize, 0usize);
    let mut tick_sum = 0u64;
    for g in games {
        if !g.objective {
            continue;
        }
        runs += 1;
        tick_sum += g.ticks;
        match g.status.as_str() {
            "Won" => won += 1,
            "Lost" => lost += 1,
            _ => running += 1,
        }
    }
    if runs == 0 {
        return None;
    }
    Some(GameOutcomeSummary {
        runs,
        won,
        lost,
        running,
        win_rate: won as f32 / runs as f32,
        avg_ticks: tick_sum as f32 / runs as f32,
        total_ticks: tick_sum,
    })
}

/// Combined analysis over a set of runs (e.g. all variants of an experiment).
/// Generic: `run_ids` can come from an experiment manifest, dataset, or CLI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunGroupSummary {
    pub run_count: usize,
    pub run_ids: Vec<String>,
    pub record_count: u64,
    pub seeds: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_max: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_max: Option<u64>,
    pub entity_count_min: usize,
    pub entity_count_max: usize,
    pub scenario_hashes: Vec<String>,
    pub distinct_scenario_hashes: usize,
    pub final_state_hashes: Vec<String>,
    pub distinct_final_state_hashes: usize,
    pub state_hash_distinct_total: usize,
    pub state_hash_changes_total: u64,
    #[serde(default)]
    pub event_count: u64,
    #[serde(default)]
    pub event_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub action_count: u64,
    #[serde(default)]
    pub action_counts: BTreeMap<String, u64>,
    /// Game outcome summary across the group's runs (None if no objective runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<GameOutcomeSummary>,
    pub mean_speed: NumericSummary,
    pub max_speed: NumericSummary,
    pub runs: Vec<RunStats>,
}

impl RunGroupSummary {
    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

fn combine(summaries: &[NumericSummary]) -> NumericSummary {
    let count: u64 = summaries.iter().map(|s| s.count).sum();
    if count == 0 {
        return NumericSummary::default();
    }
    let mins = summaries.iter().filter(|s| s.count > 0).map(|s| s.min).fold(f32::INFINITY, f32::min);
    let maxs = summaries.iter().filter(|s| s.count > 0).map(|s| s.max).fold(f32::NEG_INFINITY, f32::max);
    let weighted: f64 = summaries.iter().map(|s| s.mean as f64 * s.count as f64).sum::<f64>();
    NumericSummary {
        count,
        min: mins,
        mean: (weighted / count as f64) as f32,
        max: maxs,
    }
}

/// Analyze a set of runs together: per-run [`RunStats`] plus combined totals,
/// distinct seeds/hashes, step/entity ranges and speed summaries.
pub fn summarize_runs(
    root: impl AsRef<std::path::Path>,
    run_ids: &[String],
) -> Result<RunGroupSummary, DataError> {
    let root = root.as_ref();
    let mut runs = Vec::with_capacity(run_ids.len());
    for id in run_ids {
        runs.push(run_stats(root, id)?);
    }
    let run_ids: Vec<String> = runs.iter().map(|r| r.run_id.clone()).collect();
    let mut seeds: BTreeSet<u64> = BTreeSet::new();
    let mut scenario_hashes: BTreeSet<String> = BTreeSet::new();
    let mut final_hashes: BTreeSet<String> = BTreeSet::new();
    let mut record_count = 0u64;
    let mut state_hash_distinct_total = 0usize;
    let mut state_hash_changes_total = 0u64;
    let mut event_count = 0u64;
    let mut event_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut action_count = 0u64;
    let mut action_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut step_min: Option<u64> = None;
    let mut step_max: Option<u64> = None;
    let mut entity_min = usize::MAX;
    let mut entity_max = 0usize;
    for r in &runs {
        seeds.insert(r.seed);
        record_count += r.sample_count;
        state_hash_distinct_total += r.state_hash_distinct;
        state_hash_changes_total += r.state_hash_changes;
        event_count += r.event_count;
        for (k, v) in &r.event_counts {
            *event_counts.entry(k.clone()).or_insert(0) += v;
        }
        action_count += r.action_count;
        for (k, v) in &r.action_counts {
            *action_counts.entry(k.clone()).or_insert(0) += v;
        }
        step_min = Some(step_min.map_or(r.step_min, |v| v.min(r.step_min)));
        step_max = Some(step_max.map_or(r.step_max, |v| v.max(r.step_max)));
        entity_min = entity_min.min(r.entity_count_min);
        entity_max = entity_max.max(r.entity_count_max);
        let manifest = crate::recorder::RunStore::new(root).load_run(&r.run_id)?.manifest;
        scenario_hashes.insert(manifest.scenario_hash);
        final_hashes.insert(manifest.final_state_hash);
    }
    if runs.is_empty() {
        entity_min = 0;
    }
    let seed_vec: Vec<u64> = seeds.into_iter().collect();
    let mean_speed = combine(&runs.iter().map(|r| r.mean_speed).collect::<Vec<_>>());
    let max_speed = combine(&runs.iter().map(|r| r.max_speed).collect::<Vec<_>>());
    Ok(RunGroupSummary {
        run_count: runs.len(),
        run_ids,
        record_count,
        seed_min: seed_vec.first().copied(),
        seed_max: seed_vec.last().copied(),
        seeds: seed_vec,
        step_min,
        step_max,
        entity_count_min: entity_min,
        entity_count_max: entity_max,
        distinct_final_state_hashes: final_hashes.len(),
        distinct_scenario_hashes: scenario_hashes.len(),
        scenario_hashes: scenario_hashes.into_iter().collect(),
        final_state_hashes: final_hashes.into_iter().collect(),
        state_hash_distinct_total,
        state_hash_changes_total,
        event_count,
        event_counts,
        action_count,
        action_counts,
        games: summarize_games(runs.iter().filter_map(|r| r.game.as_ref())),
        mean_speed,
        max_speed,
        runs,
    })
}

// --- Time-series output -----------------------------------------------------

/// Columnar time series of one run's sampled records (JSON-friendly arrays).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeSeries {
    pub steps: Vec<u64>,
    pub times: Vec<f64>,
    pub entity_count: Vec<usize>,
    pub mean_speed: Vec<f32>,
    pub max_speed: Vec<f32>,
    /// State hash (16 hex) at each sample, in sample order.
    pub state_hashes: Vec<String>,
}

impl TimeSeries {
    pub fn from_records(records: &[Record]) -> Self {
        let mut s = Self {
            steps: Vec::with_capacity(records.len()),
            times: Vec::with_capacity(records.len()),
            entity_count: Vec::with_capacity(records.len()),
            mean_speed: Vec::with_capacity(records.len()),
            max_speed: Vec::with_capacity(records.len()),
            state_hashes: Vec::with_capacity(records.len()),
        };
        for r in records {
            s.steps.push(r.step);
            s.times.push(r.time);
            s.entity_count.push(r.entity_count);
            s.mean_speed.push(r.mean_speed);
            s.max_speed.push(r.max_speed);
            s.state_hashes.push(r.state_hash.clone());
        }
        s
    }

    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

/// Columnar time series across multiple runs (dataset selection or experiment runs).
/// `runs` (and `splits`, for datasets) are parallel per-sample labels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupTimeSeries {
    pub runs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<String>,
    pub steps: Vec<u64>,
    pub times: Vec<f64>,
    pub entity_count: Vec<usize>,
    pub mean_speed: Vec<f32>,
    pub max_speed: Vec<f32>,
    pub state_hashes: Vec<String>,
}

impl GroupTimeSeries {
    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    fn push(&mut self, run_id: &str, split: Option<&str>, rec: &Record) {
        self.runs.push(run_id.to_string());
        if let Some(s) = split {
            self.splits.push(s.to_string());
        }
        self.steps.push(rec.step);
        self.times.push(rec.time);
        self.entity_count.push(rec.entity_count);
        self.mean_speed.push(rec.mean_speed);
        self.max_speed.push(rec.max_speed);
        self.state_hashes.push(rec.state_hash.clone());
    }

    fn empty() -> Self {
        Self {
            runs: Vec::new(),
            splits: Vec::new(),
            steps: Vec::new(),
            times: Vec::new(),
            entity_count: Vec::new(),
            mean_speed: Vec::new(),
            max_speed: Vec::new(),
            state_hashes: Vec::new(),
        }
    }
}

/// Time series of one stored run.
pub fn run_timeseries(
    root: impl AsRef<std::path::Path>,
    run_id: &str,
) -> Result<TimeSeries, DataError> {
    let loaded = RunStore::new(root.as_ref()).load_run(run_id)?;
    Ok(TimeSeries::from_records(&loaded.records))
}

/// Time series of a dataset version's selected records (member/slice order, with
/// per-sample run id + split).
pub fn dataset_timeseries(
    root: impl AsRef<std::path::Path>,
    name: &str,
    version: u32,
) -> Result<GroupTimeSeries, DataError> {
    let manifest = crate::dataset::load_dataset(root.as_ref(), name, version)?;
    let selected = crate::dataset::select_records(root.as_ref(), &manifest)?;
    let mut g = GroupTimeSeries::empty();
    for s in &selected {
        g.push(&s.run_id, Some(&s.split), &s.record);
    }
    Ok(g)
}

/// Time series across a list of runs in the given order (e.g. experiment variants).
pub fn runs_group_timeseries(
    root: impl AsRef<std::path::Path>,
    run_ids: &[String],
) -> Result<GroupTimeSeries, DataError> {
    let store = RunStore::new(root.as_ref());
    let mut g = GroupTimeSeries::empty();
    for id in run_ids {
        let run = store.load_run(id)?;
        for rec in &run.records {
            g.push(id, None, rec);
        }
    }
    Ok(g)
}


// ---------------------------------------------------------------------------
// Export-for-Analysis references (zero-copy: marker only)
// ---------------------------------------------------------------------------

/// Schema tag of the small reference marker written by `Export for Analysis`.
pub const ANALYSIS_REF_SCHEMA: &str = "engine-analysis-ref/v1";
/// Marker file name inside `<store>/analysis/<name>/v<N>/`.
pub const ANALYSIS_REF_FILE: &str = "manifest.json";

/// On-disk reference mark written under `<store>/analysis/<name>/v<N>/`.
/// Records, coverage and statistics are resolved from the referenced dataset
/// version's stored runs and manifests on load — nothing is copied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisRef {
    pub schema: String,
    pub name: String,
    pub version: u32,
    /// Wall-clock export time (unix seconds); `0` when generated deterministically.
    pub exported_unix: u64,
}

/// Computed Analysis snapshot for one referenced dataset version.
/// Field set matches the Data mode analysis snapshot format; it is computed on
/// load from stored runs/manifests and never persisted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisSnapshot {
    pub name: String,
    pub version: u32,
    pub kind: String,
    pub runs: usize,
    pub records: u64,
    pub bytes: u64,
    /// Wall-clock export time (unix seconds); `0` when generated deterministically.
    pub exported_unix: u64,
    /// Game outcome counts (`Won`/`Lost`/...) across member runs with game metadata.
    pub outcome: BTreeMap<String, u64>,
    /// Share of game runs won (None when no member run has game metadata).
    pub win_rate: Option<f32>,
    /// Member run source counts (e.g. `experiment`, `policy`, `human_demo`).
    pub sources: BTreeMap<String, u64>,
    /// Selected record counts per split (`train`/`val`/`test`).
    pub splits: BTreeMap<String, u64>,
    /// Member run type counts (`simulation`, `game`).
    pub run_types: BTreeMap<String, u64>,
    /// Min/max over selected records' entity fields (`px..vz`, `speed`).
    pub field_ranges: BTreeMap<String, (f32, f32)>,
}

/// Result of exporting one analysis reference.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalysisExportResult {
    pub snapshot: AnalysisSnapshot,
    pub dir: PathBuf,
    /// True when a previous export at the same path was overwritten.
    pub replaced: bool,
}

/// Snapshot directory: `<store>/analysis/<name>/v<N>/`.
pub fn analysis_export_dir(root: &Path, name: &str, version: u32) -> PathBuf {
    root.join("analysis").join(name).join(format!("v{version}"))
}

/// Root directory holding all analysis exports: `<store>/analysis/`.
pub fn analysis_exports_root(root: &Path) -> PathBuf {
    root.join("analysis")
}

fn analysis_field_ranges(records: &[Record]) -> BTreeMap<String, (f32, f32)> {
    const FIELDS: [&str; 7] = ["px", "py", "pz", "vx", "vy", "vz", "speed"];
    let mut acc: BTreeMap<&'static str, (f32, f32)> = BTreeMap::new();
    for rec in records {
        for e in &rec.entities {
            let values = [e.px, e.py, e.pz, e.vx, e.vy, e.vz, e.speed];
            for (field, v) in FIELDS.iter().zip(values) {
                if !v.is_finite() {
                    continue;
                }
                acc.entry(*field)
                    .and_modify(|(lo, hi)| {
                        if v < *lo {
                            *lo = v;
                        }
                        if v > *hi {
                            *hi = v;
                        }
                    })
                    .or_insert((v, v));
            }
        }
    }
    let mut out = BTreeMap::new();
    for field in FIELDS {
        out.insert(field.to_string(), acc.get(field).copied().unwrap_or((0.0, 0.0)));
    }
    out
}

/// Resolve a dataset version into its computed snapshot by reading stored runs
/// and manifests. Errors clearly when the dataset manifest or a member run is
/// missing (never panics or returns stale figures).
fn resolve_analysis_snapshot(
    root: &Path,
    name: &str,
    version: u32,
    exported_unix: u64,
) -> Result<AnalysisSnapshot, DataError> {
    let manifest_path = crate::dataset::dataset_manifest_path(root, name, version);
    if !manifest_path.is_file() {
        return Err(DataError::new(format!(
            "unknown dataset '{name}' v{version}: no manifest at {}",
            manifest_path.display()
        )));
    }
    let manifest = load_dataset(root, name, version)?;
    let coverage: DatasetCoverage = dataset_coverage(root, name, version)?;
    let selected = select_records(root, &manifest)?;
    let bytes = crate::dataset::selected_jsonl_bytes(&selected)?;
    let records: Vec<Record> = selected.into_iter().map(|s| s.record).collect();
    let store = RunStore::new(root);
    let mut outcome: BTreeMap<String, u64> = BTreeMap::new();
    let mut won = 0u64;
    let mut game_total = 0u64;
    for m in &manifest.members {
        let run = store.load_manifest(&m.run_id)?;
        if let Some(g) = run.game {
            *outcome.entry(g.status.clone()).or_insert(0) += 1;
            game_total += 1;
            if g.status == "Won" {
                won += 1;
            }
        }
    }
    let win_rate = (game_total > 0).then(|| won as f32 / game_total as f32);
    Ok(AnalysisSnapshot {
        name: name.to_owned(),
        version,
        kind: manifest.kind.as_str().to_owned(),
        runs: manifest.stats.run_count.max(manifest.members.len()),
        records: records.len() as u64,
        bytes,
        exported_unix,
        outcome,
        win_rate,
        sources: coverage
            .run_sources
            .iter()
            .map(|(k, v)| (k.clone(), *v as u64))
            .collect(),
        splits: manifest.stats.split_record_counts.clone(),
        run_types: coverage
            .run_types
            .iter()
            .map(|(k, v)| (k.clone(), *v as u64))
            .collect(),
        field_ranges: analysis_field_ranges(&records),
    })
}

fn load_analysis_ref(root: &Path, name: &str, version: u32) -> Result<AnalysisRef, DataError> {
    let marker = analysis_export_dir(root, name, version).join(ANALYSIS_REF_FILE);
    let text = std::fs::read_to_string(&marker).map_err(|e| {
        DataError::new(format!(
            "unknown analysis export '{name}' v{version}: no reference marker at {} ({e})",
            marker.display()
        ))
    })?;
    let r: AnalysisRef = serde_json::from_str(&text).map_err(|e| {
        DataError::new(format!(
            "invalid analysis reference at {}: {e}",
            marker.display()
        ))
    })?;
    if r.schema != ANALYSIS_REF_SCHEMA {
        return Err(DataError::new(format!(
            "unsupported analysis reference schema '{}' at {} (expected '{ANALYSIS_REF_SCHEMA}')",
            r.schema,
            marker.display()
        )));
    }
    Ok(r)
}

/// Export dataset `name` v`version` for Analysis by writing only a small
/// reference mark at `<store>/analysis/<name>/v<N>/manifest.json` (schema
/// [`ANALYSIS_REF_SCHEMA`]). No records/coverage/stats copies are written; the
/// returned snapshot is computed from the referenced dataset version.
pub fn export_for_analysis(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
) -> Result<AnalysisExportResult, DataError> {
    let exported_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    export_for_analysis_at(root, name, version, exported_unix)
}

/// Deterministic variant of [`export_for_analysis`] with an explicit
/// `exported_unix` stamp (`0` for generated demo stores; repeated exports are
/// byte-identical).
pub fn export_for_analysis_at(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
    exported_unix: u64,
) -> Result<AnalysisExportResult, DataError> {
    let root = root.as_ref();
    let snapshot = resolve_analysis_snapshot(root, name, version, exported_unix)?;
    let dir = analysis_export_dir(root, name, version);
    let marker = dir.join(ANALYSIS_REF_FILE);
    let replaced = marker.is_file()
        || ["stats.json", "coverage.json", "records.jsonl"]
            .iter()
            .any(|f| dir.join(f).is_file());
    if dir.is_dir() {
        // Re-export keeps only the new reference mark (drops legacy copies).
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    } else {
        std::fs::create_dir_all(&dir)?;
    }
    let r = AnalysisRef {
        schema: ANALYSIS_REF_SCHEMA.to_string(),
        name: name.to_owned(),
        version,
        exported_unix,
    };
    let text = serde_json::to_string_pretty(&r)
        .map_err(|e| DataError::new(format!("encode analysis reference: {e}")))?;
    std::fs::write(&marker, text)?;
    Ok(AnalysisExportResult {
        snapshot,
        dir,
        replaced,
    })
}

/// Load the selected records of an Analysis export's referenced dataset
/// version (for plots and inspection) directly from stored runs/manifests.
/// Errors clearly when the reference marker, dataset version, or a member run
/// is missing.
pub fn analysis_export_records(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
) -> Result<Vec<Record>, DataError> {
    let root = root.as_ref();
    let r = load_analysis_ref(root, name, version)?;
    let manifest_path = crate::dataset::dataset_manifest_path(root, &r.name, r.version);
    if !manifest_path.is_file() {
        return Err(DataError::new(format!(
            "analysis export '{name}' v{version} references unknown dataset '{}' v{}: no manifest at {}",
            r.name,
            r.version,
            manifest_path.display()
        )));
    }
    let manifest = load_dataset(root, &r.name, r.version)?;
    let selected = select_records(root, &manifest)?;
    Ok(selected.into_iter().map(|s| s.record).collect())
}

/// List analysis exports under `<store>/analysis/<name>/v<N>/` (sorted by
/// name, then version), resolving each reference mark against stored datasets
/// on load. Marks that are unreadable or whose referenced dataset/run is
/// missing are skipped; use [`analysis_export_records`] for a clear error.
pub fn list_analysis_exports(root: impl AsRef<Path>) -> Vec<AnalysisSnapshot> {
    let root = root.as_ref();
    let mut out = Vec::new();
    let Ok(names) = std::fs::read_dir(analysis_exports_root(root)) else {
        return out;
    };
    for name_entry in names.flatten() {
        if !name_entry.path().is_dir() {
            continue;
        }
        let Ok(versions) = std::fs::read_dir(name_entry.path()) else {
            continue;
        };
        for v in versions.flatten() {
            if !v.path().is_dir() {
                continue;
            }
            let marker = v.path().join(ANALYSIS_REF_FILE);
            let Ok(text) = std::fs::read_to_string(marker) else {
                continue;
            };
            let Ok(r) = serde_json::from_str::<AnalysisRef>(&text) else {
                continue;
            };
            if r.schema != ANALYSIS_REF_SCHEMA {
                continue;
            }
            let dir_name = v.file_name().to_string_lossy().to_string();
            if name_entry.file_name().to_string_lossy() != r.name
                || dir_name != format!("v{}", r.version)
            {
                continue;
            }
            if let Ok(snap) = resolve_analysis_snapshot(root, &r.name, r.version, r.exported_unix) {
                out.push(snap);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    out
}

/// Remove one analysis export directory (reference mark only) if present.
pub fn remove_analysis_export(
    root: impl AsRef<Path>,
    name: &str,
    version: u32,
) -> std::io::Result<()> {
    let dir = analysis_export_dir(root.as_ref(), name, version);
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}
