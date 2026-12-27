//! Experiment execution, manifest, and store helpers.

use std::path::{Path, PathBuf};

use engine_core::Scenario;
use engine_data::{
    RecorderConfig, RunSource, RunStore, record_scenario, scenario_hash,
};
use serde::{Deserialize, Serialize};

use crate::SweepError;
use crate::experiment::{Experiment, VariantOrigin, VariantOverrides};

/// Experiment manifest format version.
pub const EXPERIMENT_FORMAT_VERSION: u32 = 1;
/// Manifest file name inside `<store_root>/experiments/<id>/`.
pub const EXPERIMENT_MANIFEST_FILE: &str = "manifest.toml";

/// Final status of an experiment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentStatus {
    Completed,
    Failed,
}

impl ExperimentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ExperimentStatus::Completed => "completed",
            ExperimentStatus::Failed => "failed",
        }
    }
}

/// One produced variant in the experiment manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariantSpec {
    pub index: usize,
    pub name: String,
    pub origin: VariantOrigin,
    /// Overrides applied on top of the base scenario (only fields set).
    pub overrides: VariantOverrides,
    /// Canonical TOML hash of this variant's resolved scenario.
    pub scenario_hash: String,
    /// Final scenario seed used for this variant.
    pub seed: u64,
    /// Deterministic run id in the store.
    pub run_id: String,
    /// Run manifest state hashes/data hash for quick comparison.
    pub initial_state_hash: String,
    pub final_state_hash: String,
    pub data_hash: String,
    pub sample_count: u64,
}

/// Experiment manifest written to `<store_root>/experiments/<id>/manifest.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentManifest {
    pub format_version: u32,
    pub experiment_id: String,
    pub name: String,
    /// Base scenario path as given in the experiment.
    pub base_scenario: String,
    /// Content hash (FNV-1a 64, 16 hex) of the resolved base scenario.
    pub base_scenario_hash: String,
    pub steps: u64,
    pub sample_every: u32,
    pub status: ExperimentStatus,
    pub variant_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    pub variants: Vec<VariantSpec>,
    /// Produced run ids in variant order.
    pub run_ids: Vec<String>,
}

impl ExperimentManifest {
    pub fn to_toml_string(&self) -> Result<String, SweepError> {
        toml::to_string_pretty(self).map_err(|err| {
            SweepError::new(
                String::new(),
                format!("cannot serialize experiment manifest: {err}"),
            )
        })
    }

    pub fn from_toml_str(source: &str) -> Result<Self, SweepError> {
        toml::from_str(source).map_err(|err| {
            SweepError::new(
                String::new(),
                format!("invalid experiment manifest TOML: {err}"),
            )
        })
    }
}

/// Summary returned by [`Experiment::run`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SweepSummary {
    pub experiment_id: String,
    pub name: String,
    pub status: ExperimentStatus,
    pub base_scenario_hash: String,
    pub variant_count: usize,
    pub run_ids: Vec<String>,
    pub manifest_path: PathBuf,
    pub manifest: ExperimentManifest,
}

/// Directory holding an experiment's manifest: `<store_root>/experiments/<id>/`.
pub fn experiment_dir(store_root: impl AsRef<Path>, experiment_id: &str) -> PathBuf {
    store_root
        .as_ref()
        .join("experiments")
        .join(experiment_id)
}

/// Path to an experiment manifest: `<store_root>/experiments/<id>/manifest.toml`.
pub fn experiment_manifest_path(store_root: impl AsRef<Path>, experiment_id: &str) -> PathBuf {
    experiment_dir(store_root, experiment_id).join(EXPERIMENT_MANIFEST_FILE)
}

/// Write an experiment manifest into the store (overwrites an existing manifest
/// for the same id; identical input produces identical bytes).
pub fn save_experiment_manifest(
    store_root: impl AsRef<Path>,
    manifest: &ExperimentManifest,
) -> Result<PathBuf, SweepError> {
    let path = experiment_manifest_path(store_root, &manifest.experiment_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = manifest.to_toml_string()?;
    std::fs::write(&path, text).map_err(|err| {
        SweepError::new(
            path.display().to_string(),
            format!("cannot write experiment manifest: {err}"),
        )
    })?;
    Ok(path)
}

/// Load an experiment manifest from the store by experiment id.
pub fn load_experiment_manifest(
    store_root: impl AsRef<Path>,
    experiment_id: &str,
) -> Result<ExperimentManifest, SweepError> {
    let path = experiment_manifest_path(store_root, experiment_id);
    let text = std::fs::read_to_string(&path).map_err(|err| {
        SweepError::new(
            path.display().to_string(),
            format!("cannot read experiment manifest: {err}"),
        )
    })?;
    ExperimentManifest::from_toml_str(&text).map_err(|err| {
        SweepError::new(path.display().to_string(), err.message)
    })
}

impl Experiment {
    /// Record every expanded variant into `store_root` and write the experiment
    /// manifest. `base` resolves relative to `base_dir`. Deterministic: same
    /// experiment + base scenario + store root => same specs/run ids/data hashes.
    pub fn run(
        &self,
        base_dir: impl AsRef<Path>,
        store_root: impl AsRef<Path>,
    ) -> Result<SweepSummary, SweepError> {
        self.validate()?;
        let variants = self.expand_variants()?;

        let base_ref = Path::new(&self.base);
        let base_path = if base_ref.is_absolute() {
            base_ref.to_path_buf()
        } else {
            base_dir.as_ref().join(base_ref)
        };
        let loaded_base = Scenario::load(&base_path).map_err(|err| {
            SweepError::new("base", format!("{}: {err}", self.base))
        })?;
        let mut base_scenario = loaded_base;
        base_scenario.extends = None;
        let base_issues = base_scenario.validate();
        if !base_issues.is_empty() {
            let joined = base_issues
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(SweepError::new(
                "base",
                format!(
                    "base scenario {} invalid ({} issue(s)): {joined}",
                    self.base,
                    base_issues.len()
                ),
            ));
        }
        let base_scenario_hash = scenario_hash(&base_scenario)?;

        let store = RunStore::new(store_root.as_ref().to_path_buf());
        let mut specs = Vec::with_capacity(variants.len());
        let mut run_ids = Vec::with_capacity(variants.len());
        for ev in &variants {
            let scenario = ev.overrides.apply(&base_scenario).map_err(|err| {
                SweepError::new(
                    if err.path.is_empty() {
                        format!("variant[{}].overrides", ev.index)
                    } else {
                        format!("variant[{}].overrides.{}", ev.index, err.path)
                    },
                    format!("variant '{}': {}", ev.name, err.message),
                )
            })?;
            let mut tags = self.tags.clone();
            tags.push(format!("experiment={}", self.id));
            tags.push(format!("variant={}", ev.name));
            let config = RecorderConfig {
                steps: self.steps,
                sample_every: self.sample_every,
                source: RunSource::Sweep,
                tags,
                notes: self.notes.clone(),
                scenario_path: self.base.clone(),
                created_at: None,
                run_id: None,
            };
            let recorded = record_scenario(&scenario, &config, store.root()).map_err(|err| {
                SweepError::new(
                    format!("variant[{}]", ev.index),
                    format!("variant '{}': {err}", ev.name),
                )
            })?;
            let m = &recorded.manifest;
            run_ids.push(m.run_id.clone());
            specs.push(VariantSpec {
                index: ev.index,
                name: ev.name.clone(),
                origin: ev.origin,
                overrides: ev.overrides.clone(),
                scenario_hash: m.scenario_hash.clone(),
                seed: m.seed,
                run_id: m.run_id.clone(),
                initial_state_hash: m.initial_state_hash.clone(),
                final_state_hash: m.final_state_hash.clone(),
                data_hash: m.data_hash.clone(),
                sample_count: m.sample_count,
            });
        }

        let manifest = ExperimentManifest {
            format_version: EXPERIMENT_FORMAT_VERSION,
            experiment_id: self.id.clone(),
            name: self.display_name(),
            base_scenario: self.base.clone(),
            base_scenario_hash,
            steps: self.steps,
            sample_every: self.sample_every,
            status: ExperimentStatus::Completed,
            variant_count: specs.len(),
            tags: self.tags.clone(),
            notes: self.notes.clone(),
            variants: specs,
            run_ids: run_ids.clone(),
        };
        let manifest_path = save_experiment_manifest(store_root.as_ref(), &manifest)?;
        Ok(SweepSummary {
            experiment_id: manifest.experiment_id.clone(),
            name: manifest.name.clone(),
            status: manifest.status,
            base_scenario_hash: manifest.base_scenario_hash.clone(),
            variant_count: manifest.variant_count,
            run_ids,
            manifest_path,
            manifest,
        })
    }
}

/// Load an experiment TOML file, then run it with `base` resolved relative to the
/// experiment file's directory.
pub fn run_experiment_file(
    experiment_path: impl AsRef<Path>,
    store_root: impl AsRef<Path>,
) -> Result<SweepSummary, SweepError> {
    let path = experiment_path.as_ref();
    let experiment = Experiment::load(path)?;
    let base_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    experiment.run(base_dir, store_root)
}
