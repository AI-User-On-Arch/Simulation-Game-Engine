//! `engine-data`: capture core (run manifests, records, recorder), run store, and
//! dataset manifests/export for the deterministic simulation core.
//!
//! Layout under a data root `<root>`:
//! - `<root>/runs/<run_id>/manifest.toml` + `data.jsonl` (immutable once written)
//! - `<root>/datasets/<name>/v<N>/manifest.toml` (+ exported files wherever requested)
//!
//! No training logic and no domain logic lives here.

pub mod analysis;
pub mod dataset;
pub mod manifest;
pub mod record;
pub mod recorder;
pub mod diff;
pub mod overview;
pub mod script;
pub mod verify;

use std::fmt;

pub use analysis::{
    ANALYSIS_REF_FILE, ANALYSIS_REF_SCHEMA, AnalysisExportResult, AnalysisRef, AnalysisSnapshot,
    DatasetCoverage, GameOutcomeSummary, GroupTimeSeries, NumericSummary, RunDatasetRef,
    RunGroupSummary, RunStats, SplitCoverage, TimeSeries, analysis_export_dir,
    analysis_export_records, analysis_exports_root, dataset_coverage, dataset_timeseries,
    export_for_analysis, export_for_analysis_at, list_analysis_exports, remove_analysis_export,
    run_stats, run_timeseries, runs_group_timeseries, summarize_games, summarize_runs,
};
pub use dataset::{
    DATASET_FORMAT_VERSION, DatasetKind, DatasetLineage, DatasetManifest, DatasetStats,
    ExportFilter, ExportSummary, MemberRef, SelectedRecord, Splits, create_dataset, dataset_dir,
    add_run_to_dataset, add_runs_to_dataset, assign_run_split, dataset_manifest_path, export_dataset, export_dataset_filtered, latest_version,
    list_datasets, load_dataset, load_latest_dataset, remove_run_from_dataset, save_dataset,
    select_records, set_dataset_metadata, set_member_slice,
};
pub use manifest::{GameRunMeta, RunFilter, RunManifest, RunSource, RunType};
pub use record::{ActionRecord, EntityRecord, EventRecord, RECORD_SCHEMA, Record};
pub use diff::{
    CountDiff, DatasetDiff, GamesDiff, SliceChange, SliceRange, SplitChange, TagDiff, TextDiff,
    diff_datasets,
};
pub use overview::{
    DatasetSummary, ExperimentSummary, StoreOverview, list_runs_filtered, store_overview,
};
pub use script::{
    ActionScriptEntry, action_script_hash, load_action_script, parse_action_script,
};
pub use verify::{
    ReplayReport, StoreVerifyReport, VerifyCheck, VerifyProblem, VerifyReport, replay_run,
    verify_dataset, verify_run, verify_run_manifest, verify_store,
};
pub use recorder::LoadedRun;
pub use recorder::{
    DATA_FILE, MANIFEST_FILE, RECORDER_FORMAT_VERSION, RecordedRun, RecorderConfig, RunStore,
    fnv1a64, hex64, record_in_memory, record_in_memory_with_actions, record_scenario,
    record_in_memory_with_actions_game, record_scenario_with_actions,
    record_scenario_with_actions_game, scenario_hash,
};

/// Simple error type carrying a human-readable message (path/context included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataError {
    pub message: String,
}

impl DataError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for DataError {}

impl From<std::io::Error> for DataError {
    fn from(err: std::io::Error) -> Self {
        Self::new(format!("io error: {err}"))
    }
}

impl From<toml::de::Error> for DataError {
    fn from(err: toml::de::Error) -> Self {
        Self::new(format!("toml parse error: {err}"))
    }
}

impl From<toml::ser::Error> for DataError {
    fn from(err: toml::ser::Error) -> Self {
        Self::new(format!("toml serialize error: {err}"))
    }
}

impl From<serde_json::Error> for DataError {
    fn from(err: serde_json::Error) -> Self {
        Self::new(format!("json error: {err}"))
    }
}

impl From<engine_core::ScenarioError> for DataError {
    fn from(err: engine_core::ScenarioError) -> Self {
        Self::new(format!("scenario error: {err}"))
    }
}
