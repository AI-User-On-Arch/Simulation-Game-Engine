//! `engine-env`: Gym-style environment interface for AI training over `engine-core`.
//!
//! Headless only: no window, renderer, or GPU dependencies. The environment wraps a
//! [`Simulation`] and exposes `reset(seed)` / `step(action)` / `observe()`, an episode
//! step counter with `done`, and deterministic snapshot/hash access.
//!
//! Two construction paths:
//! - `EngineEnv::new(EnvConfig)` — the built-in random particle world.
//! - `EngineEnv::from_scenario` / `from_scenario_str` / `from_scenario_path` — a
//!   data-driven `engine_core::scenario::Scenario` (explicit entities + spawn rules,
//!   seed, fixed_dt, half_extent). Scenario definition files are the source of truth
//!   for AI-authored worlds.
//!
//! `EngineEnv::description()` / `description_toml()` / `description_text()` return a
//! machine-readable description of the observation fields, action space, episode and
//! determinism rules, generated from the live env state and layout constants.
//!
//! Action space: [`Action`] controls how many fixed timesteps to advance
//! (`advance_steps`, clamped) and optionally applies one deterministic per-entity
//! `EntityAction` (impulse, set velocity/component, set size, set speed) before
//! advancing. Invalid entity actions are reported via `try_step`/`last_error()`
//! without changing state.

pub mod describe;
pub mod env;

pub use describe::{
    ActionSpec, DeterminismSpec, EnvDescription, EpisodeSpec, KindSummary, ObservationSpec,
    ParamSummary, ScenarioSummary,
};
pub use env::{
    ACTION_FIELDS, ENTITY_ACTION_VARIANTS, OBS_HEADER_FIELDS, OBS_HEADER_LEN, OBS_PARTICLE_FIELDS,
    OBS_PER_PARTICLE, Action, EngineEnv, EnvConfig, Observation, observation_checksum,
    observation_dim,
};
pub use engine_core::scenario::{Axis, Scenario, ScenarioError};
pub use engine_core::{
    ActionError, EntityAction, MAX_ENTITY_SIZE, MAX_ENTITY_SPEED, MIN_ENTITY_SIZE, ParticleView,
    SimConfig, SimStats, Snapshot,
};
