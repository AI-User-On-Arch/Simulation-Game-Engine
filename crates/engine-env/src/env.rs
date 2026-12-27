//! Gym-style environment over the deterministic simulation core.

use std::path::Path;

use engine_core::scenario::{KindDef, Scenario, ScenarioError};
use engine_core::{
    ActionError, EntityAction, MAX_ENTITY_SIZE, MAX_ENTITY_SPEED, MIN_ENTITY_SIZE, ParticleView,
    SimConfig, Simulation, SimStats, Snapshot,
};
use serde::{Deserialize, Serialize};

use crate::describe::{
    ActionSpec, DeterminismSpec, EnvDescription, EpisodeSpec, KindSummary, ObservationSpec,
    ParamSummary, ScenarioSummary,
};

/// Header fields of the flat observation vector, in order.
pub const OBS_HEADER_FIELDS: [&str; 5] =
    ["episode_step", "sim_tick", "time", "mean_speed", "max_speed"];
/// Per-entity fields of the flat observation vector, in order.
pub const OBS_PARTICLE_FIELDS: [&str; 9] = [
    "id", "px", "py", "pz", "vx", "vy", "vz", "size", "speed",
];
/// Fixed header length of the flat observation vector (derived from [`OBS_HEADER_FIELDS`]).
pub const OBS_HEADER_LEN: usize = OBS_HEADER_FIELDS.len();
/// Values per entity in the flat observation vector (derived from [`OBS_PARTICLE_FIELDS`]).
pub const OBS_PER_PARTICLE: usize = OBS_PARTICLE_FIELDS.len();
/// Field names of [`Action`], in order.
pub const ACTION_FIELDS: [&str; 2] = ["advance_steps", "entity_action"];
/// Variant names of [`EntityAction`] supported in [`Action::entity_action`].
pub const ENTITY_ACTION_VARIANTS: [&str; 5] = [
    "impulse",
    "set_velocity",
    "set_velocity_component",
    "set_size",
    "set_speed",
];

/// Flat observation vector length for a world with `particle_count` particles.
pub fn observation_dim(particle_count: usize) -> usize {
    OBS_HEADER_LEN + OBS_PER_PARTICLE * particle_count
}

/// Environment configuration. Loadable from TOML via `serde`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvConfig {
    pub seed: u64,
    pub particle_count: u32,
    /// Fixed simulation timestep in seconds (forwarded to `engine-core`).
    pub fixed_dt: f32,
    /// Number of environment steps until `done` is set (clamped to >= 1).
    pub episode_steps: u64,
    /// Upper bound on fixed core steps one action may advance.
    pub max_steps_per_action: u32,
}

impl Default for EnvConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            particle_count: 256,
            fixed_dt: 1.0 / 60.0,
            episode_steps: 1_000,
            max_steps_per_action: 8,
        }
    }
}

impl EnvConfig {
    pub fn from_toml_str(source: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(source)
    }

    fn sanitized(mut self) -> Self {
        self.episode_steps = self.episode_steps.max(1);
        self
    }
}

/// Action for one environment step: optionally apply one per-entity control action
/// and advance `advance_steps` fixed simulation steps.
///
/// The entity action is applied first (validated before mutating), then the fixed
/// steps advance (`0` = hold the simulation after applying the action).
/// `advance_steps` is clamped to `EnvConfig::max_steps_per_action`; the entity
/// action itself is validated by `Simulation::apply_entity_action`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub advance_steps: u32,
    /// Optional per-entity action applied before the fixed steps advance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_action: Option<EntityAction>,
}

impl Action {
    /// Pause: take one env step without advancing the simulation.
    pub const HOLD: Self = Self {
        advance_steps: 0,
        entity_action: None,
    };
    /// Default: advance exactly one fixed simulation step.
    pub const STEP: Self = Self {
        advance_steps: 1,
        entity_action: None,
    };

    /// Action that only advances fixed steps (no entity action).
    pub fn new(advance_steps: u32) -> Self {
        Self {
            advance_steps,
            entity_action: None,
        }
    }

    /// Action that applies `entity_action` and advances `advance_steps` fixed steps.
    pub fn with_entity_action(advance_steps: u32, entity_action: EntityAction) -> Self {
        Self {
            advance_steps,
            entity_action: Some(entity_action),
        }
    }

    /// Attach/replace the per-entity action of this action.
    pub fn and_entity_action(mut self, entity_action: EntityAction) -> Self {
        self.entity_action = Some(entity_action);
        self
    }

    pub fn clamped(self, max_steps_per_action: u32) -> Self {
        Self {
            advance_steps: self.advance_steps.min(max_steps_per_action),
            entity_action: self.entity_action,
        }
    }
}

impl Default for Action {
    fn default() -> Self {
        Self::STEP
    }
}

/// Serializable observation of the environment at the current step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub episode_step: u64,
    pub sim_tick: u64,
    pub time: f64,
    pub done: bool,
    pub particle_count: usize,
    pub mean_speed: f32,
    pub max_speed: f32,
    /// Deterministically ordered by `id`.
    pub particles: Vec<ParticleView>,
}

impl Observation {
    /// Flat vector with a stable layout (see [`OBS_HEADER_LEN`], [`OBS_PER_PARTICLE`]).
    pub fn to_vector(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(observation_dim(self.particles.len()));
        out.push(self.episode_step as f32);
        out.push(self.sim_tick as f32);
        out.push(self.time as f32);
        out.push(self.mean_speed);
        out.push(self.max_speed);
        for p in &self.particles {
            out.push(p.id as f32);
            out.extend_from_slice(&p.position);
            out.extend_from_slice(&p.velocity);
            out.push(p.size);
            out.push(p.speed);
        }
        out
    }

    /// Vector length described by this observation.
    pub fn dim(&self) -> usize {
        observation_dim(self.particles.len())
    }
}

/// Deterministic FNV-1a 64 checksum over the flat observation vector bits.
pub fn observation_checksum(obs: &Observation) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in obs.to_vector() {
        for b in v.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    h
}

/// Headless Gym-style environment over `engine-core`.
///
/// Two construction paths:
/// - [`EngineEnv::new`] builds the built-in random particle world from [`EnvConfig`].
/// - [`EngineEnv::from_scenario`] / [`EngineEnv::from_scenario_path`] /
///   [`EngineEnv::from_scenario_str`] build from a data-driven
///   [`engine_core::scenario::Scenario`]. For scenario-backed envs the scenario supplies
///   the seed, `fixed_dt`, world extent and entities; `EnvConfig` only supplies episode
///   control (`episode_steps`, `max_steps_per_action`). `reset(seed)` rebuilds the
///   scenario world deterministically from that seed.
pub struct EngineEnv {
    config: EnvConfig,
    sim: Simulation,
    episode_step: u64,
    done: bool,
    last_action: Action,
    last_error: Option<ActionError>,
    scenario: Option<Scenario>,
    scenario_path: Option<String>,
}

impl EngineEnv {
    pub fn new(config: EnvConfig) -> Self {
        let config = config.sanitized();
        let sim = Simulation::new(SimConfig {
            seed: config.seed,
            particle_count: config.particle_count,
            fixed_dt: config.fixed_dt,
        });
        let mut config = config;
        config.particle_count = sim.config().particle_count;
        config.fixed_dt = sim.config().fixed_dt;
        Self {
            config,
            sim,
            episode_step: 0,
            done: false,
            last_action: Action::HOLD,
            last_error: None,
            scenario: None,
            scenario_path: None,
        }
    }

    /// Build an env from a parsed scenario, using default episode settings
    /// ([`EnvConfig::default`] with the scenario's seed/`fixed_dt`).
    pub fn from_scenario(scenario: Scenario) -> Result<Self, ScenarioError> {
        Self::from_scenario_with_config(scenario, EnvConfig::default())
    }

    /// Build an env from a parsed scenario. The scenario supplies seed, `fixed_dt`,
    /// `half_extent` and world contents; `config` supplies `episode_steps` and
    /// `max_steps_per_action` (its seed/fixed_dt/particle_count are overwritten).
    pub fn from_scenario_with_config(
        scenario: Scenario,
        config: EnvConfig,
    ) -> Result<Self, ScenarioError> {
        Self::build_from_scenario(scenario, None, config)
    }

    fn build_from_scenario(
        scenario: Scenario,
        scenario_path: Option<String>,
        config: EnvConfig,
    ) -> Result<Self, ScenarioError> {
        let sim = scenario.build()?;
        let mut config = config.sanitized();
        config.seed = scenario.seed;
        config.fixed_dt = sim.config().fixed_dt;
        config.particle_count = sim.config().particle_count;
        Ok(Self {
            config,
            sim,
            episode_step: 0,
            done: false,
            last_action: Action::HOLD,
            last_error: None,
            scenario: Some(scenario),
            scenario_path,
        })
    }

    /// Parse a scenario from a TOML string and build an env from it.
    pub fn from_scenario_str(source: &str) -> Result<Self, ScenarioError> {
        Self::from_scenario(Scenario::from_toml_str(source)?)
    }

    /// Parse a scenario from a TOML string and build an env with the given episode config.
    pub fn from_scenario_str_with_config(
        source: &str,
        config: EnvConfig,
    ) -> Result<Self, ScenarioError> {
        Self::from_scenario_with_config(Scenario::from_toml_str(source)?, config)
    }

    /// Load a scenario file and build an env from it (default episode settings).
    pub fn from_scenario_path(path: impl AsRef<Path>) -> Result<Self, ScenarioError> {
        Self::from_scenario_path_with_config(path, EnvConfig::default())
    }

    /// Load a scenario file and build an env with the given episode config.
    pub fn from_scenario_path_with_config(
        path: impl AsRef<Path>,
        config: EnvConfig,
    ) -> Result<Self, ScenarioError> {
        let path = path.as_ref();
        let scenario = Scenario::load(path)?;
        Self::build_from_scenario(scenario, Some(path.display().to_string()), config)
    }

    /// The scenario this env was built from, if any.
    pub fn scenario(&self) -> Option<&Scenario> {
        self.scenario.as_ref()
    }

    pub fn config(&self) -> &EnvConfig {
        &self.config
    }

    pub fn sim(&self) -> &Simulation {
        &self.sim
    }

    /// Reset the episode with a new seed; restores the initial state of that seed.
    ///
    /// For scenario-backed envs the scenario is cloned with `seed` replaced and rebuilt,
    /// so every reset re-expands spawn rules and random directions deterministically.
    pub fn reset(&mut self, seed: u64) {
        self.config.seed = seed;
        if let Some(scenario) = &self.scenario {
            let mut fresh_scenario = scenario.clone();
            fresh_scenario.seed = seed;
            match fresh_scenario.build() {
                Ok(sim) => {
                    self.config.fixed_dt = sim.config().fixed_dt;
                    self.config.particle_count = sim.config().particle_count;
                    self.sim = sim;
                    self.scenario = Some(fresh_scenario);
                }
                Err(_) => self.sim.reset(),
            }
        } else {
            self.sim.reset_with(seed, self.config.particle_count);
        }
        self.episode_step = 0;
        self.done = false;
        self.last_action = Action::HOLD;
        self.last_error = None;
    }

    /// Number of environment steps taken in this episode.
    pub fn episode_step(&self) -> u64 {
        self.episode_step
    }

    /// True once `episode_steps` env steps have been taken (until `reset`).
    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn last_action(&self) -> Action {
        self.last_action
    }

    /// Validation error from the most recent [`EngineEnv::step`] call, if its
    /// entity action was invalid (cleared on the next successful step or reset).
    pub fn last_error(&self) -> Option<&ActionError> {
        self.last_error.as_ref()
    }

    /// Take one environment step. Applies `action.entity_action` first (validated),
    /// then advances `action.advance_steps` clamped fixed steps.
    ///
    /// Infallible wrapper over [`EngineEnv::try_step`]: an invalid entity action
    /// leaves the simulation unchanged, stores the error in [`EngineEnv::last_error`],
    /// and returns the current observation without advancing the episode step.
    /// After `done`, the step is a no-op observation.
    pub fn step(&mut self, action: Action) -> Observation {
        match self.try_step(action) {
            Ok(obs) => obs,
            Err(err) => {
                self.last_error = Some(err);
                self.observe()
            }
        }
    }

    /// Fallible environment step: returns the `ActionError` for an invalid entity
    /// action without mutating simulation state, episode step, or the edit counter.
    pub fn try_step(&mut self, action: Action) -> Result<Observation, ActionError> {
        if self.done {
            return Ok(self.observe());
        }
        let action = action.clamped(self.config.max_steps_per_action);
        if let Some(entity_action) = action.entity_action {
            self.sim.apply_entity_action(entity_action)?;
        }
        self.last_error = None;
        self.last_action = action;
        if action.advance_steps > 0 {
            self.sim.step_n(action.advance_steps);
        }
        self.episode_step += 1;
        if self.episode_step >= self.config.episode_steps {
            self.done = true;
        }
        Ok(self.observe())
    }

    pub fn observe(&self) -> Observation {
        let particles = self.sim.view();
        let stats = stats_from(&particles);
        Observation {
            episode_step: self.episode_step,
            sim_tick: self.sim.tick(),
            time: self.sim.time(),
            done: self.done,
            particle_count: particles.len(),
            mean_speed: stats.mean_speed,
            max_speed: stats.max_speed,
            particles,
        }
    }

    /// Flat observation vector (same layout as [`Observation::to_vector`]).
    pub fn observation_vector(&self) -> Vec<f32> {
        self.observe().to_vector()
    }

    /// Length of the flat observation vector.
    pub fn observation_dim(&self) -> usize {
        observation_dim(self.sim.config().particle_count as usize)
    }

    /// Checksum of the current flat observation vector.
    pub fn observation_checksum(&self) -> u64 {
        observation_checksum(&self.observe())
    }

    /// Deterministic core state hash.
    pub fn state_hash(&self) -> u64 {
        self.sim.state_hash()
    }

    /// Deterministic core snapshot.
    pub fn snapshot(&self) -> Snapshot {
        self.sim.snapshot()
    }

    pub fn stats(&self) -> SimStats {
        self.sim.stats()
    }

    /// Machine-readable description of observation space, action space, episode and
    /// determinism rules, generated from the live env state, layout constants and (when
    /// present) the loaded scenario's effective kind table.
    pub fn description(&self) -> EnvDescription {
        let obs = self.observe();
        let flat_dim = obs.to_vector().len();
        let half_extent = self.sim.half_extent();
        let observation = ObservationSpec {
            layout: "flat f32 vector: header fields then per-entity records ordered by id".to_string(),
            header_len: OBS_HEADER_LEN,
            header_fields: OBS_HEADER_FIELDS.iter().map(|s| s.to_string()).collect(),
            per_entity_len: OBS_PER_PARTICLE,
            per_entity_fields: OBS_PARTICLE_FIELDS.iter().map(|s| s.to_string()).collect(),
            flat_dim,
            entity_count: obs.particles.len(),
            world_half_extent: half_extent,
            position_bound: format!(
                "|position[i]| <= half_extent - size (half_extent = {half_extent})"
            ),
            checksum: "fnv1a_64 over little-endian f32 bits of the flat observation vector"
                .to_string(),
        };

        let action = ActionSpec {
            fields: ACTION_FIELDS.iter().map(|s| s.to_string()).collect(),
            advance_steps_min: 0,
            advance_steps_max: self.config.max_steps_per_action,
            default_advance_steps: Action::default().advance_steps,
            hold_advance_steps: Action::HOLD.advance_steps,
            semantics: "entity_action (optional) is applied first, then advance_steps is clamped to advance_steps_min..=advance_steps_max and runs Simulation::step_n(N) once per env step (0 holds after applying the action)".to_string(),
            per_entity_controls_available: true,
            per_entity_controls_note: "one EntityAction per env step: impulse (delta v), set_velocity, set_velocity_component (axis + value), set_size, set_speed".to_string(),
            entity_action_variants: ENTITY_ACTION_VARIANTS.iter().map(|s| s.to_string()).collect(),
            entity_action_bounds: format!(
                "entity id 0..entity_count else error; size {MIN_ENTITY_SIZE}..={MAX_ENTITY_SIZE} (and <= half_extent {}, position clamped to new box); speed 0..={MAX_ENTITY_SPEED}; all values finite; impulse/set_velocity resulting speed <= {MAX_ENTITY_SPEED}",
                self.sim.half_extent()
            ),
            entity_action_apply_order: "entity_action is applied before advance_steps fixed steps".to_string(),
            invalid_action_behavior: "try_step returns ActionError and leaves sim/hash/episode_step unchanged; step stores last_error() and returns the unchanged observation without incrementing episode_step".to_string(),
        };

        let episode = EpisodeSpec {
            episode_steps: self.config.episode_steps,
            done_after_steps: self.config.episode_steps,
            counting: "every env step (including HOLD) increments episode_step by 1; done when episode_step >= episode_steps".to_string(),
            step_after_done_is_noop: true,
        };

        let scenario = self.scenario.as_ref().map(|sc| self.scenario_summary(sc));

        let determinism = DeterminismSpec {
            seed: self.config.seed,
            fixed_dt: self.sim.config().fixed_dt,
            seed_source: if self.scenario.is_some() {
                "Scenario.seed (overridden by reset(seed))".to_string()
            } else {
                "EnvConfig.seed (overridden by reset(seed))".to_string()
            },
            rng_algorithm: "splitmix64 (engine-core::DeterministicRng), fixed sequence per seed".to_string(),
            reset_rule: if self.scenario.is_some() {
                "reset(seed) clones the scenario with seed replaced and rebuilds the world (Simulation::reset rebuilds from the stored scenario); identical seed => identical state".to_string()
            } else {
                "reset(seed) rebuilds the built-in particle world from that seed; identical seed => identical state".to_string()
            },
            state_hash: "engine-core FNV-1a 64 over tick, time bits, and id-sorted particle positions/velocities/sizes".to_string(),
            observation_checksum: "fnv1a_64 over the flat observation vector's little-endian f32 bits".to_string(),
        };

        EnvDescription {
            env: "engine-env".to_string(),
            observation,
            action,
            episode,
            determinism,
            scenario,
        }
    }

    /// TOML serialization of [`EngineEnv::description`].
    pub fn description_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(&self.description())
    }

    /// Stable `key = value` text dump of [`EngineEnv::description`].
    pub fn description_text(&self) -> String {
        self.description().to_text()
    }

    fn scenario_summary(&self, scenario: &Scenario) -> ScenarioSummary {
        let kinds = scenario
            .effective_kinds()
            .iter()
            .map(|(name, def)| (name.clone(), kind_summary(def)))
            .collect();
        ScenarioSummary {
            path: self.scenario_path.clone(),
            seed: scenario.seed,
            half_extent: scenario.half_extent,
            fixed_dt: scenario.fixed_dt,
            explicit_entities: scenario.entities.len(),
            spawn_rules: scenario.spawn_rules.len(),
            entity_count: self.sim.config().particle_count as usize,
            kinds,
        }
    }
}

fn kind_summary(kind: &KindDef) -> KindSummary {
    KindSummary {
        behavior: kind.behavior.as_str().to_string(),
        params: kind
            .params
            .iter()
            .map(|(name, p)| {
                (
                    name.clone(),
                    ParamSummary {
                        ty: p.ty.to_string(),
                        default: p.default,
                        min: p.min,
                        max: p.max,
                        unit: p.unit.clone(),
                    },
                )
            })
            .collect(),
    }
}

fn stats_from(particles: &[ParticleView]) -> SimStats {
    let count = particles.len();
    if count == 0 {
        return SimStats {
            particle_count: 0,
            mean_speed: 0.0,
            max_speed: 0.0,
        };
    }
    let sum: f32 = particles.iter().map(|p| p.speed).sum();
    let max = particles
        .iter()
        .map(|p| p.speed)
        .fold(f32::NEG_INFINITY, f32::max);
    SimStats {
        particle_count: count,
        mean_speed: sum / count as f32,
        max_speed: max,
    }
}
