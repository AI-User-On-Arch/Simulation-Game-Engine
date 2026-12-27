//! `engine-game`: optional game-style input mapping over `engine-core`.
//!
//! Kept separate from `engine-core` so the simulation core stays generic: no
//! controls or gameplay fields are added to `Scenario`/`Simulation`. A game
//! scene is a normal `scenarios/*.toml` plus a sidecar config, e.g.
//! `scenarios/game_demo.game.toml`:
//!
//! ```toml
//! [controls]
//! kind = "player"        # or target = 0 (entity index); exactly one
//! move_impulse = 1.5     # positive, default 1.5
//! jump_impulse = 2.5     # positive, default 2.5
//! move_plane = "xz"      # "xz" (default) or "xy"
//! control_mode = "continuous"  # "continuous" (default) or "impulse"
//!
//! [controls.keys]        # optional; defaults shown
//! left = "KeyA"
//! right = "KeyD"
//! forward = "KeyW"
//! back = "KeyS"
//! jump = "Space"
//! # top-level [controls]: run_key = "ShiftLeft" (ShiftLeft/ShiftRight both match),
//! # run_speed_multiplier = 1.8 (continuous mode; capped below MAX_ENTITY_SPEED)
//!
//! [objective]            # optional; reach a spherical goal zone
//! type = "reach_zone"
//! center = [0.0, -1.5, 0.0]
//! radius = 0.5
//! # max_steps = 120     # optional (>= 1); omit for no time limit
//! ```
//!
//! Inputs are logical [`GameInput`] flags (including held `run`, mapped from
//! Shift by default). In `control_mode = "continuous"`
//! (default), [`GameSession`] resolves the target entity once from the scenario
//! and each step applies held movement as a `SetVelocity` toward the normalized
//! plane direction (speed = `move_impulse`, or `move_impulse * run_speed_multiplier`
//! while `run` is held; safely capped below `MAX_ENTITY_SPEED`, perpendicular
//! velocity preserved) composed additively with any surface/zone push from
//! `Simulation::surface_velocity_at` (idle on a belt is carried at surface
//! speed, moving with it is faster, against it is slowed); releasing keys with
//! no surface emits no movement action so physics damping/friction slows the
//! player, and jump is an edge-triggered upward impulse (released before the
//! next jump). `control_mode = "impulse"` keeps the legacy
//! edge-triggered impulses from [`map_game_input`]. All actions go through
//! `Simulation::apply_entity_action` only; the app owns key events and can use
//! [`ControlKeys::input_from_keys`] to turn raw key names into [`GameInput`].

pub mod config;
pub mod session;

pub use config::{
    ControlKeys, ControlMode, ControlsConfig, GameConfig, GameError, GameInput, MovePlane,
    NO_MAX_STEPS, ObjectiveConfig, ObjectiveKind,
};
pub use session::{
    GameSession, GameStatus, GameStep, JUMP_BUFFER_TIME, STEP_DROP_GRACE, map_continuous_input,
    map_continuous_input_with_surface, map_game_input,
};
