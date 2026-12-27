//! Run manifest: provenance and summary of one recorded run.

use serde::{Deserialize, Serialize};

/// What produced a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunSource {
    /// Scripted experiment.
    Experiment,
    /// Parameter sweep over scenarios/seeds.
    Sweep,
    /// Driven by a policy (scripted or learned).
    Policy,
    /// Interactive recording from the windowed editor/app.
    HumanDemo,
    /// Manual/CLI one-off run.
    #[default]
    Manual,
    Other,
}

impl RunSource {
    pub fn as_str(self) -> &'static str {
        match self {
            RunSource::Experiment => "experiment",
            RunSource::Sweep => "sweep",
            RunSource::Policy => "policy",
            RunSource::HumanDemo => "human_demo",
            RunSource::Manual => "manual",
            RunSource::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "experiment" => RunSource::Experiment,
            "sweep" => RunSource::Sweep,
            "policy" => RunSource::Policy,
            "human_demo" | "human-demo" | "human" => RunSource::HumanDemo,
            "manual" => RunSource::Manual,
            "other" => RunSource::Other,
            _ => return None,
        })
    }
}

/// Run category: plain simulation vs game/objective session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunType {
    #[default]
    Simulation,
    Game,
}

impl RunType {
    pub fn as_str(self) -> &'static str {
        match self {
            RunType::Simulation => "simulation",
            RunType::Game => "game",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "simulation" | "sim" => Some(RunType::Simulation),
            "game" => Some(RunType::Game),
            _ => None,
        }
    }
    pub fn is_simulation(&self) -> bool {
        matches!(self, RunType::Simulation)
    }
}

/// Optional game/objective metadata attached by scripted play runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameRunMeta {
    /// True when the game sidecar defines an objective (`[objective]`).
    pub objective: bool,
    /// Final game status: `"Won"`, `"Lost"`, or `"Running"`.
    pub status: String,
    /// Game-session ticks consumed (physics steps until terminal or end of run).
    pub ticks: u64,
}

/// Manifest of one recorded run (`<root>/runs/<run_id>/manifest.toml`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunManifest {
    /// Manifest format version (`RECORDER_FORMAT_VERSION`).
    pub format_version: u32,
    /// Deterministic content-derived run id.
    pub run_id: String,
    /// Scenario file path as given when recording (informational).
    pub scenario_path: String,
    /// Content hash (FNV-1a 64, 16 hex) of the canonical scenario TOML.
    pub scenario_hash: String,
    /// Scenario seed.
    pub seed: u64,
    /// Fixed simulation timestep (seconds).
    pub fixed_dt: f32,
    /// Engine version string (workspace/engine-data version).
    pub engine_version: String,
    /// What produced the run.
    pub source: RunSource,
    /// Game vs plain simulation; omitted for simulation runs (old manifests unchanged).
    #[serde(default, skip_serializing_if = "RunType::is_simulation")]
    pub run_type: RunType,
    /// Number of fixed simulation steps executed.
    pub steps: u64,
    /// Sampling interval in steps (`1` = every step).
    pub sample_every: u32,
    /// Number of records in `data.jsonl`.
    pub sample_count: u64,
    /// Entities in the world at the start.
    pub entity_count: usize,
    /// State hash before stepping.
    pub initial_state_hash: String,
    /// State hash after `steps` steps.
    pub final_state_hash: String,
    /// Optional ISO-like creation timestamp (omitted by default for deterministic output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Free-form tags (`k=v` or `k`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Free-form notes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// Record schema id written to `data.jsonl`.
    pub record_schema: String,
    /// Data file name relative to the run directory.
    pub data_file: String,
    /// FNV-1a 64 hash (16 hex) of the exact `data.jsonl` bytes.
    pub data_hash: String,
    /// Content hash (16 hex) of the action script applied, when one was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_script_hash: Option<String>,
    /// Game outcome metadata (play runs only; omitted for normal runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameRunMeta>,
    /// Total contact events recorded across the run (omitted when zero; older
    /// manifests without this field parse as `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_total: Option<u64>,
    /// Contact event counts by kind (`wall`, `static_obstacle`, `dynamic_pair`);
    /// omitted when empty.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub events_by_kind: std::collections::BTreeMap<String, u64>,
    /// Total entity actions applied across the run (omitted when zero).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_total: Option<u64>,
    /// Applied action counts by kind (`impulse`, `set_velocity`, ...); omitted when empty.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub actions_by_kind: std::collections::BTreeMap<String, u64>,
}

impl RunManifest {
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    pub fn from_toml_str(source: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(source)
    }
}

/// Reusable manifest filter (matches the `headless runs` filter semantics).
/// All set criteria are ANDed; unset criteria match everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunFilter {
    pub source: Option<RunSource>,
    /// Game vs simulation run category.
    pub run_type: Option<RunType>,
    /// Every listed tag must be present on the run manifest.
    pub tags: Vec<String>,
    /// Substring match on `scenario_path`.
    pub scenario_substr: Option<String>,
    pub seed: Option<u64>,
    /// Game status to match (`"Won"` | `"Lost"` | `"Running"`; case-insensitive).
    pub game_status: Option<String>,
    /// Only runs whose game metadata has `objective == true`.
    pub objective_only: bool,
    pub min_ticks: Option<u64>,
    pub max_ticks: Option<u64>,
}

impl RunFilter {
    pub fn is_empty(&self) -> bool {
        self.source.is_none()
            && self.run_type.is_none()
            && self.tags.is_empty()
            && self.scenario_substr.is_none()
            && self.seed.is_none()
            && self.game_status.is_none()
            && !self.objective_only
            && self.min_ticks.is_none()
            && self.max_ticks.is_none()
    }

    /// True if this filter constrains game outcome metadata.
    pub fn has_game_filters(&self) -> bool {
        self.game_status.is_some()
            || self.objective_only
            || self.min_ticks.is_some()
            || self.max_ticks.is_some()
    }

    pub fn matches(&self, m: &RunManifest) -> bool {
        self.source.is_none_or(|s| m.source == s)
            && self.run_type.is_none_or(|t| m.run_type == t)
            && self.tags.iter().all(|t| m.tags.iter().any(|mt| mt == t))
            && self
                .scenario_substr
                .as_deref()
                .is_none_or(|sub| m.scenario_path.contains(sub))
            && self.seed.is_none_or(|seed| m.seed == seed)
            && self.game_status.as_deref().is_none_or(|st| {
                m.game
                    .as_ref()
                    .is_some_and(|g| g.status.eq_ignore_ascii_case(st))
            })
            && (!self.objective_only || m.game.as_ref().is_some_and(|g| g.objective))
            && self.min_ticks.is_none_or(|lo| m.game.as_ref().is_some_and(|g| g.ticks >= lo))
            && self.max_ticks.is_none_or(|hi| m.game.as_ref().is_some_and(|g| g.ticks <= hi))
    }

    /// Human-readable description of active filters (for empty-result messages).
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = self.source {
            parts.push(format!("source={}", s.as_str()));
        }
        if let Some(t) = self.run_type {
            parts.push(format!("type={}", t.as_str()));
        }
        if !self.tags.is_empty() {
            parts.push(format!("tags={}", self.tags.join(",")));
        }
        if let Some(s) = &self.scenario_substr {
            parts.push(format!("scenario~{s}"));
        }
        if let Some(seed) = self.seed {
            parts.push(format!("seed={seed}"));
        }
        if let Some(g) = &self.game_status {
            parts.push(format!("game_status={}", g.to_ascii_lowercase()));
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
        parts.join(" ")
    }
}
