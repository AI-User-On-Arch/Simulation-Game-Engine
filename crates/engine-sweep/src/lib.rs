//! `engine-sweep`: deterministic experiment/sweep runner over scenarios.
//!
//! An experiment TOML names a base scenario plus a matrix of overrides. It expands
//! into N concrete variants, records each variant as a run through `engine-data`,
//! writes an experiment manifest into the run store, and returns a summary.
//!
//! # Experiment TOML
//!
//! ```toml
//! id = "demo-seed-sweep"
//! name = "Demo seed sweep"
//! base = "scenarios/demo.toml"   # relative to this experiment file
//! steps = 60                      # recorded fixed steps per variant (default 60)
//! sample_every = 1                # record every K steps (default 1)
//! tags = ["demo", "sweep"]
//! notes = "seed sweep plus one tuned variant"
//!
//! # Cartesian matrix: variants are generated in field order
//! # seed -> fixed_dt -> half_extent -> params (sorted by param name).
//! [sweep]
//! seed = [1, 2, 3]
//! # fixed_dt = [0.02, 0.01]       # optional scalar sweep values
//! # half_extent = [1.0, 2.0]      # optional scalar sweep values
//! # [sweep.params]                # optional per-param sweep values
//! # size = [0.04, 0.06]
//!
//! # Named variants are appended after the sweep matrix.
//! [[variants]]
//! name = "fast"
//! seed = 9
//! fixed_dt = 0.01
//! params = { size = 0.05 }
//! ```
//!
//! Merge semantics of overrides: `seed`/`fixed_dt`/`half_extent` replace the base
//! values when set; `params` sets the parameter to a fixed value on every explicit
//! entity and spawn rule whose kind declares that parameter (the value must lie in
//! the kind parameter range; unknown parameter names are errors). For explicit
//! entities an existing `velocity` is not recomputed by a `speed` override.
//!
//! Determinism: same experiment + same base scenario + same store root => same
//! variant specs, scenario hashes, run ids, and data hashes (no timestamps).
//! Experiment manifests live at `<store_root>/experiments/<id>/manifest.toml`.
//! Runs are recorded with `engine_data::RunSource::Sweep` and deterministic tags.

pub mod experiment;
pub mod run;

use std::fmt;

pub use experiment::{
    Experiment, ExpandedVariant, SweepSpec, Variant, VariantOrigin, VariantOverrides,
};
pub use run::{
    EXPERIMENT_FORMAT_VERSION, EXPERIMENT_MANIFEST_FILE, ExperimentManifest, ExperimentStatus,
    SweepSummary, VariantSpec, experiment_dir, experiment_manifest_path, load_experiment_manifest,
    run_experiment_file, save_experiment_manifest,
};

/// Error with an optional field path (like scenario validation errors).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SweepError {
    /// Dotted/indexed field path, e.g. `variants[0].params.bogus`.
    pub path: String,
    /// What is wrong and what was expected.
    pub message: String,
}

impl SweepError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for SweepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

impl std::error::Error for SweepError {}

impl From<engine_core::ScenarioError> for SweepError {
    fn from(err: engine_core::ScenarioError) -> Self {
        Self::new(err.path, err.message)
    }
}

impl From<engine_data::DataError> for SweepError {
    fn from(err: engine_data::DataError) -> Self {
        Self::new(String::new(), err.message)
    }
}

impl From<std::io::Error> for SweepError {
    fn from(err: std::io::Error) -> Self {
        Self::new(String::new(), format!("io error: {err}"))
    }
}
