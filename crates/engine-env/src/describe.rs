//! Machine-readable description of the environment, generated from the live env
//! configuration and layout constants (never a hand-written prose block).
//!
//! Serialize to TOML via [`crate::EngineEnv::description_toml`], or dump stable
//! `key = value` lines via [`EnvDescription::to_text`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Description of the observation vector layout and current shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservationSpec {
    /// Flat `f32` vector: header fields followed by per-entity records sorted by id.
    pub layout: String,
    pub header_len: usize,
    pub header_fields: Vec<String>,
    pub per_entity_len: usize,
    pub per_entity_fields: Vec<String>,
    /// Length of the flattened vector for the current world.
    pub flat_dim: usize,
    /// Live entity count in the current world.
    pub entity_count: usize,
    /// Half-extent of the world box; walls sit at `±half_extent`.
    pub world_half_extent: f32,
    /// Invariant maintained while stepping.
    pub position_bound: String,
    /// Checksum algorithm over the flat vector.
    pub checksum: String,
}

/// Description of the control space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionSpec {
    pub fields: Vec<String>,
    pub advance_steps_min: u32,
    pub advance_steps_max: u32,
    pub default_advance_steps: u32,
    pub hold_advance_steps: u32,
    /// How `advance_steps` maps onto fixed simulation steps.
    pub semantics: String,
    /// Whether the core exposes per-entity controls.
    pub per_entity_controls_available: bool,
    pub per_entity_controls_note: String,
    /// Names of the `entity_action` variants supported in one env step.
    pub entity_action_variants: Vec<String>,
    /// Bounds/validation applied to entity actions (from engine-core constants).
    pub entity_action_bounds: String,
    /// When entity actions are applied relative to advance steps.
    pub entity_action_apply_order: String,
    /// What happens on an invalid entity action (`try_step` vs `step`).
    pub invalid_action_behavior: String,
}

/// Episode/termination rules.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EpisodeSpec {
    pub episode_steps: u64,
    pub done_after_steps: u64,
    /// How `episode_step` is counted.
    pub counting: String,
    pub step_after_done_is_noop: bool,
}

/// Determinism and reproducibility rules.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeterminismSpec {
    pub seed: u64,
    pub fixed_dt: f32,
    pub seed_source: String,
    pub rng_algorithm: String,
    pub reset_rule: String,
    pub state_hash: String,
    pub observation_checksum: String,
}

/// One parameter of a scenario kind, copied from the scenario's real definitions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamSummary {
    #[serde(rename = "type")]
    pub ty: String,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// One entity kind available in the loaded scenario.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KindSummary {
    pub behavior: String,
    pub params: BTreeMap<String, ParamSummary>,
}

/// Summary of a scenario-backed environment (only present when built from a scenario).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub seed: u64,
    pub half_extent: f32,
    pub fixed_dt: f32,
    pub explicit_entities: usize,
    pub spawn_rules: usize,
    /// Live entity count after expansion.
    pub entity_count: usize,
    /// Effective kind table (built-in + scenario kinds/overrides), sorted by name.
    pub kinds: BTreeMap<String, KindSummary>,
}

/// Complete machine-readable environment description.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvDescription {
    pub env: String,
    pub observation: ObservationSpec,
    pub action: ActionSpec,
    pub episode: EpisodeSpec,
    pub determinism: DeterminismSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<ScenarioSummary>,
}

impl EnvDescription {
    /// Stable `key = value` text dump covering every described field.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let mut line = |k: &str, v: String| {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(&v);
            out.push('\n');
        };
        line("env", self.env.clone());
        line("observation.layout", self.observation.layout.clone());
        line("observation.header_len", self.observation.header_len.to_string());
        line(
            "observation.header_fields",
            self.observation.header_fields.join(","),
        );
        line(
            "observation.per_entity_len",
            self.observation.per_entity_len.to_string(),
        );
        line(
            "observation.per_entity_fields",
            self.observation.per_entity_fields.join(","),
        );
        line("observation.flat_dim", self.observation.flat_dim.to_string());
        line(
            "observation.entity_count",
            self.observation.entity_count.to_string(),
        );
        line(
            "observation.world_half_extent",
            self.observation.world_half_extent.to_string(),
        );
        line(
            "observation.position_bound",
            self.observation.position_bound.clone(),
        );
        line("observation.checksum", self.observation.checksum.clone());
        line("action.fields", self.action.fields.join(","));
        line(
            "action.advance_steps_min",
            self.action.advance_steps_min.to_string(),
        );
        line(
            "action.advance_steps_max",
            self.action.advance_steps_max.to_string(),
        );
        line(
            "action.default_advance_steps",
            self.action.default_advance_steps.to_string(),
        );
        line(
            "action.hold_advance_steps",
            self.action.hold_advance_steps.to_string(),
        );
        line("action.semantics", self.action.semantics.clone());
        line(
            "action.per_entity_controls_available",
            self.action.per_entity_controls_available.to_string(),
        );
        line(
            "action.per_entity_controls_note",
            self.action.per_entity_controls_note.clone(),
        );
        line(
            "action.entity_action_variants",
            self.action.entity_action_variants.join(","),
        );
        line(
            "action.entity_action_bounds",
            self.action.entity_action_bounds.clone(),
        );
        line(
            "action.entity_action_apply_order",
            self.action.entity_action_apply_order.clone(),
        );
        line(
            "action.invalid_action_behavior",
            self.action.invalid_action_behavior.clone(),
        );
        line("episode.episode_steps", self.episode.episode_steps.to_string());
        line(
            "episode.done_after_steps",
            self.episode.done_after_steps.to_string(),
        );
        line("episode.counting", self.episode.counting.clone());
        line(
            "episode.step_after_done_is_noop",
            self.episode.step_after_done_is_noop.to_string(),
        );
        line("determinism.seed", self.determinism.seed.to_string());
        line(
            "determinism.fixed_dt",
            self.determinism.fixed_dt.to_string(),
        );
        line(
            "determinism.seed_source",
            self.determinism.seed_source.clone(),
        );
        line(
            "determinism.rng_algorithm",
            self.determinism.rng_algorithm.clone(),
        );
        line("determinism.reset_rule", self.determinism.reset_rule.clone());
        line("determinism.state_hash", self.determinism.state_hash.clone());
        line(
            "determinism.observation_checksum",
            self.determinism.observation_checksum.clone(),
        );
        if let Some(sc) = &self.scenario {
            line("scenario.present", "true".to_string());
            line(
                "scenario.path",
                sc.path.clone().unwrap_or_else(|| "none".to_string()),
            );
            line("scenario.seed", sc.seed.to_string());
            line("scenario.half_extent", sc.half_extent.to_string());
            line("scenario.fixed_dt", sc.fixed_dt.to_string());
            line(
                "scenario.explicit_entities",
                sc.explicit_entities.to_string(),
            );
            line("scenario.spawn_rules", sc.spawn_rules.to_string());
            line("scenario.entity_count", sc.entity_count.to_string());
            line(
                "scenario.kinds",
                sc.kinds.keys().cloned().collect::<Vec<_>>().join(","),
            );
            for (kname, kind) in &sc.kinds {
                line(
                    &format!("scenario.kind.{kname}.behavior"),
                    kind.behavior.clone(),
                );
                let params = kind
                    .params
                    .iter()
                    .map(|(p, d)| {
                        format!(
                            "{p}:{}[{},{}] def={}",
                            d.ty, d.min, d.max, d.default
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                line(&format!("scenario.kind.{kname}.params"), params);
            }
        } else {
            line("scenario.present", "false".to_string());
        }
        out
    }
}
