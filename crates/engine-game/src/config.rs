//! Sidecar game config: controls + key bindings, validated against a scenario.

use std::fmt;
use std::path::Path;

use engine_core::Scenario;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Default move impulse applied along the move plane per press/poll.
pub const DEFAULT_MOVE_IMPULSE: f32 = 1.5;
/// Default jump impulse applied upward (+Y) on jump press.
pub const DEFAULT_JUMP_IMPULSE: f32 = 2.5;
/// Carry/throw defaults.
pub const DEFAULT_CARRY_REACH: f32 = 0.9;
/// Max body size that can be grabbed (covers crates 0.3 / balls 0.2-0.3).
pub const DEFAULT_MAX_CARRY_SIZE: f32 = 0.35;
pub const DEFAULT_CARRY_OFFSET: f32 = 0.55;
pub const DEFAULT_CARRY_HEIGHT: f32 = 0.5;
pub const DEFAULT_THROW_SPEED: f32 = 6.0;
pub const DEFAULT_THROW_UP: f32 = 1.5;
/// Default run-speed multiplier while the run key is held (continuous mode).
pub const DEFAULT_RUN_SPEED_MULTIPLIER: f32 = 1.8;

/// Error with a config field path (like scenario validation errors).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameError {
    pub path: String,
    pub message: String,
}

impl GameError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

impl std::error::Error for GameError {}

/// Logical input state for one step (mapped from key bindings by the app).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameInput {
    pub left: bool,
    pub right: bool,
    pub forward: bool,
    pub back: bool,
    pub jump: bool,
    /// Grab edge (pick up nearest grabbable movable body / place when carrying).
    pub grab: bool,
    /// Throw edge (launch carried body; ignored when empty-handed).
    pub throw: bool,
    /// Held run modifier: scales continuous move-plane speed by `run_speed_multiplier`.
    pub run: bool,
}

impl GameInput {
    pub const NONE: Self = Self {
        left: false,
        right: false,
        forward: false,
        back: false,
        jump: false,
        grab: false,
        throw: false,
        run: false,
    };

    pub fn new(left: bool, right: bool, forward: bool, back: bool, jump: bool) -> Self {
        Self {
            left,
            right,
            forward,
            back,
            jump,
            grab: false,
            throw: false,
            run: false,
        }
    }

    /// Set independent grab/throw edge flags.
    pub fn with_grab_throw(mut self, grab: bool, throw: bool) -> Self {
        self.grab = grab;
        self.throw = throw;
        self
    }

    /// Set the run modifier flag (held Shift by default).
    pub fn with_run(mut self, run: bool) -> Self {
        self.run = run;
        self
    }
}

/// Movement plane: `xz` (default; right=+X, forward=+Z) or `xy` (right=+X,
/// forward=+Y). Jump always applies +Y. Unknown values are preserved so
/// validation can report the `controls.move_plane` field path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MovePlane {
    Xz,
    Xy,
    Unknown(String),
}

impl MovePlane {
    pub const ALL: [&'static str; 2] = ["xz", "xy"];

    pub fn as_str(&self) -> &str {
        match self {
            MovePlane::Xz => "xz",
            MovePlane::Xy => "xy",
            MovePlane::Unknown(s) => s.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "xz" => Some(MovePlane::Xz),
            "xy" => Some(MovePlane::Xy),
            _ => None,
        }
    }

    pub fn is_valid(&self) -> bool {
        !matches!(self, MovePlane::Unknown(_))
    }
}

impl Default for MovePlane {
    fn default() -> Self {
        MovePlane::Xz
    }
}

impl Serialize for MovePlane {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MovePlane {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(MovePlane::parse(&s).unwrap_or(MovePlane::Unknown(s)))
    }
}

/// Logical key names bound to controls (defaults: WASD + Space).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ControlKeys {
    pub left: String,
    pub right: String,
    pub forward: String,
    pub back: String,
    pub jump: String,
}

impl Default for ControlKeys {
    fn default() -> Self {
        Self {
            left: "KeyA".to_string(),
            right: "KeyD".to_string(),
            forward: "KeyW".to_string(),
            back: "KeyS".to_string(),
            jump: "Space".to_string(),
        }
    }
}

impl ControlKeys {
    /// Map raw pressed key names to logical [`GameInput`] flags (unknown keys
    /// are ignored; exact string matches).
    pub fn input_from_keys<'a>(&self, pressed_keys: impl IntoIterator<Item = &'a str>) -> GameInput {
        let mut input = GameInput::default();
        for key in pressed_keys {
            if key == self.left {
                input.left = true;
            }
            if key == self.right {
                input.right = true;
            }
            if key == self.forward {
                input.forward = true;
            }
            if key == self.back {
                input.back = true;
            }
            if key == self.jump {
                input.jump = true;
            }
        }
        input
    }
}

/// Movement control model for [`crate::GameSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    /// Default: held direction keys continuously drive velocity in the move plane
    /// (SetVelocity capped safely below `MAX_ENTITY_SPEED`, perpendicular axis
    /// preserved); releasing stops applying control so physics damping/friction
    /// slows the player. Jump is an edge-triggered impulse.
    Continuous,
    /// Legacy per-press edge impulses (`map_game_input`): movement and jump
    /// impulses fire only when the direction/jump input changes.
    Impulse,
}

impl Default for ControlMode {
    fn default() -> Self {
        ControlMode::Continuous
    }
}

/// `[controls]` table in a `.game.toml` sidecar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ControlsConfig {
    /// Entity index/id to control (mutually exclusive with `kind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u32>,
    /// Kind name to control: resolves to the first entity of that kind
    /// (explicit entities first, then spawn rules in order).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub move_impulse: f32,
    pub jump_impulse: f32,
    pub move_plane: MovePlane,
    #[serde(default)]
    pub control_mode: ControlMode,
    pub keys: ControlKeys,
    /// Optional grab key (default "KeyE"; accepts "E"/"KeyE").
    #[serde(default = "default_grab_key")]
    pub grab_key: String,
    /// Optional throw key (default "5"; accepts "5"/"Key5"/"Digit5").
    #[serde(default = "default_throw_key")]
    pub throw_key: String,
    /// Optional run modifier key (default "ShiftLeft"; any Shift binding matches both ShiftLeft and ShiftRight).
    #[serde(default = "default_run_key")]
    pub run_key: String,
    /// Continuous-mode speed multiplier while `GameInput::run` is held (default 1.8; result capped below `MAX_ENTITY_SPEED`).
    #[serde(default = "default_run_speed_multiplier")]
    pub run_speed_multiplier: f32,
    #[serde(default = "default_carry_reach")]
    pub carry_reach: f32,
    /// Max body `size` eligible for grabbing (default 0.35; crates 0.3 / balls 0.2-0.3).
    #[serde(default = "default_max_carry_size")]
    pub max_carry_size: f32,
    /// Max player-to-door distance for toggling interactive doors with the grab key (default 1.2).
    #[serde(default = "default_interact_reach")]
    pub interact_reach: f32,
    #[serde(default = "default_carry_offset")]
    pub carry_offset: f32,
    #[serde(default = "default_carry_height")]
    pub carry_height: f32,
    #[serde(default = "default_throw_speed")]
    pub throw_speed: f32,
    #[serde(default = "default_throw_up")]
    pub throw_up: f32,
}

fn default_grab_key() -> String { "KeyE".to_string() }
fn default_throw_key() -> String { "5".to_string() }
fn default_run_key() -> String { "ShiftLeft".to_string() }
fn default_run_speed_multiplier() -> f32 { DEFAULT_RUN_SPEED_MULTIPLIER }
fn default_carry_reach() -> f32 { DEFAULT_CARRY_REACH }
fn default_max_carry_size() -> f32 { DEFAULT_MAX_CARRY_SIZE }
/// Default max player-to-door distance for toggling interactive doors.
const DEFAULT_INTERACT_REACH: f32 = 1.2;
fn default_interact_reach() -> f32 { DEFAULT_INTERACT_REACH }
fn default_carry_offset() -> f32 { DEFAULT_CARRY_OFFSET }
fn default_carry_height() -> f32 { DEFAULT_CARRY_HEIGHT }
fn default_throw_speed() -> f32 { DEFAULT_THROW_SPEED }
fn default_throw_up() -> f32 { DEFAULT_THROW_UP }

/// Key name matching: digit bindings accept "5", "Key5" and "Digit5";
/// Shift bindings ("Shift", "ShiftLeft", "ShiftRight") match either Shift key.
fn key_matches(binding: &str, key: &str) -> bool {
    let is_shift = |s: &str| matches!(s, "Shift" | "ShiftLeft" | "ShiftRight");
    if is_shift(binding) {
        return is_shift(key);
    }
    binding == key
        || (binding.len() == 1
            && binding.chars().all(|c| c.is_ascii_digit())
            && (key == format!("Key{binding}") || key == format!("Digit{binding}")))
}

impl Default for ControlsConfig {
    fn default() -> Self {
        Self {
            target: None,
            kind: None,
            move_impulse: DEFAULT_MOVE_IMPULSE,
            jump_impulse: DEFAULT_JUMP_IMPULSE,
            move_plane: MovePlane::Xz,
            control_mode: ControlMode::Continuous,
            keys: ControlKeys::default(),
            grab_key: "KeyE".to_string(),
            throw_key: "5".to_string(),
            run_key: "ShiftLeft".to_string(),
            run_speed_multiplier: DEFAULT_RUN_SPEED_MULTIPLIER,
            carry_reach: DEFAULT_CARRY_REACH,
            max_carry_size: DEFAULT_MAX_CARRY_SIZE,
            interact_reach: DEFAULT_INTERACT_REACH,
            carry_offset: DEFAULT_CARRY_OFFSET,
            carry_height: DEFAULT_CARRY_HEIGHT,
            throw_speed: DEFAULT_THROW_SPEED,
            throw_up: DEFAULT_THROW_UP,
        }
    }
}

fn total_entities(scenario: &Scenario) -> u64 {
    scenario.entities.len() as u64
        + scenario
            .spawn_rules
            .iter()
            .map(|r| r.count as u64)
            .sum::<u64>()
}

fn validate_key(path: &str, key: &str) -> Result<(), GameError> {
    if key.trim().is_empty() {
        return Err(GameError::new(
            path,
            "key binding must be a non-empty key name (e.g. \"KeyA\", \"Space\")",
        ));
    }
    Ok(())
}

impl ControlsConfig {
    /// Resolve the controlled entity id from `target` or `kind`, validating that
    /// exactly one selector is set and that it exists in `scenario`.
    pub fn resolve_target(&self, scenario: &Scenario) -> Result<u32, GameError> {
        match (&self.target, &self.kind) {
            (None, None) => Err(GameError::new(
                "controls",
                "controls requires either target (entity index) or kind (kind name)",
            )),
            (Some(_), Some(_)) => Err(GameError::new(
                "controls.kind",
                "specify only one of target or kind",
            )),
            (Some(id), None) => {
                let total = total_entities(scenario);
                if *id as u64 >= total {
                    return Err(GameError::new(
                        "controls.target",
                        format!(
                            "entity index {id} is out of range; expected 0..{total} (total entities in scenario)"
                        ),
                    ));
                }
                Ok(*id)
            }
            (None, Some(kind)) => {
                let kinds = scenario.effective_kinds();
                if !kinds.contains_key(kind) {
                    let names = kinds.keys().cloned().collect::<Vec<_>>().join(", ");
                    return Err(GameError::new(
                        "controls.kind",
                        format!("unknown kind '{kind}'; expected one of: {names}"),
                    ));
                }
                // Deterministic id order: explicit entities first, then spawn rules.
                for (i, ent) in scenario.entities.iter().enumerate() {
                    if &ent.kind == kind {
                        return Ok(i as u32);
                    }
                }
                let mut next_id = scenario.entities.len() as u32;
                for rule in &scenario.spawn_rules {
                    if &rule.kind == kind {
                        return Ok(next_id);
                    }
                    next_id = next_id.saturating_add(rule.count);
                }
                Err(GameError::new(
                    "controls.kind",
                    format!(
                        "kind '{kind}' is not used by any explicit entity or spawn rule in the scenario"
                    ),
                ))
            }
        }
    }

    /// Map raw pressed key names to logical input (WASD/jump from `keys` plus
    /// top-level `grab_key`/`throw_key`, including digit aliases).
    pub fn input_from_keys<'a>(&self, pressed_keys: impl IntoIterator<Item = &'a str>) -> GameInput {
        let list: Vec<&str> = pressed_keys.into_iter().collect();
        let mut input = self.keys.input_from_keys(list.iter().copied());
        for key in list {
            if key_matches(&self.grab_key, key) {
                input.grab = true;
            }
            if key_matches(&self.throw_key, key) {
                input.throw = true;
            }
            if key_matches(&self.run_key, key) {
                input.run = true;
            }
        }
        input
    }

    /// Validate all control fields against a scenario (field-path errors).
    pub fn validate(&self, scenario: &Scenario) -> Result<(), GameError> {
        if !self.move_plane.is_valid() {
            return Err(GameError::new(
                "controls.move_plane",
                format!(
                    "unknown move_plane '{}'; expected one of: {}",
                    self.move_plane.as_str(),
                    MovePlane::ALL.join(", ")
                ),
            ));
        }
        if !self.move_impulse.is_finite() || self.move_impulse <= 0.0 {
            return Err(GameError::new(
                "controls.move_impulse",
                format!(
                    "value {} must be a finite positive f32",
                    self.move_impulse
                ),
            ));
        }
        if !self.jump_impulse.is_finite() || self.jump_impulse <= 0.0 {
            return Err(GameError::new(
                "controls.jump_impulse",
                format!(
                    "value {} must be a finite positive f32",
                    self.jump_impulse
                ),
            ));
        }
        for (name, key) in [
            ("left", &self.keys.left),
            ("right", &self.keys.right),
            ("forward", &self.keys.forward),
            ("back", &self.keys.back),
            ("jump", &self.keys.jump),
        ] {
            validate_key(&format!("controls.keys.{name}"), key)?;
        }
        validate_key("controls.grab_key", &self.grab_key)?;
        validate_key("controls.throw_key", &self.throw_key)?;
        validate_key("controls.run_key", &self.run_key)?;
        if !self.run_speed_multiplier.is_finite() || self.run_speed_multiplier <= 0.0 {
            return Err(GameError::new(
                "controls.run_speed_multiplier",
                format!(
                    "value {} must be a finite positive f32",
                    self.run_speed_multiplier
                ),
            ));
        }
        if !(self.move_impulse * self.run_speed_multiplier).is_finite() {
            return Err(GameError::new(
                "controls.run_speed_multiplier",
                "move_impulse * run_speed_multiplier must be finite",
            ));
        }
        if !self.carry_reach.is_finite() || self.carry_reach <= 0.0 {
            return Err(GameError::new("controls.carry_reach", format!("value {} must be a finite positive f32", self.carry_reach)));
        }
        if !self.max_carry_size.is_finite() || self.max_carry_size <= 0.0 {
            return Err(GameError::new("controls.max_carry_size", format!("value {} must be a finite positive f32", self.max_carry_size)));
        }
        if !self.interact_reach.is_finite() || self.interact_reach <= 0.0 {
            return Err(GameError::new("controls.interact_reach", format!("value {} must be a finite positive f32", self.interact_reach)));
        }
        for (name, value) in [
            ("carry_offset", self.carry_offset),
            ("carry_height", self.carry_height),
            ("throw_speed", self.throw_speed),
            ("throw_up", self.throw_up),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(GameError::new(format!("controls.{name}"), format!("value {value} must be a finite non-negative f32")));
            }
        }
        self.resolve_target(scenario).map(|_| ())
    }
}

/// Objective type. Currently only `reach_zone`; unknown values are preserved so
/// validation reports the `objective.type` path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectiveKind {
    ReachZone,
    Unknown(String),
}

impl ObjectiveKind {
    pub fn as_str(&self) -> &str {
        match self {
            ObjectiveKind::ReachZone => "reach_zone",
            ObjectiveKind::Unknown(s) => s.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reach_zone" => Some(ObjectiveKind::ReachZone),
            _ => None,
        }
    }

    pub fn is_valid(&self) -> bool {
        !matches!(self, ObjectiveKind::Unknown(_))
    }
}

impl Default for ObjectiveKind {
    fn default() -> Self {
        ObjectiveKind::ReachZone
    }
}

impl Serialize for ObjectiveKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ObjectiveKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(ObjectiveKind::parse(&s).unwrap_or(ObjectiveKind::Unknown(s)))
    }
}

/// Sentinel values: `max_steps = u64::MAX` means no step/time limit (the TOML
/// field is optional; omitted serializes/deserializes as no limit).
pub const NO_MAX_STEPS: u64 = u64::MAX;

fn default_no_max_steps() -> u64 {
    NO_MAX_STEPS
}

fn is_no_max_steps(value: &u64) -> bool {
    *value == NO_MAX_STEPS
}

/// Optional game objective (`[objective]` in the sidecar): reach a spherical
/// goal zone around `center`; when `max_steps` is present (>= 1) the game is
/// Lost after that many steps without winning, when omitted there is no time
/// limit and the game stays Running until Won.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ObjectiveConfig {
    #[serde(rename = "type")]
    pub kind: ObjectiveKind,
    /// Goal zone center in world coordinates.
    pub center: [f32; 3],
    /// Goal zone radius (player center within `<= radius` wins).
    pub radius: f32,
    /// Optional step limit: `NO_MAX_STEPS` (default, omitted in TOML) means no
    /// time limit; present values must be >= 1 (Lost at `ticks >= max_steps`).
    #[serde(
        default = "default_no_max_steps",
        skip_serializing_if = "is_no_max_steps"
    )]
    pub max_steps: u64,
}

impl Default for ObjectiveConfig {
    fn default() -> Self {
        Self {
            kind: ObjectiveKind::ReachZone,
            center: [0.0, 0.0, 0.0],
            radius: 0.5,
            max_steps: NO_MAX_STEPS,
        }
    }
}

impl ObjectiveConfig {
    /// Whether an explicit step limit is configured.
    pub fn has_max_steps(&self) -> bool {
        self.max_steps != NO_MAX_STEPS
    }

    /// Configured step limit, or `None` when the objective has no time limit.
    pub fn max_steps_limit(&self) -> Option<u64> {
        self.has_max_steps().then_some(self.max_steps)
    }

    /// Validate the objective fields (field-path errors).
    pub fn validate(&self) -> Result<(), GameError> {
        if !self.kind.is_valid() {
            return Err(GameError::new(
                "objective.type",
                format!(
                    "unknown objective type '{}'; expected one of: reach_zone",
                    self.kind.as_str()
                ),
            ));
        }
        for (i, c) in self.center.iter().enumerate() {
            if !c.is_finite() {
                return Err(GameError::new(
                    format!("objective.center[{i}]"),
                    format!("value {c} must be a finite f32"),
                ));
            }
        }
        if !self.radius.is_finite() || self.radius <= 0.0 {
            return Err(GameError::new(
                "objective.radius",
                format!("value {} must be a finite positive f32", self.radius),
            ));
        }
        if self.max_steps == 0 {
            return Err(GameError::new(
                "objective.max_steps",
                format!("value 0 is out of range; expected 1..={} (or omit for no limit)", u64::MAX),
            ));
        }
        Ok(())
    }
}

/// Sidecar game scene config (`scenarios/<scene>.game.toml`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct GameConfig {
    pub controls: ControlsConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective: Option<ObjectiveConfig>,
}

impl GameConfig {
    /// Parse sidecar TOML (unknown keys rejected; validation is done against a
    /// scenario via [`GameConfig::validate`] / [`GameConfig::resolve_target`]).
    pub fn from_toml_str(source: &str) -> Result<Self, GameError> {
        toml::from_str(source).map_err(|err| {
            GameError::new(
                String::new(),
                format!("invalid game config TOML (unknown keys, wrong types, or syntax): {err}"),
            )
        })
    }

    /// Load sidecar TOML from disk.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, GameError> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path).map_err(|err| {
            GameError::new(
                path.display().to_string(),
                format!("cannot read game config file: {err}"),
            )
        })?;
        Self::from_toml_str(&source)
            .map_err(|err| GameError::new(err.path, format!("{}: {}", path.display(), err.message)))
    }

    pub fn to_toml_string(&self) -> Result<String, GameError> {
        toml::to_string_pretty(self).map_err(|err| {
            GameError::new(String::new(), format!("cannot serialize game config: {err}"))
        })
    }

    pub fn resolve_target(&self, scenario: &Scenario) -> Result<u32, GameError> {
        self.controls.resolve_target(scenario)
    }

    /// Validate all fields against the scenario.
    pub fn validate(&self, scenario: &Scenario) -> Result<(), GameError> {
        self.controls.validate(scenario)?;
        if let Some(objective) = &self.objective {
            objective.validate()?;
        }
        Ok(())
    }
}
