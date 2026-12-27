//! Data-driven scenario definitions: the single source of truth an LLM/editor edits.
//!
//! A `Scenario` describes the world in TOML:
//! - global `seed`, `fixed_dt`, `half_extent`;
//! - `[kinds.<name>]` entity kinds and their parameter definitions (defaults/ranges/units);
//! - `[[entities]]` explicit entities (kind + position + optional velocity + params);
//! - `[[spawn]]` bulk spawn rules (kind + count + region + distribution + param ranges)
//!   that expand deterministically from the scenario seed.
//!
//! Unknown keys are rejected at parse time (`deny_unknown_fields`); semantic problems
//! (unknown kind/param, out-of-range value, bad region) are reported by [`Scenario::validate`]
//! with the exact field path, the problem, and the expected value/range.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use glam::Vec3;
use hecs::World;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::rng::DeterministicRng;
use crate::sim::{SimConfig, Simulation};

/// Maximum number of entities (explicit + spawned) a scenario may produce.
pub const MAX_ENTITIES: u32 = 16_384;
/// Maximum `count` for one spawn rule.
pub const MAX_SPAWN_COUNT: u32 = 16_384;
/// Maximum `half_extent` of the cubic world box.
pub const MAX_HALF_EXTENT: f32 = 100.0;
/// Largest allowed fixed timestep (seconds).
pub const MAX_FIXED_DT: f32 = 1.0;
/// Largest allowed assertion check step (prevents runaway evaluation).
pub const MAX_ASSERT_STEP: u64 = 1_000_000;
/// Behavior id for bouncing bodies (elastic reflection, no gravity/collisions).
pub const BEHAVIOR_BOUNCE: &str = "bounce";
/// Behavior id for physics spheres (gravity, damping, restitution, sphere collisions).
pub const BEHAVIOR_PHYSICS: &str = "physics";
/// Behavior id for immovable collider spheres (infinite mass, zero velocity).
pub const BEHAVIOR_STATIC: &str = "static";
/// Default gravity when a scenario does not set `gravity` (world units/s^2).
pub const DEFAULT_GRAVITY: [f32; 3] = [0.0, -9.81, 0.0];
/// Default restitution (bounce factor) when a scenario does not set `restitution`.
pub const DEFAULT_RESTITUTION: f32 = 0.8;
/// Default friction coefficient when a scenario does not set `friction`.
pub const DEFAULT_FRICTION: f32 = 0.0;
/// Largest allowed friction/restitution-style coefficient (`0..=1`).
pub const MAX_FRICTION: f32 = 1.0;
/// Largest allowed physics substeps per fixed timestep.
pub const MAX_SUBSTEPS: u32 = 16;
/// Largest allowed absolute gravity component.
pub const MAX_GRAVITY: f32 = 100.0;
/// Largest allowed damping coefficient (1/s).
pub const MAX_DAMPING: f32 = 10.0;

fn is_default_gravity(g: &[f32; 3]) -> bool {
    *g == DEFAULT_GRAVITY
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

fn is_default_restitution(v: &f32) -> bool {
    *v == DEFAULT_RESTITUTION
}

fn is_one_u32(v: &u32) -> bool {
    *v == 1
}

/// One validation / load problem, with a TOML-ish field path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenarioError {
    /// Dotted/indexed field path, e.g. `entities[2].params.size` or `spawn[0].region.min`.
    pub path: String,
    /// What is wrong and what was expected.
    pub message: String,
}

impl ScenarioError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

impl std::error::Error for ScenarioError {}

/// Parameter value type. Currently only `f32`; kept explicit for schema/tooling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamType {
    F32,
}

impl fmt::Display for ParamType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamType::F32 => write!(f, "f32"),
        }
    }
}

/// One parameter definition on an entity kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    #[serde(rename = "type")]
    pub ty: ParamType,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// Built-in behavior selector for an entity kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Behavior {
    /// Legacy particle: linear motion, elastic box reflection, no gravity/collisions.
    Bounce,
    /// Physics body: sphere collider by default, or AABB box collider for
    /// `shape = "box"|"cube"`; gravity, damping, restitution, friction,
    /// sphere/AABB collisions and box walls. `size` is radius / half-extent.
    Physics,
    /// Static collider: immovable (infinite mass, zero velocity). AABB box
    /// collider for `shape = "box"|"cube"`, otherwise a sphere collider; `size`
    /// is radius / half-extent.
    Static,
}

impl Behavior {
    pub fn as_str(self) -> &'static str {
        match self {
            Behavior::Bounce => BEHAVIOR_BOUNCE,
            Behavior::Physics => BEHAVIOR_PHYSICS,
            Behavior::Static => BEHAVIOR_STATIC,
        }
    }

    /// Default shape hint for kinds with this behavior (`shape` unset).
    pub fn default_shape(self) -> Shape {
        match self {
            Behavior::Bounce => Shape::Cube,
            Behavior::Physics => Shape::Icosahedron,
            Behavior::Static => Shape::Box,
        }
    }
}

/// Shape hint for rendering and colliders. Not purely metadata:
/// - `box` / `cube` select axis-aligned box (AABB, half-extent = `size`)
///   colliders for `physics` (dynamic) and `static` bodies, which changes
///   collisions, trajectories and state hashes;
/// - every other shape is visual-only metadata and uses sphere colliders for
///   `physics`/`static` bodies (`bounce` particles ignore `shape`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Sphere,
    Box,
    Cube,
    Octahedron,
    Cylinder,
    Cone,
    Capsule,
    Torus,
    Icosahedron,
    Dodecahedron,
    Pyramid,
    /// Unrecognized string preserved so `Scenario::validate` can report the
    /// exact `kinds.<name>.shape` field path.
    Unknown(String),
}

impl Shape {
    /// Canonical shape names accepted in scenario TOML.
    pub const ALL: [&'static str; 11] = [
        "sphere",
        "box",
        "cube",
        "octahedron",
        "cylinder",
        "cone",
        "capsule",
        "torus",
        "icosahedron",
        "dodecahedron",
        "pyramid",
    ];

    pub fn as_str(&self) -> &str {
        match self {
            Shape::Sphere => "sphere",
            Shape::Box => "box",
            Shape::Cube => "cube",
            Shape::Octahedron => "octahedron",
            Shape::Cylinder => "cylinder",
            Shape::Cone => "cone",
            Shape::Capsule => "capsule",
            Shape::Torus => "torus",
            Shape::Icosahedron => "icosahedron",
            Shape::Dodecahedron => "dodecahedron",
            Shape::Pyramid => "pyramid",
            Shape::Unknown(s) => s.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "sphere" => Shape::Sphere,
            "box" => Shape::Box,
            "cube" => Shape::Cube,
            "octahedron" => Shape::Octahedron,
            "cylinder" => Shape::Cylinder,
            "cone" => Shape::Cone,
            "capsule" => Shape::Capsule,
            "torus" => Shape::Torus,
            "icosahedron" => Shape::Icosahedron,
            "dodecahedron" => Shape::Dodecahedron,
            "pyramid" => Shape::Pyramid,
            _ => return None,
        })
    }

    pub fn is_valid(&self) -> bool {
        !matches!(self, Shape::Unknown(_))
    }
}

impl Serialize for Shape {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Shape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Shape::parse(&s).unwrap_or(Shape::Unknown(s)))
    }
}

/// Maximum chars of an entity display name.
pub const MAX_ENTITY_NAME_LEN: usize = 64;
/// Maximum tags per explicit entity.
pub const MAX_ENTITY_TAGS: usize = 16;
/// Maximum chars per entity tag.
pub const MAX_ENTITY_TAG_LEN: usize = 32;

/// Maximum number of entity groups (`[[groups]]`) per scenario.
pub const MAX_GROUPS: usize = 1024;
/// Maximum characters in a group name.
pub const MAX_GROUP_NAME_LEN: usize = 64;

/// Maximum number of named debug/teleport waypoints (`[[locations]]`) per scenario.
pub const MAX_LOCATIONS: usize = 1024;
/// Maximum characters in a location name.
pub const MAX_LOCATION_NAME_LEN: usize = 64;

/// A named, visual/outliner grouping of explicit entity indices. Groups are
/// ignored by simulation/build/state hashes and are not part of simulation state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupDef {
    pub name: String,
    /// Indices into `Scenario::entities` (explicit entities only, not spawned ones).
    pub entities: Vec<usize>,
}

/// A named debug/teleport waypoint (serialized as `[[locations]]`). Locations
/// are engine-core metadata: ignored by simulation/build/state hashes and not
/// part of simulation state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocationDef {
    pub name: String,
    /// World position `[x, y, z]`, each coordinate within `±half_extent`.
    pub position: [f32; 3],
    /// Optional facing yaw in degrees (omitted/`None` means 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f32>,
}

/// An entity kind: a behavior, optional shape hint (collider + visual), and
/// parameter definitions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindDef {
    pub behavior: Behavior,
    /// Optional shape hint (see [`Shape::ALL`]): `box`/`cube` select AABB
    /// colliders for `physics`/`static` bodies (affecting simulation/hashes);
    /// other shapes are visual-only with sphere colliders. Falls back to the
    /// behavior default when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
    /// Optional visual asset name from `assets/manifest.json` (e.g. `runner`,
    /// `crate`, `crate_rounded`, `box_big`, `ramp_wedge`). Visual-only
    /// metadata: ignored by physics/colliders/rendering fallback logic here
    /// and not part of simulation state/hashes. Allowed chars: lowercase
    /// letters, digits, `_ - / .` (non-empty, no whitespace/dot segments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, ParamDef>,
}

impl KindDef {
    /// Effective shape: explicit `shape` or the behavior default.
    pub fn effective_shape(&self) -> Shape {
        self.shape
            .clone()
            .unwrap_or_else(|| self.behavior.default_shape())
    }

    /// Effective visual asset binding: explicit `asset` name if set.
    pub fn effective_asset(&self) -> Option<&str> {
        self.asset.as_deref()
    }
}

/// Component/kind registry built into `engine-core`. Scenarios may add kinds or
/// override parameters of these built-in kinds.
pub fn builtin_kinds() -> BTreeMap<String, KindDef> {
    let mut kinds = BTreeMap::new();
    let mut params = BTreeMap::new();
    params.insert(
        "size".to_string(),
        ParamDef {
            ty: ParamType::F32,
            default: 0.045,
            min: 0.005,
            max: 0.25,
            unit: Some("world units".to_string()),
        },
    );
    params.insert(
        "speed".to_string(),
        ParamDef {
            ty: ParamType::F32,
            default: 0.6,
            min: 0.0,
            max: 10.0,
            unit: Some("world units/s".to_string()),
        },
    );
    kinds.insert(
        "particle".to_string(),
        KindDef {
            behavior: Behavior::Bounce,
            shape: None,
            asset: None,
            params,
        },
    );
    let mut ball_params = BTreeMap::new();
    ball_params.insert(
        "size".to_string(),
        ParamDef {
            ty: ParamType::F32,
            default: 0.05,
            min: 0.005,
            max: 0.25,
            unit: Some("world units".to_string()),
        },
    );
    ball_params.insert(
        "speed".to_string(),
        ParamDef {
            ty: ParamType::F32,
            default: 0.5,
            min: 0.0,
            max: 10.0,
            unit: Some("world units/s".to_string()),
        },
    );
    kinds.insert(
        "ball".to_string(),
        KindDef {
            behavior: Behavior::Physics,
            shape: None,
            asset: None,
            params: ball_params,
        },
    );
    let mut obstacle_params = BTreeMap::new();
    obstacle_params.insert(
        "size".to_string(),
        ParamDef {
            ty: ParamType::F32,
            default: 0.15,
            min: 0.005,
            max: 1.0,
            unit: Some("world units".to_string()),
        },
    );
    kinds.insert(
        "obstacle".to_string(),
        KindDef {
            behavior: Behavior::Static,
            shape: None,
            asset: None,
            params: obstacle_params,
        },
    );
    kinds
}

/// Parameter names supported by each built-in behavior.
pub fn behavior_params(behavior: Behavior) -> &'static [&'static str] {
    match behavior {
        Behavior::Bounce => &["size", "speed"],
        Behavior::Physics => &["size", "speed", "friction", "restitution", "damping", "collider_height"],
        Behavior::Static => &[
            "size",
            "friction",
            "restitution",
            "mud_speed_factor",
            "seesaw_half_length",
            "seesaw_half_width",
            "seesaw_thickness",
            "seesaw_pivot_height",
            "seesaw_max_tilt_deg",
            "seesaw_tilt_speed_deg",
        ],
    }
}

/// Default visual Euler rotation in degrees for explicit entities.
pub const DEFAULT_ENTITY_ROTATION: [f32; 3] = [0.0, 0.0, 0.0];
/// Minimum allowed visual rotation component (degrees).
pub const MIN_ENTITY_ROTATION_DEG: f32 = -360.0;
/// Maximum allowed visual rotation component (degrees).
pub const MAX_ENTITY_ROTATION_DEG: f32 = 360.0;

fn default_entity_rotation() -> [f32; 3] {
    DEFAULT_ENTITY_ROTATION
}

fn is_zero_rotation(r: &[f32; 3]) -> bool {
    *r == DEFAULT_ENTITY_ROTATION
}

/// Maximum number of collider boxes on one explicit static entity.
pub const MAX_COLLIDER_BOXES: usize = 64;

/// One axis-aligned box of a multi-box static collider, relative to the owning
/// entity's `position` (box center = `entity.position + center`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColliderBox {
    /// Box center offset from the entity position.
    pub center: [f32; 3],
    /// Positive finite box half-extents `[hx, hy, hz]`.
    pub half_extents: [f32; 3],
}

/// Uphill direction of a static ramp collider in the horizontal plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RampAxis {
    #[serde(rename = "x")]
    X,
    #[serde(rename = "-x")]
    NegX,
    #[serde(rename = "z")]
    Z,
    #[serde(rename = "-z")]
    NegZ,
}

impl RampAxis {
    pub fn as_str(self) -> &'static str {
        match self {
            RampAxis::X => "x",
            RampAxis::NegX => "-x",
            RampAxis::Z => "z",
            RampAxis::NegZ => "-z",
        }
    }
    /// Horizontal unit vector of the uphill direction `[x, z]`.
    pub fn uphill(self) -> [f32; 2] {
        match self {
            RampAxis::X => [1.0, 0.0],
            RampAxis::NegX => [-1.0, 0.0],
            RampAxis::Z => [0.0, 1.0],
            RampAxis::NegZ => [0.0, -1.0],
        }
    }
}

/// Optional static sloped ramp collider attached to an explicit entity.
/// Footprint is centered on `entity.position` in the horizontal plane; the base
/// starts at the entity base (`position.y - size`) and rises `height` over
/// `length` along `axis`; `width` is across the perpendicular horizontal axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColliderRamp {
    pub axis: RampAxis,
    pub width: f32,
    pub length: f32,
    pub height: f32,
}

/// Static curved-wall arc collider: vertical cylindrical shell segment centered
/// horizontally on the entity position, base at `position.y - size`, angles in
/// degrees measured from +X toward +Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColliderArc {
    pub radius: f32,
    pub thickness: f32,
    pub height: f32,
    pub start_angle: f32,
    pub arc_deg: f32,
}

/// Conveyor belt top-surface field on a static box entity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConveyorDef {
    pub dir: ConveyorDir,
    pub speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConveyorDir {
    #[serde(rename = "+z")]
    PlusZ,
    #[serde(rename = "-z")]
    MinusZ,
    #[serde(rename = "+x")]
    PlusX,
    #[serde(rename = "-x")]
    MinusX,
}

impl ConveyorDir {
    pub fn as_str(self) -> &'static str {
        match self {
            ConveyorDir::PlusZ => "+z",
            ConveyorDir::MinusZ => "-z",
            ConveyorDir::PlusX => "+x",
            ConveyorDir::MinusX => "-x",
        }
    }
    pub fn vec(self) -> [f32; 2] {
        match self {
            ConveyorDir::PlusZ => [0.0, 1.0],
            ConveyorDir::MinusZ => [0.0, -1.0],
            ConveyorDir::PlusX => [1.0, 0.0],
            ConveyorDir::MinusX => [-1.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoorOpen {
    Swing,
    Slide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorDef {
    pub open: DoorOpen,
    /// Toggle open/closed via the player's interact key when in reach.
    #[serde(default)]
    pub interact: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElevatorMode {
    #[default]
    #[serde(rename = "pingpong")]
    PingPong,
    #[serde(rename = "loop")]
    Loop,
}

/// Kinematic elevator / moving platform on a static entity, along `axis`
/// (`x`, `y` or `z`): deterministic motion, riders carried.
/// Internal pivot-plank parameters derived from kind params (`seesaw_*`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PivotDef {
    pub(crate) half_length: f32,
    pub(crate) half_width: f32,
    pub(crate) thickness: f32,
    pub(crate) pivot_height: f32,
    pub(crate) max_tilt: f32,
    pub(crate) tilt_speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevatorDef {
    pub axis: Axis,
    pub range: f32,
    pub speed: f32,
    #[serde(default)]
    pub mode: ElevatorMode,
    #[serde(default)]
    pub phase: f32,
}

/// An explicit entity placed in the scenario.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityDef {
    pub kind: String,
    /// World position `[x, y, z]`, inside `±(half_extent - size)`.
    pub position: [f32; 3],
    /// Initial velocity; when omitted, a deterministic random direction at the
    /// kind's `speed` parameter is generated from the scenario RNG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<[f32; 3]>,
    /// Visual-only Euler rotation in degrees `[rx, ry, rz]` (default `[0, 0, 0]`,
    /// each in `-360..=360`). Ignored by physics/colliders/AABB and not part of
    /// the simulation state/hash.
    #[serde(default = "default_entity_rotation", skip_serializing_if = "is_zero_rotation")]
    pub rotation: [f32; 3],
    /// Per-entity parameter overrides (must be declared by the kind).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, f32>,
    /// Optional visual/outliner entity name (hash-neutral metadata).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional visual/outliner tags (hash-neutral metadata).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional multi-box static collider (max [`MAX_COLLIDER_BOXES`] boxes).
    /// Requires the entity's kind to have `behavior = "static"`; boxes are
    /// relative to `position` and replace the single base collider. Union of
    /// AABBs used for swept/discrete collisions; deterministic declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collider_boxes: Vec<ColliderBox>,
    /// Optional static sloped ramp collider (replaces the base collider; may
    /// also coexist with `collider_boxes` as additional static colliders).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collider_ramp: Option<ColliderRamp>,
    /// Optional static curved arc wall collider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collider_arc: Option<ColliderArc>,
    /// Optional conveyor surface on a static box entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conveyor: Option<ConveyorDef>,
    /// Button pressure-plate link to a door (`<index|name>` or `door:<index|name>`).
    #[serde(default, alias = "trigger", skip_serializing_if = "Option::is_none")]
    pub trigger_door: Option<String>,
    /// Door behavior on a static door entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<DoorDef>,
    /// Kinematic elevator platform on a static entity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevator: Option<ElevatorDef>,
}

impl EntityDef {
    /// Visual Euler rotation in degrees (visual-only metadata; ignored by the
    /// simulation and its state hash).
    pub fn rotation(&self) -> [f32; 3] {
        self.rotation
    }

    /// Optional display name (visual/outliner metadata, hash-neutral).
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Visual/outliner tags (hash-neutral metadata).
    pub fn tags(&self) -> &[String] {
        &self.tags
    }
}

/// A spawn region. Internally tagged by `type`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Region {
    /// Axis-aligned box: `min`/`max` are `[x, y, z]` corners, within `±half_extent`.
    Box {
        min: [f32; 3],
        max: [f32; 3],
    },
    /// Axis-aligned plane: `axis` is the fixed axis (`x`/`y`/`z`) at coordinate
    /// `at`; `u` spans the first remaining axis and `v` the second (x→y→z order).
    Plane {
        axis: Axis,
        at: f32,
        u: [f32; 2],
        v: [f32; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    Z,
}

/// How points are placed inside a spawn region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Distribution {
    /// Uniform random inside the region (deterministic RNG from the scenario seed).
    Uniform,
    /// Evenly spaced lattice filling the region (no RNG consumed for positions).
    Grid,
}

impl Default for Distribution {
    fn default() -> Self {
        Distribution::Uniform
    }
}

/// A per-kind parameter value for a spawn rule: either a fixed value or a
/// deterministic uniform range sampled per spawned entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamRange {
    Fixed(f32),
    Range { min: f32, max: f32 },
}

impl ParamRange {
    pub fn bounds(&self) -> (f32, f32) {
        match self {
            ParamRange::Fixed(v) => (*v, *v),
            ParamRange::Range { min, max } => (*min, *max),
        }
    }
}

/// Bulk spawn rule: expand `count` entities of `kind` in `region`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpawnRule {
    pub kind: String,
    pub count: u32,
    pub region: Region,
    #[serde(default)]
    pub distribution: Distribution,
    /// Parameter overrides (fixed or range) applied to spawned entities.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, ParamRange>,
}

/// The value source an assertion checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertTarget {
    /// Number of entities in the live world.
    EntityCount,
    /// Mean speed over all entities (`SimStats::mean_speed`).
    MeanSpeed,
    /// Maximum entity speed.
    MaxSpeed,
    /// Minimum entity speed.
    MinSpeed,
    /// One scalar field of one entity (`entity` + `field` required).
    Entity,
    /// Deterministic 64-bit state hash as 16 hex digits (`hash` required).
    StateHash,
}

impl AssertTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            AssertTarget::EntityCount => "entity_count",
            AssertTarget::MeanSpeed => "mean_speed",
            AssertTarget::MaxSpeed => "max_speed",
            AssertTarget::MinSpeed => "min_speed",
            AssertTarget::Entity => "entity",
            AssertTarget::StateHash => "state_hash",
        }
    }
}

/// Comparison applied by an assertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// Inclusive range `min <= actual <= max`.
    Between,
}

impl AssertOp {
    pub fn as_str(self) -> &'static str {
        match self {
            AssertOp::Eq => "eq",
            AssertOp::Ne => "ne",
            AssertOp::Lt => "lt",
            AssertOp::Le => "le",
            AssertOp::Gt => "gt",
            AssertOp::Ge => "ge",
            AssertOp::Between => "between",
        }
    }
}

/// Entity fields accepted by `target = "entity"`.
pub const ASSERT_ENTITY_FIELDS: [&str; 11] = [
    "position.x",
    "position.y",
    "position.z",
    "velocity.x",
    "velocity.y",
    "velocity.z",
    "speed",
    "size",
    "param.size",
    "param.speed",
    "id",
];

/// One declarative assertion, serialized as `[[asserts]]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertDef {
    /// Simulation tick at which the assertion is checked (stepped to; default 0).
    #[serde(default)]
    pub step: u64,
    pub target: AssertTarget,
    /// Entity id for `target = "entity"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<u32>,
    /// Field selector for `target = "entity"` (see [`ASSERT_ENTITY_FIELDS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub op: AssertOp,
    /// Expected value for numeric targets with `op != "between"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
    /// Inclusive range bounds for `op = "between"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    /// Expected state hash (hex, optional `0x`) for `target = "state_hash"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// Parse a state hash string (`"77dc..."` or `"0x77dc..."`) into `u64`.
pub fn parse_state_hash(text: &str) -> Option<u64> {
    let t = text.trim();
    let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// Maximum number of `extends` hops when resolving a scenario chain.
pub const MAX_EXTENDS_DEPTH: u32 = 16;

/// A complete scenario definition (TOML round-trippable).
///
/// A scenario file may set top-level `extends = "base.toml"` to compose from a base
/// scenario (resolved relative to the extending file on [`Scenario::load`]). Merge rules:
/// - `seed`, `fixed_dt`, `half_extent`: inherited from base unless set in child;
/// - `entities`, `spawn_rules` (`[[spawn]]`), `asserts` (`[[asserts]]`): base entries
///   followed by child entries appended;
/// - `kinds`: merged per kind and per parameter (child overrides matching kinds/params
///   and adds new ones).
///
/// `Scenario::load` returns the resolved merged scenario and keeps `extends` so `save`
/// writes the small variant delta (with `extends`) rather than a forked copy.
/// `Scenario::from_toml_str` cannot resolve relative `extends`; use
/// [`Scenario::from_toml_str_with_base`] for pathless sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Scenario {
    /// Optional path to a base scenario file, relative to this scenario's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    pub seed: u64,
    /// Fixed simulation timestep in seconds, `(0, 1]`.
    pub fixed_dt: f32,
    /// Half-extent of the cubic world box, `(0, 100]`. Walls are at `±half_extent`.
    pub half_extent: f32,
    /// Gravity vector applied to `physics` bodies (world units/s^2); default `[0, -9.81, 0]`.
    #[serde(skip_serializing_if = "is_default_gravity")]
    pub gravity: [f32; 3],
    /// Linear velocity damping coefficient (1/s, `0..=10`); default 0.
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub damping: f32,
    /// Wall/sphere restitution for `physics` bodies (`0..=1`); default 0.8.
    #[serde(skip_serializing_if = "is_default_restitution")]
    pub restitution: f32,
    /// Contact friction for `physics`/`static` bodies (`0..=1`); default 0 (frictionless).
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub friction: f32,
    /// Physics integration substeps per fixed timestep (`1..=16`); default 1.
    #[serde(skip_serializing_if = "is_one_u32")]
    pub substeps: u32,
    /// Extra kinds and overrides of built-in kinds, keyed by kind name.
    pub kinds: BTreeMap<String, KindDef>,
    /// Explicitly placed entities.
    pub entities: Vec<EntityDef>,
    /// Bulk spawn rules (serialized as `[[spawn]]`).
    #[serde(rename = "spawn")]
    pub spawn_rules: Vec<SpawnRule>,
    /// Declarative assertions checked by [`Scenario::evaluate_asserts`]
    /// (serialized as `[[asserts]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asserts: Vec<AssertDef>,
    /// Optional visual/outliner entity groups (serialized as `[[groups]]`;
    /// ignored by simulation and hash-neutral).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupDef>,
    /// Optional named debug/teleport waypoints (serialized as `[[locations]]`;
    /// metadata only, ignored by simulation and hash-neutral).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<LocationDef>,
    /// Resolved base scenario used to serialize only the child delta on `save`
    /// (hidden; not part of the TOML form).
    #[serde(skip)]
    base_snapshot: Option<Box<Scenario>>,
}

/// Raw scenario file shape: scalars are optional so inheritance from `extends` can
/// distinguish "omitted" from "set to the default value".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct ScenarioDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    extends: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fixed_dt: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    half_extent: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gravity: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    damping: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restitution: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    friction: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    substeps: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    kinds: BTreeMap<String, KindDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    entities: Vec<EntityDef>,
    #[serde(default, rename = "spawn", skip_serializing_if = "Vec::is_empty")]
    spawn_rules: Vec<SpawnRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    asserts: Vec<AssertDef>,
    /// Child groups appended after base groups on `extends` (duplicate names
    /// across merged groups are rejected during validation).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<GroupDef>,
    /// Child locations appended after base locations on `extends` (duplicate
    /// names across merged locations are rejected during validation).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    locations: Vec<LocationDef>,
}

impl Default for Scenario {
    fn default() -> Self {
        Self {
            extends: None,
            seed: 42,
            fixed_dt: 1.0 / 60.0,
            half_extent: 1.0,
            gravity: DEFAULT_GRAVITY,
            damping: 0.0,
            restitution: DEFAULT_RESTITUTION,
            friction: DEFAULT_FRICTION,
            substeps: 1,
            kinds: BTreeMap::new(),
            entities: Vec::new(),
            spawn_rules: Vec::new(),
            asserts: Vec::new(),
            groups: Vec::new(),
            locations: Vec::new(),
            base_snapshot: None,
        }
    }
}

impl Scenario {
    fn parse_delta(source: &str) -> Result<ScenarioDelta, ScenarioError> {
        toml::from_str(source).map_err(|err| {
            ScenarioError::new(
                String::new(),
                format!("invalid TOML (unknown keys, wrong types, or syntax): {err}"),
            )
        })
    }

    /// Parse from a TOML string (unknown keys rejected). If the TOML sets `extends`,
    /// this returns an error because relative base paths need a file context; use
    /// [`Scenario::load`] or [`Scenario::from_toml_str_with_base`] instead.
    pub fn from_toml_str(source: &str) -> Result<Self, ScenarioError> {
        let delta = Self::parse_delta(source)?;
        if let Some(rel) = &delta.extends {
            return Err(ScenarioError::new(
                "extends",
                format!(
                    "extends = \"{rel}\" cannot be resolved without a base directory; use Scenario::load(path) or Scenario::from_toml_str_with_base(source, base_dir)"
                ),
            ));
        }
        Ok(Self::apply_delta(Scenario::default(), delta, false))
    }

    /// Parse from a TOML string, resolving `extends` relative to `base_dir` (the
    /// directory of the extending source). `extends` chains in files are resolved the
    /// same way as [`Scenario::load`].
    pub fn from_toml_str_with_base(
        source: &str,
        base_dir: impl AsRef<Path>,
    ) -> Result<Self, ScenarioError> {
        let delta = Self::parse_delta(source)?;
        match delta.extends.clone() {
            None => Ok(Self::apply_delta(Scenario::default(), delta, false)),
            Some(rel) => {
                let p = Path::new(&rel);
                let base_path = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    base_dir.as_ref().join(p)
                };
                let base = Self::load_file_resolved(&base_path, &mut Vec::new(), 0)?;
                Ok(Self::apply_delta(base, delta, true))
            }
        }
    }

    /// Parse a scenario file from disk, resolving `extends` chains relative to each
    /// file. Missing base files, cycles, and chains deeper than
    /// [`MAX_EXTENDS_DEPTH`] are errors.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ScenarioError> {
        let path = path.as_ref();
        Self::load_file_resolved(path, &mut Vec::new(), 0)
    }

    /// Apply a raw scenario delta over a base scenario using the documented merge rules.
    fn apply_delta(base: Scenario, delta: ScenarioDelta, has_base: bool) -> Scenario {
        let base_snapshot = if has_base {
            Some(Box::new(base.clone()))
        } else {
            None
        };
        let mut out = Scenario {
            extends: delta.extends,
            seed: delta.seed.unwrap_or(base.seed),
            fixed_dt: delta.fixed_dt.unwrap_or(base.fixed_dt),
            half_extent: delta.half_extent.unwrap_or(base.half_extent),
            gravity: delta.gravity.unwrap_or(base.gravity),
            damping: delta.damping.unwrap_or(base.damping),
            restitution: delta.restitution.unwrap_or(base.restitution),
            friction: delta.friction.unwrap_or(base.friction),
            substeps: delta.substeps.unwrap_or(base.substeps),
            kinds: base.kinds,
            entities: base.entities,
            spawn_rules: base.spawn_rules,
            asserts: base.asserts,
            groups: base.groups,
            locations: base.locations,
            base_snapshot,
        };
        for (name, cdef) in delta.kinds {
            match out.kinds.get_mut(&name) {
                Some(existing) => {
                    existing.behavior = cdef.behavior;
                    if cdef.shape.is_some() {
                        existing.shape = cdef.shape;
                    }
                    if cdef.asset.is_some() {
                        existing.asset = cdef.asset;
                    }
                    for (pname, pdef) in cdef.params {
                        existing.params.insert(pname, pdef);
                    }
                }
                None => {
                    out.kinds.insert(name, cdef);
                }
            }
        }
        out.entities.extend(delta.entities);
        out.spawn_rules.extend(delta.spawn_rules);
        out.asserts.extend(delta.asserts);
        // Extends merge for groups: base groups followed by child groups.
        // Duplicate names across the merged list are caught by validate().
        out.groups.extend(delta.groups);
        // Extends merge for locations: base locations followed by child locations.
        // Duplicate names across the merged list are caught by validate().
        out.locations.extend(delta.locations);
        out
    }

    fn resolve_extends_path(child: &Path, rel: &str) -> PathBuf {
        let p = Path::new(rel);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            child
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .join(p)
        }
    }

    fn load_file_resolved(
        path: &Path,
        stack: &mut Vec<PathBuf>,
        depth: u32,
    ) -> Result<Self, ScenarioError> {
        if depth > MAX_EXTENDS_DEPTH {
            return Err(ScenarioError::new(
                "extends",
                format!(
                    "extends depth limit ({MAX_EXTENDS_DEPTH}) exceeded while loading {}",
                    path.display()
                ),
            ));
        }
        let canonical = std::fs::canonicalize(path).map_err(|err| {
            ScenarioError::new(
                path.display().to_string(),
                format!("cannot read scenario file: {err}"),
            )
        })?;
        if let Some(pos) = stack.iter().position(|p| p == &canonical) {
            let mut chain: Vec<String> = stack[pos..]
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            chain.push(canonical.display().to_string());
            return Err(ScenarioError::new(
                "extends",
                format!("extends cycle detected: {}", chain.join(" -> ")),
            ));
        }
        let source = std::fs::read_to_string(&canonical).map_err(|err| {
            ScenarioError::new(
                path.display().to_string(),
                format!("cannot read scenario file: {err}"),
            )
        })?;
        let delta = Self::parse_delta(&source)
            .map_err(|err| ScenarioError::new(err.path, format!("{}: {}", path.display(), err.message)))?;
        match delta.extends.clone() {
            None => Ok(Self::apply_delta(Scenario::default(), delta, false)),
            Some(rel) => {
                let base_path = Self::resolve_extends_path(path, &rel);
                stack.push(canonical);
                let base = Self::load_file_resolved(&base_path, stack, depth + 1);
                stack.pop();
                let base = base?;
                Ok(Self::apply_delta(base, delta, true))
            }
        }
    }

    /// Minimal child delta against the resolved base, when this scenario was loaded
    /// with `extends` and the merged lists still start with the base lists (the
    /// append-only merge shape). Returns `None` if a full snapshot must be written
    /// instead (e.g. inherited entries were removed or replaced).
    fn save_delta(&self) -> Option<ScenarioDelta> {
        let base = self.base_snapshot.as_deref()?;
        let extends = self.extends.clone()?;
        if !base.kinds.keys().all(|k| self.kinds.contains_key(k)) {
            return None;
        }
        if !self.entities.starts_with(&base.entities)
            || !self.spawn_rules.starts_with(&base.spawn_rules)
            || !self.asserts.starts_with(&base.asserts)
            || !self.groups.starts_with(&base.groups)
            || !self.locations.starts_with(&base.locations)
        {
            return None;
        }
        let mut d = ScenarioDelta {
            extends: Some(extends),
            ..Default::default()
        };
        if self.seed != base.seed {
            d.seed = Some(self.seed);
        }
        if self.fixed_dt != base.fixed_dt {
            d.fixed_dt = Some(self.fixed_dt);
        }
        if self.half_extent != base.half_extent {
            d.half_extent = Some(self.half_extent);
        }
        if self.gravity != base.gravity {
            d.gravity = Some(self.gravity);
        }
        if self.damping != base.damping {
            d.damping = Some(self.damping);
        }
        if self.restitution != base.restitution {
            d.restitution = Some(self.restitution);
        }
        if self.friction != base.friction {
            d.friction = Some(self.friction);
        }
        if self.substeps != base.substeps {
            d.substeps = Some(self.substeps);
        }
        for (k, v) in &self.kinds {
            if base.kinds.get(k) != Some(v) {
                d.kinds.insert(k.clone(), v.clone());
            }
        }
        d.entities = self.entities[base.entities.len()..].to_vec();
        d.spawn_rules = self.spawn_rules[base.spawn_rules.len()..].to_vec();
        d.asserts = self.asserts[base.asserts.len()..].to_vec();
        d.groups = self.groups[base.groups.len()..].to_vec();
        d.locations = self.locations[base.locations.len()..].to_vec();
        Some(d)
    }

    /// Serialize to TOML. A scenario loaded from an `extends` variant keeps the small
    /// variant shape (only `extends` + overrides/additions) when its merged lists
    /// still follow the base; otherwise a full standalone snapshot is written and
    /// `extends` is dropped so the reloaded state is unchanged.
    pub fn to_toml_string(&self) -> Result<String, ScenarioError> {
        if let Some(delta) = self.save_delta() {
            return toml::to_string_pretty(&delta).map_err(|err| {
                ScenarioError::new(String::new(), format!("cannot serialize: {err}"))
            });
        }
        let full;
        let target: &Scenario = if self.extends.is_some() {
            full = {
                let mut s = self.clone();
                s.extends = None;
                s.base_snapshot = None;
                s
            };
            &full
        } else {
            self
        };
        toml::to_string_pretty(target)
            .map_err(|err| ScenarioError::new(String::new(), format!("cannot serialize: {err}")))
    }

    /// Write the scenario as TOML to `path` (round-trips through [`Scenario::load`]).
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), ScenarioError> {
        let path = path.as_ref();
        let text = self.to_toml_string()?;
        std::fs::write(path, text).map_err(|err| {
            ScenarioError::new(
                path.display().to_string(),
                format!("cannot write scenario file: {err}"),
            )
        })
    }

    /// Effective kind table: built-in kinds merged with scenario-defined/overridden kinds.
    /// Scenario parameter definitions replace the built-in ones per parameter name.
    pub fn effective_kinds(&self) -> BTreeMap<String, KindDef> {
        let mut kinds = builtin_kinds();
        for (name, def) in &self.kinds {
            match kinds.get_mut(name) {
                Some(existing) => {
                    existing.behavior = def.behavior;
                    if def.shape.is_some() {
                        existing.shape = def.shape.clone();
                    }
                    if def.asset.is_some() {
                        existing.asset = def.asset.clone();
                    }
                    for (pname, pdef) in &def.params {
                        existing.params.insert(pname.clone(), pdef.clone());
                    }
                }
                None => {
                    kinds.insert(name.clone(), def.clone());
                }
            }
        }
        kinds
    }
}

/// Convenience free function equivalent to [`Scenario::load`].
pub fn load(path: impl AsRef<Path>) -> Result<Scenario, ScenarioError> {
    Scenario::load(path)
}

/// Convenience free function equivalent to [`Scenario::save`].
pub fn save(scenario: &Scenario, path: impl AsRef<Path>) -> Result<(), ScenarioError> {
    scenario.save(path)
}

// --- Validation -------------------------------------------------------------

fn check_finite(path: &str, v: f32, errors: &mut Vec<ScenarioError>) -> bool {
    if v.is_finite() {
        true
    } else {
        errors.push(ScenarioError::new(path, format!("value {v} must be a finite f32")));
        false
    }
}

fn check_range(
    path: &str,
    v: f32,
    lo: f32,
    hi: f32,
    unit: &str,
    errors: &mut Vec<ScenarioError>,
) -> bool {
    if !check_finite(path, v, errors) {
        return false;
    }
    if v < lo || v > hi {
        let suffix = if unit.is_empty() { String::new() } else { format!(" {unit}") };
        errors.push(ScenarioError::new(
            path,
            format!("value {v} is out of range; expected {lo}..={hi}{suffix}"),
        ));
        return false;
    }
    true
}

fn is_valid_asset(asset: &str) -> bool {
    !asset.is_empty()
        && asset.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || matches!(c, '_' | '-' | '/' | '.')
        })
        && !asset.contains("..")
        && !asset.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..")
}

fn validate_entity_name(name: &str) -> Result<(), String> {
    if name.trim() != name || name.is_empty() {
        return Err("name must be non-empty and trimmed (no leading/trailing whitespace)".into());
    }
    if name.chars().count() > MAX_ENTITY_NAME_LEN {
        return Err(format!("name is too long ({} chars); expected at most {MAX_ENTITY_NAME_LEN}", name.chars().count()));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("name must not contain control characters".into());
    }
    Ok(())
}

fn validate_entity_tags(tags: &[String]) -> Result<(), (usize, String)> {
    if tags.len() > MAX_ENTITY_TAGS {
        return Err((usize::MAX, format!("too many tags ({}); expected at most {MAX_ENTITY_TAGS}", tags.len())));
    }
    for (j, tag) in tags.iter().enumerate() {
        if tag.trim() != tag || tag.is_empty() {
            return Err((j, "tag must be non-empty and trimmed (no leading/trailing whitespace)".into()));
        }
        if tag.chars().count() > MAX_ENTITY_TAG_LEN {
            return Err((j, format!("tag is too long ({} chars); expected at most {MAX_ENTITY_TAG_LEN}", tag.chars().count())));
        }
        if tag.chars().any(|c| c.is_control()) {
            return Err((j, "tag must not contain control characters".into()));
        }
        if tags[..j].iter().any(|t| t == tag) {
            return Err((j, format!("duplicate tag '{tag}'; tags must be unique")));
        }
    }
    Ok(())
}

fn is_valid_group_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_GROUP_NAME_LEN
        && !name.chars().any(|c| c.is_control())
        && name == name.trim()
}

fn is_valid_location_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_LOCATION_NAME_LEN
        && !name.chars().any(|c| c.is_control())
        && name == name.trim()
}

fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
}

impl Scenario {
    /// Validate every field and return ALL issues (never stops at the first).
    /// Each error carries the dotted field path and what was expected.
    pub fn validate(&self) -> Vec<ScenarioError> {
        let mut errors = Vec::new();

        if let Some(ext) = &self.extends {
            if ext.trim().is_empty() {
                errors.push(ScenarioError::new(
                    "extends",
                    "extends must be a non-empty file path; expected e.g. \"base.toml\"",
                ));
            }
        }

        if !self.fixed_dt.is_finite() || self.fixed_dt <= 0.0 || self.fixed_dt > MAX_FIXED_DT {
            errors.push(ScenarioError::new(
                "fixed_dt",
                format!(
                    "value {} is out of range; expected a finite timestep in (0, {MAX_FIXED_DT}] s",
                    self.fixed_dt
                ),
            ));
        }
        check_range(
            "half_extent",
            self.half_extent,
            1.0e-3,
            MAX_HALF_EXTENT,
            "world units",
            &mut errors,
        );
        for (axis, &g) in self.gravity.iter().enumerate() {
            check_range(
                &format!("gravity[{axis}]"),
                g,
                -MAX_GRAVITY,
                MAX_GRAVITY,
                "world units/s^2",
                &mut errors,
            );
        }
        check_range("damping", self.damping, 0.0, MAX_DAMPING, "1/s", &mut errors);
        check_range("restitution", self.restitution, 0.0, 1.0, "", &mut errors);
        check_range("friction", self.friction, 0.0, MAX_FRICTION, "", &mut errors);
        if self.substeps < 1 || self.substeps > MAX_SUBSTEPS {
            errors.push(ScenarioError::new(
                "substeps",
                format!(
                    "value {} is out of range; expected 1..={MAX_SUBSTEPS}",
                    self.substeps
                ),
            ));
        }

        // Scenario-defined kinds / parameter definitions.
        for (name, def) in &self.kinds {
            if !is_valid_name(name) {
                errors.push(ScenarioError::new(
                    format!("kinds.{name}"),
                    "invalid kind name; expected lowercase letters, digits, underscore",
                ));
            }
            if let Some(shape) = &def.shape {
                if !shape.is_valid() {
                    errors.push(ScenarioError::new(
                        format!("kinds.{name}.shape"),
                        format!(
                            "unknown shape '{}'; expected one of: {}",
                            shape.as_str(),
                            Shape::ALL.join(", ")
                        ),
                    ));
                }
            }
            if let Some(asset) = &def.asset {
                if !is_valid_asset(asset) {
                    errors.push(ScenarioError::new(
                        format!("kinds.{name}.asset"),
                        format!(
                            "invalid asset '{}'; expected a non-empty asset name using lowercase letters, digits, '_', '-', '/', '.' (no whitespace or empty/./.. segments; e.g. \"runner\", \"crate_rounded\")",
                            asset
                        ),
                    ));
                }
            }
            let allowed = behavior_params(def.behavior);
            for (pname, pdef) in &def.params {
                let ppath = format!("kinds.{name}.params.{pname}");
                if !allowed.contains(&pname.as_str()) {
                    errors.push(ScenarioError::new(
                        &ppath,
                        format!(
                            "unknown parameter for behavior '{}'; expected one of: {}",
                            def.behavior.as_str(),
                            allowed.join(", ")
                        ),
                    ));
                    continue;
                }
                let ok_min = check_finite(&format!("{ppath}.min"), pdef.min, &mut errors);
                let ok_max = check_finite(&format!("{ppath}.max"), pdef.max, &mut errors);
                let ok_def = check_finite(&format!("{ppath}.default"), pdef.default, &mut errors);
                let bounds = match pname.as_str() {
                    "friction" | "restitution" => Some((0.0_f32, MAX_FRICTION)),
                    "damping" => Some((0.0, MAX_DAMPING)),
                    "collider_height" => Some((0.001_f32, 100.0)),
                    _ => None,
                };
                if let Some((lo, hi)) = bounds {
                    if ok_min && (pdef.min < lo || pdef.min > hi) {
                        errors.push(ScenarioError::new(
                            format!("{ppath}.min"),
                            format!(
                                "{pname} min {} is out of range; expected {lo}..={hi}",
                                pdef.min
                            ),
                        ));
                    }
                    if ok_max && (pdef.max < lo || pdef.max > hi) {
                        errors.push(ScenarioError::new(
                            format!("{ppath}.max"),
                            format!(
                                "{pname} max {} is out of range; expected {lo}..={hi}",
                                pdef.max
                            ),
                        ));
                    }
                }
                if ok_min && ok_max && pdef.min > pdef.max {
                    errors.push(ScenarioError::new(
                        format!("{ppath}.min"),
                        format!("min {} is greater than max {}; expected min <= max", pdef.min, pdef.max),
                    ));
                }
                if ok_def && ok_min && ok_max && (pdef.default < pdef.min || pdef.default > pdef.max) {
                    errors.push(ScenarioError::new(
                        format!("{ppath}.default"),
                        format!(
                            "default {} is outside [{}, {}]; expected default within min..=max",
                            pdef.default, pdef.min, pdef.max
                        ),
                    ));
                }
            }
        }

        // Visual/outliner entity groups (explicit entity indices only).
        if self.groups.len() > MAX_GROUPS {
            errors.push(ScenarioError::new(
                "groups",
                format!(
                    "too many groups ({}); expected at most {MAX_GROUPS}",
                    self.groups.len()
                ),
            ));
        }
        let mut group_names: BTreeMap<&str, usize> = BTreeMap::new();
        let mut entity_owner: Vec<Option<usize>> = vec![None; self.entities.len()];
        for (gi, group) in self.groups.iter().enumerate() {
            let base = format!("groups[{gi}]");
            if !is_valid_group_name(&group.name) {
                errors.push(ScenarioError::new(
                    format!("{base}.name"),
                    format!(
                        "invalid group name '{}'; expected a non-empty trimmed string of at most {MAX_GROUP_NAME_LEN} chars without control characters",
                        group.name
                    ),
                ));
            } else if let Some(prev) = group_names.get(group.name.as_str()) {
                errors.push(ScenarioError::new(
                    format!("{base}.name"),
                    format!(
                        "duplicate group name '{}'; already used by groups[{prev}] (names must be unique)",
                        group.name
                    ),
                ));
            } else {
                group_names.insert(group.name.as_str(), gi);
            }
            if group.entities.is_empty() {
                errors.push(ScenarioError::new(
                    format!("{base}.entities"),
                    "group must contain at least one entity index; expected a non-empty list",
                ));
            }
            for (pos, &entity) in group.entities.iter().enumerate() {
                let epath = format!("{base}.entities[{pos}]");
                if entity >= self.entities.len() {
                    errors.push(ScenarioError::new(
                        &epath,
                        format!(
                            "entity index {entity} out of range; expected 0..{} (explicit [[entities]] indices only)",
                            self.entities.len()
                        ),
                    ));
                } else if let Some(prev_group) = entity_owner[entity] {
                    errors.push(ScenarioError::new(
                        &epath,
                        format!(
                            "duplicate entity {entity}; already used in groups[{prev_group}] ('{}') — each entity may belong to at most one group",
                            self.groups[prev_group].name
                        ),
                    ));
                } else {
                    entity_owner[entity] = Some(gi);
                }
            }
        }

        let extent = if self.half_extent.is_finite() && self.half_extent > 0.0 {
            self.half_extent
        } else {
            1.0
        };

        // Named debug/teleport waypoints (metadata only).
        if self.locations.len() > MAX_LOCATIONS {
            errors.push(ScenarioError::new(
                "locations",
                format!(
                    "too many locations ({}); expected at most {MAX_LOCATIONS}",
                    self.locations.len()
                ),
            ));
        }
        let mut location_names: BTreeMap<&str, usize> = BTreeMap::new();
        for (li, loc) in self.locations.iter().enumerate() {
            let base = format!("locations[{li}]");
            if !is_valid_location_name(&loc.name) {
                errors.push(ScenarioError::new(
                    format!("{base}.name"),
                    format!(
                        "invalid location name '{}'; expected a non-empty trimmed string of at most {MAX_LOCATION_NAME_LEN} chars without control characters",
                        loc.name
                    ),
                ));
            } else if let Some(prev) = location_names.get(loc.name.as_str()) {
                errors.push(ScenarioError::new(
                    format!("{base}.name"),
                    format!(
                        "duplicate location name '{}'; already used by locations[{prev}] (names must be unique)",
                        loc.name
                    ),
                ));
            } else {
                location_names.insert(loc.name.as_str(), li);
            }
            for (axis, &c) in loc.position.iter().enumerate() {
                let p = format!("{base}.position[{axis}]");
                if check_finite(&p, c, &mut errors) && c.abs() > extent {
                    errors.push(ScenarioError::new(
                        &p,
                        format!(
                            "position coordinate {c} outside world box; expected within ±{extent} (half_extent {extent})"
                        ),
                    ));
                }
            }
            if let Some(yaw) = loc.yaw {
                check_finite(&format!("{base}.yaw"), yaw, &mut errors);
            }
        }

        let kinds = self.effective_kinds();

        // Explicit entities.
        for (i, ent) in self.entities.iter().enumerate() {
            let base = format!("entities[{i}]");
            let Some(kind) = kinds.get(&ent.kind) else {
                errors.push(ScenarioError::new(
                    format!("{base}.kind"),
                    format!(
                        "unknown kind '{}'; expected one of: {}",
                        ent.kind,
                        kinds.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                ));
                continue;
            };
            let size = entity_size(kind, &ent.params);
            let limit = (extent - size).max(0.0);
            for (axis, &c) in ent.position.iter().enumerate() {
                let p = format!("{base}.position[{axis}]");
                if check_finite(&p, c, &mut errors) && c.abs() > limit {
                    errors.push(ScenarioError::new(
                        &p,
                        format!(
                            "position coordinate {c} outside world box; expected within ±{limit} (half_extent {extent} minus size {size})"
                        ),
                    ));
                }
            }
            if let Some(vel) = &ent.velocity {
                for (axis, &c) in vel.iter().enumerate() {
                    check_finite(&format!("{base}.velocity[{axis}]"), c, &mut errors);
                }
                if kind.behavior == Behavior::Static && vel.iter().any(|c| *c != 0.0) {
                    errors.push(ScenarioError::new(
                        format!("{base}.velocity"),
                        "static entity is immovable; velocity must be omitted or [0, 0, 0]",
                    ));
                }
            }
            for (axis, &r) in ent.rotation.iter().enumerate() {
                check_range(
                    &format!("{base}.rotation[{axis}]"),
                    r,
                    MIN_ENTITY_ROTATION_DEG,
                    MAX_ENTITY_ROTATION_DEG,
                    "degrees",
                    &mut errors,
                );
            }
            if let Some(name) = &ent.name {
                if let Err(msg) = validate_entity_name(name) {
                    errors.push(ScenarioError::new(format!("{base}.name"), msg));
                }
            }
            if let Err((j, msg)) = validate_entity_tags(&ent.tags) {
                let p = if j == usize::MAX {
                    format!("{base}.tags")
                } else {
                    format!("{base}.tags[{j}]")
                };
                errors.push(ScenarioError::new(p, msg));
            }
            if !ent.collider_boxes.is_empty() {
                if kind.behavior != Behavior::Static {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_boxes"),
                        format!(
                            "collider_boxes requires a static kind; kind '{}' has behavior '{}'",
                            ent.kind,
                            kind.behavior.as_str()
                        ),
                    ));
                }
                if ent.collider_boxes.len() > MAX_COLLIDER_BOXES {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_boxes"),
                        format!(
                            "too many collider boxes ({}); expected at most {MAX_COLLIDER_BOXES}",
                            ent.collider_boxes.len()
                        ),
                    ));
                }
                for (bi, box_def) in ent.collider_boxes.iter().enumerate() {
                    for axis in 0..3 {
                        check_finite(
                            &format!("{base}.collider_boxes[{bi}].center[{axis}]"),
                            box_def.center[axis],
                            &mut errors,
                        );
                        let hp = format!("{base}.collider_boxes[{bi}].half_extents[{axis}]");
                        if check_finite(&hp, box_def.half_extents[axis], &mut errors)
                            && box_def.half_extents[axis] <= 0.0
                        {
                            errors.push(ScenarioError::new(
                                &hp,
                                format!(
                                    "value {} must be > 0; expected a positive finite half-extent",
                                    box_def.half_extents[axis]
                                ),
                            ));
                        }
                    }
                }
            }
            if let Some(ramp) = &ent.collider_ramp {
                if kind.behavior != Behavior::Static {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_ramp"),
                        format!(
                            "collider_ramp requires a static kind; kind '{}' has behavior '{}'",
                            ent.kind,
                            kind.behavior.as_str()
                        ),
                    ));
                }
                for (field, value) in [
                    ("width", ramp.width),
                    ("length", ramp.length),
                    ("height", ramp.height),
                ] {
                    let p = format!("{base}.collider_ramp.{field}");
                    if check_finite(&p, value, &mut errors) && value <= 0.0 {
                        errors.push(ScenarioError::new(
                            &p,
                            format!(
                                "value {value} must be > 0; expected a positive finite {field}"
                            ),
                        ));
                    }
                }
            }
            if let Some(arc) = &ent.collider_arc {
                if kind.behavior != Behavior::Static {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_arc"),
                        "collider_arc requires a static kind",
                    ));
                }
                for (field, value) in [
                    ("radius", arc.radius),
                    ("thickness", arc.thickness),
                    ("height", arc.height),
                    ("start_angle", arc.start_angle),
                    ("arc_deg", arc.arc_deg),
                ] {
                    let p = format!("{base}.collider_arc.{field}");
                    if !check_finite(&p, value, &mut errors) {
                        continue;
                    }
                    if field != "start_angle" && value <= 0.0 && !(field == "arc_deg") {
                        errors.push(ScenarioError::new(&p, format!("value {value} must be > 0")));
                    }
                }
                if arc.arc_deg.is_finite() && (arc.arc_deg <= 0.0 || arc.arc_deg > 360.0) {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_arc.arc_deg"),
                        format!("value {} out of range; expected (0, 360]", arc.arc_deg),
                    ));
                }
                if arc.radius.is_finite() && arc.thickness.is_finite() && arc.thickness >= 2.0 * arc.radius {
                    errors.push(ScenarioError::new(
                        format!("{base}.collider_arc.thickness"),
                        "thickness must be < 2*radius",
                    ));
                }
            }
            if let Some(c) = &ent.conveyor {
                if kind.behavior != Behavior::Static {
                    errors.push(ScenarioError::new(
                        format!("{base}.conveyor"),
                        "conveyor requires a static kind",
                    ));
                }
                let p = format!("{base}.conveyor.speed");
                if check_finite(&p, c.speed, &mut errors) && c.speed <= 0.0 {
                    errors.push(ScenarioError::new(&p, format!("value {} must be > 0", c.speed)));
                }
            }
            if ent.trigger_door.is_some() && kind.behavior != Behavior::Static {
                errors.push(ScenarioError::new(
                    format!("{base}.trigger_door"),
                    "trigger_door requires a static button entity",
                ));
            }
            if let Some(target) = &ent.trigger_door {
                let t = target.strip_prefix("door:").unwrap_or(target);
                let found = t.parse::<usize>().ok().filter(|i| *i < self.entities.len()).map(|i| &self.entities[i])
                    .or_else(|| self.entities.iter().find(|e| e.name.as_deref() == Some(t)));
                match found {
                    Some(d) if d.door.is_some() => {}
                    Some(_) => errors.push(ScenarioError::new(
                        format!("{base}.trigger_door"),
                        format!("target '{}' is not a door entity", target),
                    )),
                    None => errors.push(ScenarioError::new(
                        format!("{base}.trigger_door"),
                        format!("unknown door target '{}'; expected entity index or name", target),
                    )),
                }
            }
            if ent.door.is_some() && kind.behavior != Behavior::Static {
                errors.push(ScenarioError::new(
                    format!("{base}.door"),
                    "door requires a static kind",
                ));
            }
            if let Some(el) = &ent.elevator {
                if kind.behavior != Behavior::Static {
                    errors.push(ScenarioError::new(
                        format!("{base}.elevator"),
                        "elevator requires a static kind",
                    ));
                }
                for (field, value) in [("range", el.range), ("speed", el.speed)] {
                    let p = format!("{base}.elevator.{field}");
                    if check_finite(&p, value, &mut errors) && value <= 0.0 {
                        errors.push(ScenarioError::new(&p, format!("value {value} must be > 0")));
                    }
                }
                let pp = format!("{base}.elevator.phase");
                if check_finite(&pp, el.phase, &mut errors) && !(0.0..=1.0).contains(&el.phase) {
                    errors.push(ScenarioError::new(&pp, "phase must be within 0..=1"));
                }
            }
            check_params(kind, &ent.params, &format!("{base}.params"), &mut errors);
        }

        // Bulk spawn rules.
        let mut total: u64 = self.entities.len() as u64;
        for (i, rule) in self.spawn_rules.iter().enumerate() {
            let base = format!("spawn[{i}]");
            let Some(kind) = kinds.get(&rule.kind) else {
                errors.push(ScenarioError::new(
                    format!("{base}.kind"),
                    format!(
                        "unknown kind '{}'; expected one of: {}",
                        rule.kind,
                        kinds.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                ));
                continue;
            };
            if rule.count == 0 {
                errors.push(ScenarioError::new(
                    format!("{base}.count"),
                    format!("count 0 is invalid; expected 1..={MAX_SPAWN_COUNT}"),
                ));
            } else if rule.count > MAX_SPAWN_COUNT {
                errors.push(ScenarioError::new(
                    format!("{base}.count"),
                    format!("count {} exceeds limit; expected 1..={MAX_SPAWN_COUNT}", rule.count),
                ));
            }
            total += rule.count as u64;
            validate_region(&rule.region, extent, &format!("{base}.region"), &mut errors);
            for (pname, prange) in &rule.overrides {
                let ppath = format!("{base}.overrides.{pname}");
                let Some(pdef) = kind.params.get(pname) else {
                    errors.push(ScenarioError::new(
                        &ppath,
                        format!(
                            "unknown parameter for kind '{}'; expected one of: {}",
                            rule.kind,
                            kind.params.keys().cloned().collect::<Vec<_>>().join(", ")
                        ),
                    ));
                    continue;
                };
                let (lo, hi) = prange.bounds();
                let unit = pdef.unit.as_deref().unwrap_or("");
                if check_range(&ppath, lo, pdef.min, pdef.max, unit, &mut errors)
                    && check_range(&ppath, hi, pdef.min, pdef.max, unit, &mut errors)
                    && lo > hi
                {
                    errors.push(ScenarioError::new(
                        &ppath,
                        format!("range min {lo} is greater than max {hi}; expected min <= max"),
                    ));
                }
            }
        }
        if total > MAX_ENTITIES as u64 {
            errors.push(ScenarioError::new(
                "spawn",
                format!(
                    "total entity count {total} exceeds limit; expected at most {MAX_ENTITIES} (explicit {} + spawned {})",
                    self.entities.len(),
                    total - self.entities.len() as u64
                ),
            ));
        }

        // Declarative assertions.
        let built_total: u64 = self.entities.len() as u64
            + self
                .spawn_rules
                .iter()
                .map(|r| r.count as u64)
                .sum::<u64>();
        validate_asserts(&self.asserts, built_total, &mut errors);
        errors
    }
}

fn validate_asserts(asserts: &[AssertDef], total_entities: u64, errors: &mut Vec<ScenarioError>) {
    for (i, a) in asserts.iter().enumerate() {
        let base = format!("asserts[{i}]");
        if a.step > MAX_ASSERT_STEP {
            errors.push(ScenarioError::new(
                format!("{base}.step"),
                format!(
                    "step {} exceeds limit; expected 0..={MAX_ASSERT_STEP}",
                    a.step
                ),
            ));
        }

        if a.hash.is_some() && a.target != AssertTarget::StateHash {
            errors.push(ScenarioError::new(
                format!("{base}.hash"),
                format!(
                    "hash is only valid for target = \"state_hash\"; got target \"{}\"",
                    a.target.as_str()
                ),
            ));
        }
        if a.target != AssertTarget::Entity {
            if a.entity.is_some() {
                errors.push(ScenarioError::new(
                    format!("{base}.entity"),
                    format!(
                        "entity is only valid for target = \"entity\"; got target \"{}\"",
                        a.target.as_str()
                    ),
                ));
            }
            if a.field.is_some() {
                errors.push(ScenarioError::new(
                    format!("{base}.field"),
                    format!(
                        "field is only valid for target = \"entity\"; got target \"{}\"",
                        a.target.as_str()
                    ),
                ));
            }
        }

        match a.target {
            AssertTarget::StateHash => {
                if !matches!(a.op, AssertOp::Eq | AssertOp::Ne) {
                    errors.push(ScenarioError::new(
                        format!("{base}.op"),
                        format!(
                            "state_hash assertions support only op eq or ne; got \"{}\"",
                            a.op.as_str()
                        ),
                    ));
                }
                for (name, opt) in [("value", &a.value), ("min", &a.min), ("max", &a.max)] {
                    if opt.is_some() {
                        errors.push(ScenarioError::new(
                            format!("{base}.{name}"),
                            format!(
                                "{name} is numeric and not valid for target = \"state_hash\"; expected hash instead"
                            ),
                        ));
                    }
                }
                match &a.hash {
                    None => errors.push(ScenarioError::new(
                        format!("{base}.hash"),
                        "target = \"state_hash\" requires hash (16 hex digits, optional 0x prefix)",
                    )),
                    Some(h) => {
                        if parse_state_hash(h).is_none() {
                            errors.push(ScenarioError::new(
                                format!("{base}.hash"),
                                format!(
                                    "invalid state hash \"{h}\"; expected 16 hex digits (1..=16 hex chars, optional 0x)"
                                ),
                            ));
                        }
                    }
                }
            }
            target => {
                if target == AssertTarget::Entity {
                    match a.entity {
                        None => errors.push(ScenarioError::new(
                            format!("{base}.entity"),
                            "target = \"entity\" requires entity (entity id u32)",
                        )),
                        Some(id) => {
                            if id as u64 >= total_entities {
                                errors.push(ScenarioError::new(
                                    format!("{base}.entity"),
                                    format!(
                                        "entity id {id} is out of range; expected 0..{total_entities} (total entities in scenario)"
                                    ),
                                ));
                            }
                        }
                    }
                    match &a.field {
                        None => errors.push(ScenarioError::new(
                            format!("{base}.field"),
                            "target = \"entity\" requires field; expected one of: position.x, position.y, position.z, velocity.x, velocity.y, velocity.z, speed, size, param.size, param.speed, id",
                        )),
                        Some(f) => {
                            if !ASSERT_ENTITY_FIELDS.contains(&f.as_str()) {
                                errors.push(ScenarioError::new(
                                    format!("{base}.field"),
                                    format!(
                                        "unknown entity field '{f}'; expected one of: position.x, position.y, position.z, velocity.x, velocity.y, velocity.z, speed, size, param.size, param.speed, id"
                                    ),
                                ));
                            }
                        }
                    }
                }
                if a.op == AssertOp::Between {
                    if a.value.is_some() {
                        errors.push(ScenarioError::new(
                            format!("{base}.value"),
                            "value is not valid with op = \"between\"; expected min and max instead",
                        ));
                    }
                    let ok_min = a.min.is_some_and(|v| v.is_finite());
                    let ok_max = a.max.is_some_and(|v| v.is_finite());
                    if !ok_min {
                        errors.push(ScenarioError::new(
                            format!("{base}.min"),
                            "op = \"between\" requires a finite min",
                        ));
                    }
                    if !ok_max {
                        errors.push(ScenarioError::new(
                            format!("{base}.max"),
                            "op = \"between\" requires a finite max",
                        ));
                    }
                    if let (Some(lo), Some(hi)) = (a.min, a.max) {
                        if lo.is_finite() && hi.is_finite() && lo > hi {
                            errors.push(ScenarioError::new(
                                format!("{base}.min"),
                                format!("min {lo} is greater than max {hi}; expected min <= max"),
                            ));
                        }
                    }
                } else {
                    match a.value {
                        None => errors.push(ScenarioError::new(
                            format!("{base}.value"),
                            format!("op = \"{}\" requires a finite value", a.op.as_str()),
                        )),
                        Some(v) => {
                            if !v.is_finite() {
                                errors.push(ScenarioError::new(
                                    format!("{base}.value"),
                                    format!("value {v} must be a finite f32"),
                                ));
                            }
                        }
                    }
                    for (name, opt) in [("min", &a.min), ("max", &a.max)] {
                        if opt.is_some() {
                            errors.push(ScenarioError::new(
                                format!("{base}.{name}"),
                                format!(
                                    "{name} is only valid with op = \"between\"; expected value instead"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }
}

fn capsule_seg_enabled(kind: &KindDef, params: &BTreeMap<String, f32>) -> bool {
    params.contains_key("collider_height") || kind.params.contains_key("collider_height")
}

fn entity_size(kind: &KindDef, params: &BTreeMap<String, f32>) -> f32 {
    params
        .get("size")
        .copied()
        .or_else(|| kind.params.get("size").map(|p| p.default))
        .unwrap_or(0.05)
}

fn check_params(
    kind: &KindDef,
    params: &BTreeMap<String, f32>,
    base: &str,
    errors: &mut Vec<ScenarioError>,
) {
    for (pname, &value) in params {
        let ppath = format!("{base}.{pname}");
        let Some(pdef) = kind.params.get(pname) else {
            errors.push(ScenarioError::new(
                &ppath,
                format!(
                    "unknown parameter; expected one of: {}",
                    if kind.params.is_empty() {
                        "(none)".to_string()
                    } else {
                        kind.params.keys().cloned().collect::<Vec<_>>().join(", ")
                    }
                ),
            ));
            continue;
        };
        let unit = pdef.unit.as_deref().unwrap_or("");
        check_range(&ppath, value, pdef.min, pdef.max, unit, errors);
    }
}

fn validate_region(region: &Region, extent: f32, base: &str, errors: &mut Vec<ScenarioError>) {
    match region {
        Region::Box { min, max } => {
            for axis in 0..3 {
                let ppath = format!("{base}.min[{axis}]");
                check_range(&ppath, min[axis], -extent, extent, "world units", errors);
                let ppath = format!("{base}.max[{axis}]");
                check_range(&ppath, max[axis], -extent, extent, "world units", errors);
                if min[axis].is_finite() && max[axis].is_finite() && min[axis] > max[axis] {
                    errors.push(ScenarioError::new(
                        format!("{base}.min[{axis}]"),
                        format!(
                            "min {} is greater than max {}; expected min <= max",
                            min[axis], max[axis]
                        ),
                    ));
                }
            }
        }
        Region::Plane { axis, at, u, v } => {
            check_range(&format!("{base}.at"), *at, -extent, extent, "world units", errors);
            for (label, span) in [("u", u), ("v", v)] {
                let lo_path = format!("{base}.{label}[0]");
                let hi_path = format!("{base}.{label}[1]");
                let ok_lo = check_range(&lo_path, span[0], -extent, extent, "world units", errors);
                let ok_hi = check_range(&hi_path, span[1], -extent, extent, "world units", errors);
                if ok_lo && ok_hi && span[0] > span[1] {
                    errors.push(ScenarioError::new(
                        &lo_path,
                        format!("min {} is greater than max {}; expected min <= max", span[0], span[1]),
                    ));
                }
            }
            let _ = axis;
        }
    }
}

// --- Deterministic build ----------------------------------------------------

fn random_dir(rng: &mut DeterministicRng) -> Vec3 {
    loop {
        let v = Vec3::new(
            rng.range_f32(-1.0, 1.0),
            rng.range_f32(-1.0, 1.0),
            rng.range_f32(-1.0, 1.0),
        );
        if v.length_squared() > 1.0e-4 {
            return v.normalize();
        }
    }
}

fn plane_axes(axis: Axis) -> (usize, usize) {
    match axis {
        Axis::X => (1, 2),
        Axis::Y => (0, 2),
        Axis::Z => (0, 1),
    }
}

fn grid_counts(count: u32, dims: usize) -> Vec<u32> {
    // Deterministic lattice resolution: ceil(count^(1/dims)) per axis, then take
    // the first `count` cells in x-major order.
    let mut n = 1u32;
    while (n as u64).saturating_pow(dims as u32) < count as u64 && n < count {
        n += 1;
    }
    vec![n; dims]
}

fn sample_points(rule: &SpawnRule, rng: &mut DeterministicRng) -> Vec<[f32; 3]> {
    let count = rule.count as usize;
    let mut out = Vec::with_capacity(count);
    match (&rule.region, rule.distribution) {
        (
            Region::Box { min, max },
            Distribution::Uniform,
        ) => {
            for _ in 0..count {
                out.push([
                    rng.range_f32(min[0], max[0]),
                    rng.range_f32(min[1], max[1]),
                    rng.range_f32(min[2], max[2]),
                ]);
            }
        }
        (Region::Box { min, max }, Distribution::Grid) => {
            let n = grid_counts(rule.count, 3)[0];
            let (lo, hi) = (Vec3::from_array(*min), Vec3::from_array(*max));
            'outer: for ix in 0..n {
                for iy in 0..n {
                    for iz in 0..n {
                        if out.len() >= count {
                            break 'outer;
                        }
                        let t = Vec3::new(
                            (ix as f32 + 0.5) / n as f32,
                            (iy as f32 + 0.5) / n as f32,
                            (iz as f32 + 0.5) / n as f32,
                        );
                        out.push((lo + (hi - lo) * t).to_array());
                    }
                }
            }
        }
        (Region::Plane { axis, at, u, v }, Distribution::Uniform) => {
            let (ua, va) = plane_axes(*axis);
            let fixed = match axis {
                Axis::X => 0,
                Axis::Y => 1,
                Axis::Z => 2,
            };
            for _ in 0..count {
                let mut p = [0.0f32; 3];
                p[fixed] = *at;
                p[ua] = rng.range_f32(u[0], u[1]);
                p[va] = rng.range_f32(v[0], v[1]);
                out.push(p);
            }
        }
        (Region::Plane { axis, at, u, v }, Distribution::Grid) => {
            let (ua, va) = plane_axes(*axis);
            let fixed = match axis {
                Axis::X => 0,
                Axis::Y => 1,
                Axis::Z => 2,
            };
            let n = grid_counts(rule.count, 2)[0];
            'outer: for iu in 0..n {
                for iv in 0..n {
                    if out.len() >= count {
                        break 'outer;
                    }
                    let mut p = [0.0f32; 3];
                    p[fixed] = *at;
                    p[ua] = u[0] + (u[1] - u[0]) * ((iu as f32 + 0.5) / n as f32);
                    p[va] = v[0] + (v[1] - v[0]) * ((iv as f32 + 0.5) / n as f32);
                    out.push(p);
                }
            }
        }
    }
    out
}

impl Scenario {
    /// Deterministically build the simulation world from this scenario.
    /// Validates first; the same scenario + seed always yields the same state hash.
    pub fn build(&self) -> Result<Simulation, ScenarioError> {
        let errors = self.validate();
        if !errors.is_empty() {
            let joined = errors
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(ScenarioError::new(
                String::new(),
                format!("scenario invalid ({} issue(s)): {joined}", errors.len()),
            ));
        }
        let kinds = self.effective_kinds();
        let mut rng = DeterministicRng::new(self.seed);
        let mut world = World::new();
        let mut next_id = 0u32;

        let mut spawn_one = |world: &mut World,
                             kind: &KindDef,
                             pos: Vec3,
                             vel: Vec3,
                             params: &BTreeMap<String, f32>,
                             collider_boxes: Vec<ColliderBox>,
                             collider_ramp: Option<ColliderRamp>,
                             collider_arc: Option<ColliderArc>,
                             conveyor: Option<ConveyorDef>,
                             trigger_door: Option<String>,
                             door: Option<DoorDef>,
                             elevator: Option<ElevatorDef>| {
            let size = entity_size(kind, params);
            let param_or_default = |name: &str, scenario_default: f32, hi: f32| -> f32 {
                let v = match kind.params.get(name) {
                    Some(pdef) => params.get(name).copied().unwrap_or(pdef.default),
                    None => scenario_default,
                };
                v.clamp(0.0, hi)
            };
            let friction = param_or_default("friction", self.friction, MAX_FRICTION);
            let restitution = param_or_default("restitution", self.restitution, 1.0);
            let damping = param_or_default("damping", self.damping, MAX_DAMPING);
            let mud_speed_factor = if kind.behavior == Behavior::Static {
                kind.params.get("mud_speed_factor").map(|pdef| {
                    params
                        .get("mud_speed_factor")
                        .copied()
                        .unwrap_or(pdef.default)
                        .clamp(1.0e-4, 1.0)
                })
            } else {
                None
            };
            let pivot = if kind.behavior == Behavior::Static
                && kind.params.contains_key("seesaw_half_length")
            {
                let pval = |name: &str, default: f32| -> f32 {
                    params
                        .get(name)
                        .copied()
                        .or_else(|| kind.params.get(name).map(|p| p.default))
                        .unwrap_or(default)
                };
                Some(PivotDef {
                    half_length: pval("seesaw_half_length", 1.0).clamp(0.05, 5.0),
                    half_width: pval("seesaw_half_width", 0.25).clamp(0.05, 2.0),
                    thickness: pval("seesaw_thickness", 0.08).clamp(0.01, 1.0),
                    pivot_height: pval("seesaw_pivot_height", 0.225).clamp(0.05, 5.0),
                    max_tilt: pval("seesaw_max_tilt_deg", 15.0).clamp(0.0, 45.0).to_radians(),
                    tilt_speed: pval("seesaw_tilt_speed_deg", 90.0).clamp(0.0, 720.0).to_radians(),
                })
            } else {
                None
            };
            let id = next_id;
            next_id += 1;
            let shape = kind.effective_shape();
            let collider_height = params
                .get("collider_height")
                .copied()
                .or_else(|| kind.params.get("collider_height").map(|p| p.default));
            let capsule_seg = if kind.behavior == Behavior::Physics
                && !matches!(shape, Shape::Box | Shape::Cube)
                && capsule_seg_enabled(kind, params)
            {
                let h = collider_height.unwrap_or(size * 4.0);
                (h - 2.0 * size).max(0.0)
            } else {
                0.0
            };
            world.spawn((
                crate::sim::ParticleId(id),
                crate::sim::Position(pos),
                crate::sim::Velocity(vel),
                crate::sim::Body { size },
                crate::sim::Motion {
                    behavior: kind.behavior,
                    shape,
                    friction,
                    restitution,
                    damping,
                    collider_boxes,
                    collider_ramp,
                    collider_arc,
                    conveyor,
                    trigger_door,
                    door,
                    elevator,
                    mud_speed_factor,
                    pivot,
                    capsule_seg,
                },
            ));
        };

        for ent in &self.entities {
            let kind = &kinds[&ent.kind];
            let vel = if kind.behavior == Behavior::Static {
                Vec3::ZERO
            } else {
                let speed = ent
                    .params
                    .get("speed")
                    .copied()
                    .or_else(|| kind.params.get("speed").map(|p| p.default))
                    .unwrap_or(0.6);
                match ent.velocity {
                    Some(v) => Vec3::from_array(v),
                    None => random_dir(&mut rng) * speed,
                }
            };
            spawn_one(
                &mut world,
                kind,
                Vec3::from_array(ent.position),
                vel,
                &ent.params,
                ent.collider_boxes.clone(),
                ent.collider_ramp,
                ent.collider_arc,
                ent.conveyor,
                ent.trigger_door.clone(),
                ent.door,
                ent.elevator,
            );
        }

        for rule in &self.spawn_rules {
            let kind = &kinds[&rule.kind];
            let points = sample_points(rule, &mut rng);
            for p in points {
                let mut params = BTreeMap::new();
                let sample_param = |name: &str, rng: &mut DeterministicRng| -> Option<f32> {
                    let pdef = kind.params.get(name)?;
                    match rule.overrides.get(name) {
                        Some(ParamRange::Fixed(v)) => Some(*v),
                        Some(ParamRange::Range { min, max }) => Some(rng.range_f32(*min, *max)),
                        None => Some(pdef.default),
                    }
                };
                if let Some(v) = sample_param("size", &mut rng) {
                    params.insert("size".to_string(), v);
                }
                if let Some(v) = sample_param("friction", &mut rng) {
                    params.insert("friction".to_string(), v);
                }
                if let Some(v) = sample_param("restitution", &mut rng) {
                    params.insert("restitution".to_string(), v);
                }
                if let Some(v) = sample_param("damping", &mut rng) {
                    params.insert("damping".to_string(), v);
                }
                let vel = if kind.behavior == Behavior::Static {
                    Vec3::ZERO
                } else {
                    let speed = sample_param("speed", &mut rng).unwrap_or(0.6);
                    let dir = random_dir(&mut rng);
                    dir * speed
                };
                spawn_one(&mut world, kind, Vec3::from_array(p), vel, &params, Vec::new(), None, None, None, None, None, None);
            }
        }

        let total = next_id;
        let config = SimConfig {
            seed: self.seed,
            particle_count: total,
            fixed_dt: self.fixed_dt,
        };
        Ok(Simulation::from_scenario_parts(
            config,
            world,
            self.half_extent,
            self.gravity,
            self.damping,
            self.restitution,
            self.friction,
            self.substeps,
            rng,
            self.clone(),
        ))
    }
}

impl Simulation {
    /// Build a simulation from a scenario (validates; see [`Scenario::build`]).
    pub fn from_scenario(scenario: &Scenario) -> Result<Self, ScenarioError> {
        scenario.build()
    }
}

// --- Editing primitives (for visual editors; all validate; round-trip via save/load) ---

impl Scenario {
    /// Append an explicit entity of `kind` at `position`. Returns its index.
    pub fn add_entity(
        &mut self,
        kind: impl Into<String>,
        position: [f32; 3],
    ) -> Result<usize, ScenarioError> {
        let kind_name = kind.into();
        let kinds = self.effective_kinds();
        let Some(kdef) = kinds.get(&kind_name) else {
            return Err(ScenarioError::new(
                "kind",
                format!(
                    "unknown kind '{kind_name}'; expected one of: {}",
                    kinds.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        };
        let size = entity_size(kdef, &BTreeMap::new());
        let extent = if self.half_extent.is_finite() && self.half_extent > 0.0 {
            self.half_extent
        } else {
            1.0
        };
        let limit = (extent - size).max(0.0);
        for (axis, &c) in position.iter().enumerate() {
            if !c.is_finite() || c.abs() > limit {
                return Err(ScenarioError::new(
                    format!("position[{axis}]"),
                    format!("value {c} outside world box; expected finite within ±{limit}"),
                ));
            }
        }
        let idx = self.entities.len();
        self.entities.push(EntityDef {
            kind: kind_name,
            position,
            velocity: None,
            rotation: DEFAULT_ENTITY_ROTATION,
            params: BTreeMap::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
            name: None,
            tags: Vec::new(),
        });
        Ok(idx)
    }

    /// Remove the explicit entity at `index`, returning the removed definition.
    pub fn remove_entity(&mut self, index: usize) -> Result<EntityDef, ScenarioError> {
        if index >= self.entities.len() {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!(
                    "index out of range; expected 0..{}",
                    self.entities.len()
                ),
            ));
        }
        let removed = self.entities.remove(index);
        // Keep groups consistent: drop the removed entity, shift later entity
        // indices down by one, preserve member order, prune emptied groups.
        let groups = std::mem::take(&mut self.groups);
        let mut kept = Vec::with_capacity(groups.len());
        for mut group in groups {
            let mut members = Vec::with_capacity(group.entities.len());
            for e in group.entities {
                if e == index {
                    continue;
                }
                let shifted = if e > index { e - 1 } else { e };
                if !members.contains(&shifted) {
                    members.push(shifted);
                }
            }
            if !members.is_empty() {
                group.entities = members;
                kept.push(group);
            }
        }
        self.groups = kept;
        Ok(removed)
    }

    /// Set or clear the explicit entity's display name (validated). Pass `None`
    /// to clear. Name is visual/outliner metadata and hash-neutral.
    pub fn set_entity_name(
        &mut self,
        index: usize,
        name: Option<&str>,
    ) -> Result<(), ScenarioError> {
        let Some(ent) = self.entities.get_mut(index) else {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!("index out of range; expected 0..{}", self.entities.len()),
            ));
        };
        match name {
            None => ent.name = None,
            Some(n) => {
                validate_entity_name(n)
                    .map_err(|msg| ScenarioError::new(format!("entities[{index}].name"), msg))?;
                ent.name = Some(n.to_string());
            }
        }
        Ok(())
    }

    /// Replace the explicit entity's tags (validated, unique, max 16). Visual
    /// outliner metadata; hash-neutral.
    pub fn set_entity_tags(
        &mut self,
        index: usize,
        tags: Vec<String>,
    ) -> Result<(), ScenarioError> {
        if index >= self.entities.len() {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!("index out of range; expected 0..{}", self.entities.len()),
            ));
        }
        if let Err((j, msg)) = validate_entity_tags(&tags) {
            let path = if j == usize::MAX {
                format!("entities[{index}].tags")
            } else {
                format!("entities[{index}].tags[{j}]")
            };
            return Err(ScenarioError::new(path, msg));
        }
        self.entities[index].tags = tags;
        Ok(())
    }

    /// Duplicate the explicit entity at `index` (same kind/position/velocity/
    /// rotation/params/collider_boxes and copies name/tags), returning the new index.
    pub fn duplicate_entity(&mut self, index: usize) -> Result<usize, ScenarioError> {
        let Some(ent) = self.entities.get(index).cloned() else {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!("index out of range; expected 0..{}", self.entities.len()),
            ));
        };
        let new_index = self.entities.len();
        self.entities.push(ent);
        Ok(new_index)
    }

    // --- Debug/teleport locations (engine-core metadata; ignored by simulation) ---

    /// All named debug/teleport waypoints in declaration order.
    pub fn locations(&self) -> &[LocationDef] {
        &self.locations
    }

    // --- Visual/outliner groups (engine-core model; ignored by simulation) ---

    /// All groups in declaration order.
    pub fn groups(&self) -> &[GroupDef] {
        &self.groups
    }

    /// Index of the group containing `entity`, if any.
    pub fn group_of_entity(&self, entity: usize) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.entities.contains(&entity))
    }

    fn validate_group_candidate(
        &self,
        index: usize,
        name: &str,
        members: &[usize],
    ) -> Result<(), ScenarioError> {
        if !is_valid_group_name(name) {
            return Err(ScenarioError::new(
                format!("groups[{index}].name"),
                format!(
                    "invalid group name '{name}'; expected a non-empty trimmed string of at most {MAX_GROUP_NAME_LEN} chars without control characters"
                ),
            ));
        }
        if let Some(prev) = self.groups.iter().position(|g| g.name == name) {
            return Err(ScenarioError::new(
                format!("groups[{index}].name"),
                format!("duplicate group name '{name}'; already used by groups[{prev}] (names must be unique)"),
            ));
        }
        if members.is_empty() {
            return Err(ScenarioError::new(
                format!("groups[{index}].entities"),
                "group must contain at least one entity index; expected a non-empty list",
            ));
        }
        let mut seen: Vec<usize> = Vec::with_capacity(members.len());
        for (pos, &entity) in members.iter().enumerate() {
            let epath = format!("groups[{index}].entities[{pos}]");
            if entity >= self.entities.len() {
                return Err(ScenarioError::new(
                    epath,
                    format!(
                        "entity index {entity} out of range; expected 0..{} (explicit [[entities]] indices only)",
                        self.entities.len()
                    ),
                ));
            }
            if seen.contains(&entity) {
                return Err(ScenarioError::new(
                    epath,
                    format!("duplicate entity {entity} within group"),
                ));
            }
            if let Some(prev_group) = self.group_of_entity(entity) {
                return Err(ScenarioError::new(
                    epath,
                    format!(
                        "duplicate entity {entity}; already used in groups[{prev_group}] ('{}') — each entity may belong to at most one group",
                        self.groups[prev_group].name
                    ),
                ));
            }
            seen.push(entity);
        }
        Ok(())
    }

    /// Append a new group with `name` and explicit entity `members`. Returns
    /// the new group index. Validates name/members/overlap; leaves the scenario
    /// unchanged on error.
    pub fn add_group(
        &mut self,
        name: impl Into<String>,
        members: Vec<usize>,
    ) -> Result<usize, ScenarioError> {
        let name = name.into();
        let index = self.groups.len();
        if index >= MAX_GROUPS {
            return Err(ScenarioError::new(
                "groups",
                format!("too many groups; expected at most {MAX_GROUPS}"),
            ));
        }
        self.validate_group_candidate(index, &name, &members)?;
        self.groups.push(GroupDef {
            name,
            entities: members,
        });
        Ok(index)
    }

    /// Remove the group at `index`, returning its definition.
    pub fn remove_group(&mut self, index: usize) -> Result<GroupDef, ScenarioError> {
        if index >= self.groups.len() {
            return Err(ScenarioError::new(
                format!("groups[{index}]"),
                format!("index out of range; expected 0..{}", self.groups.len()),
            ));
        }
        Ok(self.groups.remove(index))
    }

    /// Rename the group at `index` (validates non-empty/trimmed/unique).
    pub fn rename_group(&mut self, index: usize, name: impl Into<String>) -> Result<(), ScenarioError> {
        let name = name.into();
        if index >= self.groups.len() {
            return Err(ScenarioError::new(
                format!("groups[{index}]"),
                format!("index out of range; expected 0..{}", self.groups.len()),
            ));
        }
        if !is_valid_group_name(&name) {
            return Err(ScenarioError::new(
                format!("groups[{index}].name"),
                format!(
                    "invalid group name '{name}'; expected a non-empty trimmed string of at most {MAX_GROUP_NAME_LEN} chars without control characters"
                ),
            ));
        }
        if let Some(prev) = self
            .groups
            .iter()
            .enumerate()
            .find(|(i, g)| *i != index && g.name == name)
            .map(|(i, _)| i)
        {
            return Err(ScenarioError::new(
                format!("groups[{index}].name"),
                format!("duplicate group name '{name}'; already used by groups[{prev}] (names must be unique)"),
            ));
        }
        self.groups[index].name = name;
        Ok(())
    }

    /// Remove `entity` from whichever group contains it. Groups that become
    /// empty are pruned. Returns true if the entity was grouped.
    pub fn ungroup(&mut self, entity: usize) -> bool {
        let Some(gi) = self.group_of_entity(entity) else {
            return false;
        };
        self.groups[gi].entities.retain(|&e| e != entity);
        if self.groups[gi].entities.is_empty() {
            self.groups.remove(gi);
        }
        true
    }

    /// Move (reposition) the explicit entity at `index` to `position`.
    pub fn move_entity(
        &mut self,
        index: usize,
        position: [f32; 3],
    ) -> Result<(), ScenarioError> {
        let Some(ent) = self.entities.get(index) else {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!("index out of range; expected 0..{}", self.entities.len()),
            ));
        };
        let kinds = self.effective_kinds();
        let kind = kinds.get(&ent.kind).ok_or_else(|| {
            ScenarioError::new(
                format!("entities[{index}].kind"),
                format!(
                    "unknown kind '{}'; expected one of: {}",
                    ent.kind,
                    kinds.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            )
        })?;
        let size = entity_size(kind, &ent.params);
        let limit = (self.half_extent - size).max(0.0);
        for (axis, &c) in position.iter().enumerate() {
            if !c.is_finite() || c.abs() > limit {
                return Err(ScenarioError::new(
                    format!("entities[{index}].position[{axis}]"),
                    format!("value {c} outside world box; expected finite within ±{limit}"),
                ));
            }
        }
        self.entities[index].position = position;
        Ok(())
    }

    /// Set one parameter on the explicit entity at `index` (validated against the kind).
    pub fn set_entity_param(
        &mut self,
        index: usize,
        name: &str,
        value: f32,
    ) -> Result<(), ScenarioError> {
        let Some(ent) = self.entities.get(index) else {
            return Err(ScenarioError::new(
                format!("entities[{index}]"),
                format!("index out of range; expected 0..{}", self.entities.len()),
            ));
        };
        let kinds = self.effective_kinds();
        let kind = kinds.get(&ent.kind).ok_or_else(|| {
            ScenarioError::new(
                format!("entities[{index}].kind"),
                format!(
                    "unknown kind '{}'; expected one of: {}",
                    ent.kind,
                    kinds.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            )
        })?;
        let Some(pdef) = kind.params.get(name) else {
            return Err(ScenarioError::new(
                format!("entities[{index}].params.{name}"),
                format!(
                    "unknown parameter; expected one of: {}",
                    kind.params.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        };
        if !value.is_finite() || value < pdef.min || value > pdef.max {
            return Err(ScenarioError::new(
                format!("entities[{index}].params.{name}"),
                format!(
                    "value {value} is out of range; expected {}..={} {}",
                    pdef.min,
                    pdef.max,
                    pdef.unit.as_deref().unwrap_or("")
                ),
            ));
        }
        self.entities[index].params.insert(name.to_string(), value);
        Ok(())
    }
}

// --- Assertion evaluation ---------------------------------------------------

/// Result of evaluating one [`AssertDef`] against a simulation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssertOutcome {
    /// Index of the assertion in `Scenario::asserts` (declaration order).
    pub index: usize,
    /// Tick at which it was evaluated.
    pub step: u64,
    /// Target descriptor, e.g. `entity_count`, `mean_speed`, `entity#0.position.x`, `state_hash`.
    pub target: String,
    pub op: AssertOp,
    pub passed: bool,
    /// Actual value (f32 formatted `{:.6}`, or 16-hex state hash).
    pub actual: String,
    /// Expected value (`value`, `min..=max`, or 16-hex state hash).
    pub expected: String,
}

/// Deterministic report of evaluating all scenario assertions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssertReport {
    /// True iff every assertion passed (also true when there are no assertions).
    pub passed: bool,
    pub checked: usize,
    pub failed: usize,
    /// Number of fixed simulation steps advanced during evaluation.
    pub steps_run: u64,
    /// Simulation tick after evaluation (the highest assertion step, or start tick).
    pub final_tick: u64,
    pub final_state_hash: u64,
    /// Outcomes in declaration order.
    pub results: Vec<AssertOutcome>,
}

impl AssertReport {
    /// Final state hash as 16 lowercase hex digits.
    pub fn final_state_hash_hex(&self) -> String {
        format!("{:016x}", self.final_state_hash)
    }

    /// Outcomes whose `passed` is false, in declaration order.
    pub fn failures(&self) -> impl Iterator<Item = &AssertOutcome> {
        self.results.iter().filter(|r| !r.passed)
    }
}

fn scenario_invalid(errors: &[ScenarioError]) -> ScenarioError {
    let joined = errors
        .iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    ScenarioError::new(
        String::new(),
        format!("scenario invalid ({} issue(s)): {joined}", errors.len()),
    )
}

fn numeric_passes(op: AssertOp, actual: f32, def: &AssertDef) -> bool {
    match op {
        AssertOp::Eq => def.value.is_some_and(|v| actual == v),
        AssertOp::Ne => def.value.is_some_and(|v| actual != v),
        AssertOp::Lt => def.value.is_some_and(|v| actual < v),
        AssertOp::Le => def.value.is_some_and(|v| actual <= v),
        AssertOp::Gt => def.value.is_some_and(|v| actual > v),
        AssertOp::Ge => def.value.is_some_and(|v| actual >= v),
        AssertOp::Between => match (def.min, def.max) {
            (Some(lo), Some(hi)) => actual >= lo && actual <= hi,
            _ => false,
        },
    }
}

fn numeric_expected(op: AssertOp, def: &AssertDef) -> String {
    match op {
        AssertOp::Between => match (def.min, def.max) {
            (Some(lo), Some(hi)) => format!("[{lo:.6}, {hi:.6}]"),
            _ => "in range".to_string(),
        },
        _ => match def.value {
            Some(v) => format!("{v:.6}"),
            None => "value".to_string(),
        },
    }
}

fn entity_field_value(p: &crate::sim::ParticleView, field: &str) -> Option<f32> {
    Some(match field {
        "position.x" => p.position[0],
        "position.y" => p.position[1],
        "position.z" => p.position[2],
        "velocity.x" => p.velocity[0],
        "velocity.y" => p.velocity[1],
        "velocity.z" => p.velocity[2],
        "speed" | "param.speed" => p.speed,
        "size" | "param.size" => p.size,
        "id" => p.id as f32,
        _ => return None,
    })
}

fn evaluate_one(a: &AssertDef, sim: &Simulation) -> AssertOutcome {
    let (target, actual, expected, passed) = match a.target {
        AssertTarget::StateHash => {
            let actual_hash = sim.state_hash();
            let actual = format!("{actual_hash:016x}");
            let expected_hash = a.hash.as_deref().and_then(parse_state_hash);
            let expected = match expected_hash {
                Some(h) => format!("{h:016x}"),
                None => a.hash.clone().unwrap_or_else(|| "hash".to_string()),
            };
            let passed = match (a.op, expected_hash) {
                (AssertOp::Eq, Some(h)) => actual_hash == h,
                (AssertOp::Ne, Some(h)) => actual_hash != h,
                _ => false,
            };
            ("state_hash".to_string(), actual, expected, passed)
        }
        target => {
            let numeric: Option<(f32, String)> = match target {
                AssertTarget::EntityCount => {
                    let n = sim.stats().particle_count as f32;
                    Some((n, "entity_count".to_string()))
                }
                AssertTarget::MeanSpeed => Some((sim.stats().mean_speed, "mean_speed".to_string())),
                AssertTarget::MaxSpeed => Some((sim.stats().max_speed, "max_speed".to_string())),
                AssertTarget::MinSpeed => {
                    let view = sim.view();
                    let min = view
                        .iter()
                        .map(|p| p.speed)
                        .fold(f32::INFINITY, f32::min);
                    let min = if view.is_empty() { 0.0 } else { min };
                    Some((min, "min_speed".to_string()))
                }
                AssertTarget::Entity => {
                    let id = a.entity.unwrap_or(u32::MAX);
                    let field = a.field.as_deref().unwrap_or("");
                    let view = sim.view();
                    let found = view
                        .iter()
                        .find(|p| p.id == id)
                        .and_then(|p| entity_field_value(p, field).map(|v| (v, p.id)));
                    match found {
                        Some((v, pid)) => Some((v, format!("entity#{pid}.{field}"))),
                        None => None,
                    }
                }
                AssertTarget::StateHash => None,
            };
            match numeric {
                Some((v, desc)) => {
                    let expected = numeric_expected(a.op, a);
                    let passed = numeric_passes(a.op, v, a);
                    let actual = format!("{v:.6}");
                    (desc, actual, expected, passed)
                }
                None => {
                    let field = a.field.as_deref().unwrap_or("");
                    let id = a.entity.unwrap_or(u32::MAX);
                    (format!("entity#{id}.{field}"), "missing".to_string(), numeric_expected(a.op, a), false)
                }
            }
        }
    };
    AssertOutcome {
        index: 0,
        step: a.step,
        target,
        op: a.op,
        passed,
        actual,
        expected,
    }
}

impl Scenario {
    /// Evaluate every `[[asserts]]` entry on a fresh simulation built from this
    /// scenario. Steps the simulation deterministically up to each assertion's
    /// `step`, then returns pass/fail details (actual vs expected, in declaration
    /// order). Fails with `ScenarioError` if the scenario is invalid.
    pub fn evaluate_asserts(&self) -> Result<AssertReport, ScenarioError> {
        let mut sim = self.build()?;
        self.evaluate_asserts_on(&mut sim)
    }

    /// Evaluate every `[[asserts]]` entry against an existing simulation, stepping
    /// it forward to each assertion's `step` (sorted by step). An assertion whose
    /// `step` is earlier than the simulation's current tick is an error.
    pub fn evaluate_asserts_on(&self, sim: &mut Simulation) -> Result<AssertReport, ScenarioError> {
        let issues = self.validate();
        if !issues.is_empty() {
            return Err(scenario_invalid(&issues));
        }
        let start_tick = sim.tick();
        let mut order: Vec<usize> = (0..self.asserts.len()).collect();
        order.sort_by_key(|&i| (self.asserts[i].step, i));
        let mut results = Vec::with_capacity(self.asserts.len());
        for &idx in &order {
            let a = &self.asserts[idx];
            if a.step < sim.tick() {
                return Err(ScenarioError::new(
                    format!("asserts[{idx}].step"),
                    format!(
                        "assertion step {} is before current simulation tick {}; evaluate on a fresh simulation or in ascending step order",
                        a.step,
                        sim.tick()
                    ),
                ));
            }
            let mut remaining = a.step - sim.tick();
            while remaining > 0 {
                let chunk = remaining.min(u32::MAX as u64) as u32;
                sim.step_n(chunk);
                remaining -= chunk as u64;
            }
            let mut outcome = evaluate_one(a, sim);
            outcome.index = idx;
            results.push(outcome);
        }
        results.sort_by_key(|r| r.index);
        let failed = results.iter().filter(|r| !r.passed).count();
        Ok(AssertReport {
            passed: failed == 0,
            checked: results.len(),
            failed,
            steps_run: sim.tick().saturating_sub(start_tick),
            final_tick: sim.tick(),
            final_state_hash: sim.state_hash(),
            results,
        })
    }
}

/// Convenience free function equivalent to [`Scenario::evaluate_asserts`].
pub fn evaluate_asserts(scenario: &Scenario) -> Result<AssertReport, ScenarioError> {
    scenario.evaluate_asserts()
}

// --- Schema (generated from the real definitions above) ---------------------

/// Compact TOML catalog of everything definable in a scenario. Generated from the
/// built-in kind/parameter definitions and limits, so it cannot drift from the code.
pub fn schema() -> String {
    let mut s = String::new();
    s.push_str("# engine-core scenario schema (TOML)\n");
    s.push_str("# top-level fields:\n");
    s.push_str(&format!(
        "#   extends     path  optional base scenario file, resolved relative to the extending file (depth <= {MAX_EXTENDS_DEPTH}; cycles rejected)\n"
    ));
    s.push_str("#     merge rules: seed/fixed_dt/half_extent/gravity/damping/restitution/friction/substeps inherit unless set in child;\n");
    s.push_str("#       entities, spawn, asserts, groups, locations append (base then child);\n");
    s.push_str("#       kinds merge per kind and per param (child overrides matching, adds new)\n");
    s.push_str("#   seed        u64   deterministic RNG seed (default 42)\n");
    s.push_str(&format!(
        "#   fixed_dt    f32   fixed timestep in (0, {MAX_FIXED_DT}] s (default 0.016666668)\n"
    ));
    s.push_str(&format!(
        "#   half_extent f32   world box half-size in (0, {MAX_HALF_EXTENT}] world units (default 1.0; walls at +/-half_extent)\n"
    ));
    s.push_str(&format!(
        "#   gravity     [f32; 3] gravity for physics bodies in [-{MAX_GRAVITY}, {MAX_GRAVITY}] per axis, world units/s^2 (default [0, -9.81, 0])\n"
    ));
    s.push_str(&format!(
        "#   damping     f32   linear velocity damping for physics bodies in 0..={MAX_DAMPING} (1/s, default 0; v *= 1/(1+damping*dt))\n"
    ));
    s.push_str(&format!(
        "#   restitution f32   wall + sphere collision bounce factor in 0..=1 (default {DEFAULT_RESTITUTION})\n"
    ));
    s.push_str(&format!(
        "#   friction    f32   contact friction coefficient in 0..={MAX_FRICTION} (default {DEFAULT_FRICTION}, frictionless)\n"
    ));
    s.push_str(&format!(
        "#   substeps    u32   physics integration substeps per fixed step in 1..={MAX_SUBSTEPS} (default 1; faster/safer anti-tunneling, slower)\n"
    ));
    s.push_str("#     walls: on contact tangential velocity *= (1 - friction);\n");
    s.push_str("#     sphere pairs: Coulomb-clamped tangential impulse with mu = sqrt(friction_a * friction_b)\n");
    s.push_str("#     kinematics are swept against static obstacles within each substep (fast bodies stop at contact, never tunnel),\n");
    s.push_str("#     dynamic-dynamic pairs resolve discrete overlap each substep; raise substeps for fast dense groups\n");
    s.push_str("#     kinds may declare params friction/restitution (0..=1) and damping (0..=10) to override the\n");
    s.push_str("#     scenario defaults per kind/entity/spawn (kind default, entity params override); restitution pair value = average\n");
    s.push_str("#     (gravity/damping/restitution/friction apply only to physics/static kinds; bounce ignores them)\n");
    s.push_str(&format!(
        "#   limits: total entities (explicit + spawned) <= {MAX_ENTITIES}; spawn count 1..={MAX_SPAWN_COUNT}\n"
    ));
    s.push_str("#   unknown keys are rejected\n\n");

    s.push_str("# [kinds.<name>] entity kinds (built-in kinds are always available; scenario\n");
    s.push_str("# entries add new kinds or override params of built-in kinds)\n");
    s.push_str("#   behavior = \"bounce\"|\"physics\"|\"static\"   bounce = legacy elastic box particle;\n");
    s.push_str("#     physics = sphere (or AABB box/cube by shape) with gravity, damping, restitution, friction, box walls and sphere-sphere/AABB collisions;\n");
    s.push_str("#     static = immovable collider (box/cube shape -> AABB, other shapes -> sphere; infinite mass, zero velocity) that physics bodies bounce off;\n");
    s.push_str("#     (params for physics: size, speed, optional friction/restitution/damping; static: size, optional friction/restitution)\n");
    let shape_choices = Shape::ALL
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" | ");
    s.push_str("#   shape  optional collider + visual shape hint:\n");
    s.push_str(&format!("#     {shape_choices}\n"));
    s.push_str("#     box/cube select axis-aligned box (AABB, half-extent = size) colliders for physics\n");
    s.push_str("#       (dynamic) and static bodies, changing collisions/trajectories/state hashes;\n");
    s.push_str("#     all other shapes are visual-only metadata with sphere colliders for physics/static\n");
    s.push_str("#       bodies (bounce particles ignore shape);\n");
    s.push_str("#     default derived from behavior:\n");
    s.push_str("#     bounce -> cube, physics -> icosahedron, static -> box\n");
    s.push_str("#   collider_height optional physics param (world units > 0): declare on a non-box physics\n");
    s.push_str("#     kind/entity to enable a VERTICAL CAPSULE body collider (radius = size, total height =\n");
    s.push_str("#     collider_height, aligned with feet at position.y - size); absent => legacy sphere/box collider\n");
    s.push_str("#   asset  optional visual asset name (string) from assets/manifest.json:\n");
    s.push_str("#     available: runner, crate, crate_rounded, box_big, ramp_wedge\n");
    s.push_str("#     visual-only metadata ignored by physics/colliders and not part of simulation state/hashes;\n");
    s.push_str("#     lowercase letters, digits, '_', '-', '/', '.' (non-empty, no whitespace or empty/./.. path segments)\n");
    for (name, kind) in builtin_kinds() {
        s.push_str(&format!("\n# kind: {name} (built-in)\n"));
        s.push_str(&format!("[kinds.{name}]\nbehavior = \"{}\"\n", kind.behavior.as_str()));
        s.push_str(&format!(
            "# default shape = \"{}\" (override with shape = {shape_choices})\n",
            kind.effective_shape().as_str()
        ));
        for (pname, pdef) in &kind.params {
            s.push_str(&format!("[kinds.{name}.params.{pname}]\n"));
            s.push_str(&format!("type = \"{}\"\n", pdef.ty));
            s.push_str(&format!("default = {}\n", pdef.default));
            s.push_str(&format!("min = {}\n", pdef.min));
            s.push_str(&format!("max = {}\n", pdef.max));
            if let Some(unit) = &pdef.unit {
                s.push_str(&format!("unit = \"{unit}\"\n"));
            }
        }
    }
    s.push_str("\n# [[groups]] optional visual/outliner entity groups\n");
    s.push_str(&format!(
        "#   limits: at most {MAX_GROUPS} groups; name 1..={MAX_GROUP_NAME_LEN} chars (trimmed, no control chars);\n"
    ));
    s.push_str("#     entities non-empty; each explicit [[entities]] index may appear in at most one group\n");
    s.push_str("#   name     string required; non-empty unique group name\n");
    s.push_str("#   entities [usize] required; non-empty indices into explicit [[entities]] (not [[spawn]])\n");
    s.push_str("#   groups are visual/outliner metadata: ignored by simulation/physics and not in state hashes\n");
    s.push_str("#   extends: base groups followed by child groups appended; duplicate names across merged groups are invalid\n");
    s.push_str("\n# [[locations]] optional named debug/teleport waypoints (metadata only)\n");
    s.push_str(&format!(
        "#   limits: at most {MAX_LOCATIONS} locations; name 1..={MAX_LOCATION_NAME_LEN} chars (trimmed, no control chars)\n"
    ));
    s.push_str("#   name     string required; non-empty unique location name (case-sensitive)\n");
    s.push_str("#   position [f32; 3] required; world position [x, y, z] inside +/-half_extent\n");
    s.push_str("#   yaw      f32 optional; facing yaw in degrees (default/omitted 0); must be finite\n");
    s.push_str("#   locations are metadata only: ignored by simulation/physics and not in state hashes\n");
    s.push_str("#   extends: base locations followed by child locations appended; duplicate names across merged locations are invalid\n");
    s.push_str("\n# [[entities]] explicit entities\n");
    s.push_str("#   kind     string   required; must be defined in [kinds.*]\n");
    s.push_str("#   position [f32; 3] required; inside +/- (half_extent - size)\n");
    s.push_str("#   velocity [f32; 3] optional; omitted => deterministic random direction at kind speed\n");
    s.push_str("#   rotation [f32; 3] optional visual Euler degrees [rx, ry, rz], each -360..=360 (default [0, 0, 0]);\n");
    s.push_str("#     visual-only metadata: ignored by physics/colliders/AABB and not part of simulation state/hash\n");
    s.push_str("#   name     optional string, non-empty trimmed <=64 chars, no control chars; visual/outliner metadata only\n");
    s.push_str("#   tags     optional array of unique strings (non-empty trimmed <=32 chars each, max 16); visual metadata only\n");
    s.push_str("#   [entities.params] optional per-entity param overrides (names/ranges from the kind)\n");
    s.push_str("#   collider_boxes optional list of static AABB boxes (Table { center=[x,y,z], half_extents=[hx,hy,hz] }):\n");
    s.push_str(&format!(
        "#     center is RELATIVE to the entity position (box center = entity.position + center);\n#     positive finite half-extents; max {MAX_COLLIDER_BOXES} boxes; entity kind must have behavior = \"static\";\n#     boxes replace the base collider and collide as their union (swept + discrete), deterministic order\n"
    ));
    s.push_str("#   collider_ramp optional static sloped ramp (Table { axis = \"x\"|\"-x\"|\"z\"|\"-z\", width, length, height }):\n");
    s.push_str("#     footprint centered on entity position horizontally, base at position.y - size (entity base),\n");
    s.push_str("#     rising height over length along axis, width across the perpendicular horizontal axis;\n");
    s.push_str("#     positive finite width/length/height; static kind only; replaces base collider (may coexist with collider_boxes)\n");
    s.push_str("#   collider_arc optional static curved wall (Table { radius, thickness, height, start_angle, arc_deg }):\n");
    s.push_str("#     vertical cylindrical shell centered at entity x/z, base at position.y - size, angles degrees from +X toward +Z\n");
    s.push_str("#   conveyor optional static conveyor belt (Table { dir = \"+z\"|\"-z\"|\"+x\"|\"-x\", speed > 0 }): top surface carries resting bodies\n");
    s.push_str("#   trigger_door optional static button link to a door entity (index, name, or door:<index|name>); pressed while a dynamic body rests on its top\n");
    s.push_str("#   door optional static door (door = { open = \"swing\"|\"slide\", interact = false }): collision disabled while open; smooth progress exposed by Simulation::door_progress\n");
    s.push_str("#     interact = true makes the door toggleable open/closed via the player's interact key when in reach\n");
    s.push_str("#   elevator optional static kinematic platform (Table { axis = \"x\"|\"y\"|\"z\", range > 0, speed > 0, mode = \"pingpong\"|\"loop\", phase 0..=1 }): deterministic motion along axis, riders carried\n");

    s.push_str("\n# [[spawn]] bulk spawn rules (deterministic from seed)\n");
    s.push_str("#   kind   string required\n");
    s.push_str("#   count  u32    1..=MAX_SPAWN_COUNT\n");
    s.push_str("#   region table  required:\n");
    s.push_str("#     { type = \"box\", min = [x, y, z], max = [x, y, z] }  inside +/-half_extent, min <= max\n");
    s.push_str("#     { type = \"plane\", axis = \"x\"|\"y\"|\"z\", at = f32, u = [lo, hi], v = [lo, hi] }\n");
    s.push_str("#   distribution = \"uniform\" (default, RNG) or \"grid\" (even lattice)\n");
    s.push_str("#   [spawn.overrides] optional; per param: literal f32 or { min = f32, max = f32 }\n");
    s.push_str("#     (values/ranges must lie within the kind param min..=max)\n");

    s.push_str("\n# [[asserts]] declarative assertions, evaluated by Scenario::evaluate_asserts()\n");
    s.push_str("#   step   u64   optional (default 0); simulation tick to step to, 0..=MAX_ASSERT_STEP (1000000)\n");
    s.push_str("#   target string required; one of: entity_count, mean_speed, max_speed, min_speed, entity, state_hash\n");
    s.push_str("#   op     string required; one of: eq, ne, lt, le, gt, ge, between\n");
    s.push_str("#   numeric targets (entity_count, mean_speed, max_speed, min_speed,\n");
    s.push_str("#     and entity with entity + field):\n");
    s.push_str("#     op = \"between\" => min = f32, max = f32 (inclusive, min <= max)\n");
    s.push_str("#     other ops       => value = f32 (exact f32 comparison)\n");
    s.push_str("#   target = \"entity\": entity = u32 (0..total_entities), field = one of:\n");
    s.push_str(&format!("#     {}\n", ASSERT_ENTITY_FIELDS.join(", ")));
    s.push_str("#     (param.size/param.speed read the entity's effective size/speed)\n");
    s.push_str("#   target = \"state_hash\": op = eq|ne, hash = \"<16 hex digits>\" (optional 0x prefix)\n");
    s.push_str("#   example:\n");
    s.push_str("#     [[asserts]]\n");
    s.push_str("#     step = 60\n");
    s.push_str("#     target = \"entity_count\"\n");
    s.push_str("#     op = \"eq\"\n");
    s.push_str("#     value = 256\n");
    s
}
