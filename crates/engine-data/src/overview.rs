//! Store-wide overview: answers "what data do we already have?" from manifests
//! only (runs, datasets, experiments) without scanning `data.jsonl` records.
//!
//! Event/action counts are not stored in manifests, so only manifest-level
//! metadata is reported (`runs_with_action_script`, `runs_with_game_meta`);
//! use per-run `stats`/`verify` when record-level counts are needed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::analysis::{GameOutcomeSummary, summarize_games};
use crate::dataset::{list_datasets, load_dataset};
use crate::manifest::RunFilter;
use crate::recorder::RunStore;

/// Summary row for one dataset (latest version).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetSummary {
    pub name: String,
    pub latest_version: u32,
    pub versions: Vec<u32>,
    pub run_count: usize,
    pub record_count: u64,
}

/// Summary row for one experiment manifest found under `<root>/experiments/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentSummary {
    pub experiment_id: String,
    pub name: String,
    pub status: String,
    pub variant_count: usize,
    pub run_count: usize,
}

/// Read-only store overview built from manifests only (fast, no record scan).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoreOverview {
    pub run_count: usize,
    /// Sum of manifest `sample_count` (estimated records; data files not scanned).
    pub record_count_estimated: u64,
    pub dataset_count: usize,
    pub dataset_version_count: usize,
    pub experiment_count: usize,
    /// Run counts by manifest `source` (experiment, sweep, policy, ...).
    pub by_source: BTreeMap<String, usize>,
    /// Run counts by manifest `run_type` (`simulation`, `game`).
    pub runs_by_type: BTreeMap<String, usize>,
    /// Run counts by manifest `scenario_path` (`"-"` when empty).
    pub by_scenario: BTreeMap<String, usize>,
    pub distinct_seeds: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_max: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps_max: Option<u64>,
    /// Median of manifest `steps` across runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps_median: Option<f64>,
    pub entity_count_min: usize,
    pub entity_count_max: usize,
    /// Tag occurrence counts across run manifests.
    pub tags: BTreeMap<String, usize>,
    /// Game outcome summary over runs with objective game metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<GameOutcomeSummary>,
    /// Runs carrying any game metadata (including objective-less play runs).
    pub runs_with_game_meta: usize,
    /// Runs recorded with an action script (`action_script_hash` present).
    pub runs_with_action_script: usize,
    /// Runs whose manifest lacks event/action summary totals (zero counts or
    /// older manifests written before the summaries existed).
    pub runs_without_totals: usize,
    /// Total contact events across run manifests (from manifest summaries).
    pub events_total: u64,
    pub events_by_kind: BTreeMap<String, u64>,
    /// Total applied actions across run manifests (from manifest summaries).
    pub actions_total: u64,
    pub actions_by_kind: BTreeMap<String, u64>,
    pub datasets: Vec<DatasetSummary>,
    pub experiments: Vec<ExperimentSummary>,
}

impl StoreOverview {
    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn is_empty(&self) -> bool {
        self.run_count == 0 && self.dataset_count == 0 && self.experiment_count == 0
    }
}

#[derive(Deserialize)]
struct ExperimentProbe {
    experiment_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    variant_count: usize,
    #[serde(default)]
    run_ids: Vec<String>,
}

fn scan_experiments(root: &Path) -> Result<Vec<ExperimentSummary>, DataError> {
    let dir = root.join("experiments");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path().join("manifest.toml");
        if !path.is_file() {
            continue;
        }
        // Tolerant: malformed/unrelated experiment manifests are skipped.
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(p) = toml::from_str::<ExperimentProbe>(&text) else {
            continue;
        };
        let name = if p.name.is_empty() { p.experiment_id.clone() } else { p.name };
        let status = if p.status.is_empty() { "unknown".to_string() } else { p.status };
        let variant_count = if p.variant_count == 0 { p.run_ids.len() } else { p.variant_count };
        out.push(ExperimentSummary {
            experiment_id: p.experiment_id,
            name,
            status,
            variant_count,
            run_count: p.run_ids.len(),
        });
    }
    out.sort_by(|a, b| a.experiment_id.cmp(&b.experiment_id));
    Ok(out)
}

fn median_u64(mut values: Vec<u64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2] as f64
    } else {
        (values[n / 2 - 1] as f64 + values[n / 2] as f64) / 2.0
    })
}

/// Build a store-wide overview from manifests under `root` (`runs/`, `datasets/`,
/// `experiments/`). Read-only; tolerates missing directories (empty store).
pub fn store_overview(root: impl AsRef<Path>) -> Result<StoreOverview, DataError> {
    let root = root.as_ref();
    let store = RunStore::new(root);
    let runs = store.list_runs()?;

    let mut record_count_estimated = 0u64;
    let mut by_source = BTreeMap::new();
    let mut runs_by_type = BTreeMap::new();
    let mut by_scenario = BTreeMap::new();
    let mut seeds = BTreeSet::new();
    let mut steps: Vec<u64> = Vec::with_capacity(runs.len());
    let mut tags = BTreeMap::new();
    let mut games = Vec::new();
    let mut runs_with_game_meta = 0usize;
    let mut runs_with_action_script = 0usize;
    let mut runs_without_totals = 0usize;
    let mut events_total = 0u64;
    let mut events_by_kind: BTreeMap<String, u64> = BTreeMap::new();
    let mut actions_total = 0u64;
    let mut actions_by_kind: BTreeMap<String, u64> = BTreeMap::new();
    let mut entity_min = usize::MAX;
    let mut entity_max = 0usize;
    for m in &runs {
        record_count_estimated += m.sample_count;
        *by_source.entry(m.source.as_str().to_string()).or_insert(0) += 1;
        *runs_by_type.entry(m.run_type.as_str().to_string()).or_insert(0) += 1;
        let scenario = if m.scenario_path.is_empty() { "-" } else { &m.scenario_path };
        *by_scenario.entry(scenario.to_string()).or_insert(0) += 1;
        seeds.insert(m.seed);
        steps.push(m.steps);
        for t in &m.tags {
            *tags.entry(t.clone()).or_insert(0) += 1;
        }
        if let Some(g) = &m.game {
            runs_with_game_meta += 1;
            games.push(g);
        }
        if m.action_script_hash.is_some() {
            runs_with_action_script += 1;
        }
        if m.events_total.is_none() && m.actions_total.is_none() {
            runs_without_totals += 1;
        }
        events_total += m.events_total.unwrap_or(0);
        for (k, v) in &m.events_by_kind {
            *events_by_kind.entry(k.clone()).or_insert(0) += v;
        }
        actions_total += m.actions_total.unwrap_or(0);
        for (k, v) in &m.actions_by_kind {
            *actions_by_kind.entry(k.clone()).or_insert(0) += v;
        }
        entity_min = entity_min.min(m.entity_count);
        entity_max = entity_max.max(m.entity_count);
    }
    if runs.is_empty() {
        entity_min = 0;
    }
    let steps_min = steps.iter().copied().min();
    let steps_max = steps.iter().copied().max();
    let steps_median = median_u64(steps.clone());

    let ds_list = list_datasets(root)?;
    let mut datasets = Vec::new();
    let mut dataset_version_count = 0usize;
    for (name, versions) in &ds_list {
        dataset_version_count += versions.len();
        let latest = versions.iter().copied().max().unwrap_or(0);
        let (run_count, record_count) = if latest > 0 {
            match load_dataset(root, name, latest) {
                Ok(m) => (m.stats.run_count, m.stats.record_count),
                Err(_) => (0, 0),
            }
        } else {
            (0, 0)
        };
        datasets.push(DatasetSummary {
            name: name.clone(),
            latest_version: latest,
            versions: versions.clone(),
            run_count,
            record_count,
        });
    }

    let experiments = scan_experiments(root)?;
    let seed_min = seeds.iter().next().copied();
    let seed_max = seeds.iter().next_back().copied();
    Ok(StoreOverview {
        run_count: runs.len(),
        record_count_estimated,
        dataset_count: ds_list.len(),
        dataset_version_count,
        experiment_count: experiments.len(),
        by_source,
        runs_by_type,
        by_scenario,
        distinct_seeds: seeds.len(),
        seed_min,
        seed_max,
        steps_min,
        steps_max,
        steps_median,
        entity_count_min: entity_min,
        entity_count_max: entity_max,
        tags,
        games: summarize_games(games.iter().copied()),
        runs_with_game_meta,
        runs_with_action_script,
        runs_without_totals,
        events_total,
        events_by_kind,
        actions_total,
        actions_by_kind,
        datasets,
        experiments,
    })
}

/// Convenience: list runs matching `filter` (re-exported helper wording used by CLI/GUI).
pub fn list_runs_filtered(
    root: impl AsRef<Path>,
    filter: &RunFilter,
) -> Result<Vec<crate::manifest::RunManifest>, DataError> {
    RunStore::new(root.as_ref()).list_runs_filtered(filter)
}
