//! Generic headless simulation world.
//!
//! This is intentionally domain-neutral: bouncing particles in a 3D box are only
//! the demo load. Domain logic (processes, chemistry, economics) belongs in
//! separate crates that build on this deterministic core.

use std::collections::BTreeMap;
use std::fmt;

use glam::Vec3;
use hecs::World;
use serde::{Deserialize, Serialize};

use crate::rng::DeterministicRng;
use crate::scenario::{
    Axis, Behavior, ColliderArc, ColliderBox, ColliderRamp, ConveyorDef, DEFAULT_FRICTION,
    DEFAULT_GRAVITY, DEFAULT_RESTITUTION, DoorDef, ElevatorDef, MAX_DAMPING, MAX_FRICTION,
    RampAxis, Scenario, Shape,
};

/// Simulation parameters. Loadable from TOML via `serde`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    pub seed: u64,
    pub particle_count: u32,
    /// Fixed simulation timestep in seconds.
    pub fixed_dt: f32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            particle_count: 256,
            fixed_dt: 1.0 / 60.0,
        }
    }
}

impl SimConfig {
    pub fn from_toml_str(source: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(source)
    }

    fn sanitized(mut self) -> Self {
        self.particle_count = self.particle_count.clamp(1, 16_384);
        if !(self.fixed_dt.is_finite() && self.fixed_dt > 0.0) {
            self.fixed_dt = 1.0 / 60.0;
        }
        self
    }
}

// --- ECS components (plain data, no rendering types) -----------------------

#[derive(Clone, Copy, Debug)]
pub(crate) struct ParticleId(pub(crate) u32);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Position(pub(crate) Vec3);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Velocity(pub(crate) Vec3);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Body {
    /// Half-extent / collision radius of the particle.
    pub(crate) size: f32,
}

/// Per-entity motion behavior (bounce = legacy particle, physics = gravity balls,
/// static = immovable collider) plus the entity's contact friction coefficient.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct Motion {
    pub(crate) behavior: Behavior,
    /// Visual shape hint from the scenario kind; used for static collider shape
    /// (box/cube -> AABB, everything else -> sphere for physics colliders).
    pub(crate) shape: Shape,
    pub(crate) friction: f32,
    pub(crate) restitution: f32,
    pub(crate) damping: f32,
    /// Optional multi-box static collider boxes, relative to entity position.
    /// Empty => use the normal shape/size collider.
    pub(crate) collider_boxes: Vec<ColliderBox>,
    /// Optional static sloped ramp collider (heightfield; replaces base collider).
    pub(crate) collider_ramp: Option<ColliderRamp>,
    pub(crate) collider_arc: Option<ColliderArc>,
    pub(crate) conveyor: Option<ConveyorDef>,
    pub(crate) trigger_door: Option<String>,
    pub(crate) door: Option<DoorDef>,
    pub(crate) elevator: Option<ElevatorDef>,
    /// Optional mud surface slowdown factor (from kind param `mud_speed_factor`);
    /// horizontal velocity of resting physics bodies is multiplied by this each step.
    pub(crate) mud_speed_factor: Option<f32>,
    /// Optional pivot-plank seesaw surface (from `seesaw_*` kind params).
    pub(crate) pivot: Option<crate::scenario::PivotDef>,
    /// Extra vertical capsule segment length (total height - 2*radius); 0 => sphere/box.
    pub(crate) capsule_seg: f32,
}

/// Read-only view of one simulated particle for presentation layers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParticleView {
    pub id: u32,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub size: f32,
    pub speed: f32,
}

/// Serializable, deterministically ordered snapshot of the whole world state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tick: u64,
    pub time: f64,
    pub particles: Vec<ParticleView>,
}

/// Maximum number of contact events recorded in one fixed step (across substeps).
pub const MAX_CONTACT_EVENTS_PER_STEP: usize = 4096;

/// Deterministic contact/bounce event recorded during [`Simulation::step`].
/// Events are informational only and are not part of the state hash/snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContactEvent {
    /// Body bounced off a box wall. `side` is +1 for the `+` wall, -1 for the `-`
    /// wall; `speed` is the outward normal speed just before the bounce.
    Wall {
        entity: u32,
        axis: Axis,
        side: i8,
        speed: f32,
    },
    /// Dynamic `physics` body contacted a `static` collider (`obstacle` etc.).
    /// `point` is the contact position, `normal` points from obstacle to body,
    /// `speed` is the impact normal speed (positive).
    StaticObstacle {
        entity: u32,
        obstacle: u32,
        speed: f32,
        point: [f32; 3],
        normal: [f32; 3],
    },
    /// Two dynamic `physics` bodies collided (`a < b`); `speed` is the closing
    /// normal speed magnitude (positive).
    DynamicPair { a: u32, b: u32, speed: f32 },
}

/// Aggregate statistics derived from the current world state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimStats {
    pub particle_count: usize,
    pub mean_speed: f32,
    pub max_speed: f32,
}

/// Smallest allowed entity size (half-extent) for [`EntityAction::SetSize`].
pub const MIN_ENTITY_SIZE: f32 = 0.005;
/// Largest allowed entity size (half-extent) for [`EntityAction::SetSize`].
pub const MAX_ENTITY_SIZE: f32 = 0.25;
/// Largest allowed entity speed for velocity/impulse/speed actions.
pub const MAX_ENTITY_SPEED: f32 = 10.0;

/// Deterministic per-entity control action applied to a [`Simulation`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntityAction {
    /// Add `delta` to the entity's velocity (resulting speed must be `<= MAX_ENTITY_SPEED`).
    Impulse { entity: u32, delta: [f32; 3] },
    /// Replace the entity's velocity vector (speed must be `<= MAX_ENTITY_SPEED`).
    SetVelocity { entity: u32, velocity: [f32; 3] },
    /// Set one velocity component (`X`/`Y`/`Z`); resulting speed must be `<= MAX_ENTITY_SPEED`.
    SetVelocityComponent { entity: u32, axis: Axis, value: f32 },
    /// Set the body size (half-extent) in `MIN_ENTITY_SIZE..=min(MAX_ENTITY_SIZE, half_extent)`;
    /// position is clamped to the new `±(half_extent - size)` box.
    SetSize { entity: u32, size: f32 },
    /// Rescale velocity to the given speed in `0..=MAX_ENTITY_SPEED`. A zero speed zeroes
    /// velocity; a nonzero speed on a zero-velocity entity uses direction `+X`.
    SetSpeed { entity: u32, speed: f32 },
}

impl EntityAction {
    /// Target entity id (`ParticleView::id`).
    pub fn entity(self) -> u32 {
        match self {
            EntityAction::Impulse { entity, .. }
            | EntityAction::SetVelocity { entity, .. }
            | EntityAction::SetVelocityComponent { entity, .. }
            | EntityAction::SetSize { entity, .. }
            | EntityAction::SetSpeed { entity, .. } => entity,
        }
    }

    /// Canonical action variant name (`impulse`, `set_velocity`, ...).
    pub fn variant(self) -> &'static str {
        match self {
            EntityAction::Impulse { .. } => "impulse",
            EntityAction::SetVelocity { .. } => "set_velocity",
            EntityAction::SetVelocityComponent { .. } => "set_velocity_component",
            EntityAction::SetSize { .. } => "set_size",
            EntityAction::SetSpeed { .. } => "set_speed",
        }
    }
}

/// Validation/application error for [`Simulation::apply_entity_action`].
#[derive(Clone, Debug, PartialEq)]
pub struct ActionError {
    /// Target entity id when the error concerns one entity.
    pub entity: Option<u32>,
    /// Parameter/field name (e.g. `size`, `delta[1]`, `entity`).
    pub field: String,
    /// What is wrong and what was expected.
    pub message: String,
}

impl ActionError {
    pub fn new(entity: Option<u32>, field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            entity,
            field: field.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.entity, self.field.is_empty()) {
            (Some(e), true) => write!(f, "entity {e}: {}", self.message),
            (Some(e), false) => write!(f, "entity {e}.{}: {}", self.field, self.message),
            (None, true) => write!(f, "{}", self.message),
            (None, false) => write!(f, "{}: {}", self.field, self.message),
        }
    }
}

impl std::error::Error for ActionError {}

fn check_action_finite(entity: u32, field: &str, value: f32) -> Result<(), ActionError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(ActionError::new(
            Some(entity),
            field.to_string(),
            format!("value {value} must be a finite f32"),
        ))
    }
}

fn check_action_speed(entity: u32, field: &str, vel: Vec3) -> Result<(), ActionError> {
    let speed = vel.length();
    if !speed.is_finite() || speed > MAX_ENTITY_SPEED {
        Err(ActionError::new(
            Some(entity),
            field.to_string(),
            format!("speed {speed} out of range; expected 0..={MAX_ENTITY_SPEED}"),
        ))
    } else {
        Ok(())
    }
}

fn apply_action_to_entity(
    entity: u32,
    pos: &mut Position,
    vel: &mut Velocity,
    body: &mut Body,
    action: EntityAction,
    half_extent: f32,
) -> Result<(), ActionError> {
    match action {
        EntityAction::Impulse { delta, .. } => {
            for (i, c) in delta.iter().enumerate() {
                check_action_finite(entity, &format!("delta[{i}]"), *c)?;
            }
            let new_vel = vel.0 + Vec3::from_array(delta);
            check_action_speed(entity, "delta", new_vel)?;
            vel.0 = new_vel;
        }
        EntityAction::SetVelocity { velocity, .. } => {
            for (i, c) in velocity.iter().enumerate() {
                check_action_finite(entity, &format!("velocity[{i}]"), *c)?;
            }
            let new_vel = Vec3::from_array(velocity);
            check_action_speed(entity, "velocity", new_vel)?;
            vel.0 = new_vel;
        }
        EntityAction::SetVelocityComponent { axis, value, .. } => {
            check_action_finite(entity, "value", value)?;
            let idx = match axis {
                Axis::X => 0,
                Axis::Y => 1,
                Axis::Z => 2,
            };
            let mut v = vel.0.to_array();
            v[idx] = value;
            let new_vel = Vec3::from_array(v);
            check_action_speed(entity, "value", new_vel)?;
            vel.0 = new_vel;
        }
        EntityAction::SetSize { size, .. } => {
            check_action_finite(entity, "size", size)?;
            let upper = MAX_ENTITY_SIZE.min(half_extent);
            if size < MIN_ENTITY_SIZE || size > upper {
                return Err(ActionError::new(
                    Some(entity),
                    "size",
                    format!(
                        "value {size} out of range; expected {MIN_ENTITY_SIZE}..={upper} (max {MAX_ENTITY_SIZE} and <= half_extent {half_extent})"
                    ),
                ));
            }
            body.size = size;
            let bound = (half_extent - size).max(0.0);
            for axis in 0..3 {
                pos.0[axis] = pos.0[axis].clamp(-bound, bound);
            }
        }
        EntityAction::SetSpeed { speed, .. } => {
            check_action_finite(entity, "speed", speed)?;
            if !(0.0..=MAX_ENTITY_SPEED).contains(&speed) {
                return Err(ActionError::new(
                    Some(entity),
                    "speed",
                    format!("value {speed} out of range; expected 0..={MAX_ENTITY_SPEED}"),
                ));
            }
            let current = vel.0.length();
            vel.0 = if speed == 0.0 {
                Vec3::ZERO
            } else if current > 1.0e-12 && current.is_finite() {
                vel.0 * (speed / current)
            } else {
                Vec3::new(speed, 0.0, 0.0)
            };
        }
    }
    Ok(())
}

/// Independent deterministic snapshot of a [`Simulation`] for restore / step-back.
///
/// Captured snapshots include all simulation state: config, seeded RNG state,
/// ECS world components (ids, positions, velocities, body sizes, behavior,
/// per-entity friction/restitution/damping), tick/time, world box/gravity/
/// damping/restitution/friction/substeps, physics flags and the stored
/// scenario (including kind shapes/params) so `reset()` and future stepping
/// behave identically. Contact-event buffers are cleared in a captured state
/// (and on restore); collision scratch buffers are dropped and rebuilt lazily.
/// Snapshots are independent values: mutating/stepping a simulation never
/// changes a previously captured snapshot, and restoring twice reproduces the
/// same future.
#[derive(Clone)]
pub struct SimulationState {
    simulation: Simulation,
}

impl SimulationState {
    pub fn tick(&self) -> u64 {
        self.simulation.tick()
    }

    pub fn time(&self) -> f64 {
        self.simulation.time()
    }

    /// State hash of the captured tick.
    pub fn state_hash(&self) -> u64 {
        self.simulation.state_hash()
    }

    /// Observable snapshot of the captured state.
    pub fn snapshot(&self) -> Snapshot {
        self.simulation.snapshot()
    }
}

impl Simulation {
    /// Capture an independent deterministic state snapshot. The captured state
    /// has its contact-event buffer cleared (events from the current step are
    /// not retained) and collision scratch buffers dropped; all other state,
    /// including RNG and the stored scenario/kinds/shapes, is copied.
    pub fn capture_state(&self) -> SimulationState {
        let mut simulation = self.clone();
        simulation.events.clear();
        simulation.events_dropped = 0;
        simulation.physics_scratch = PhysicsScratch::default();
        SimulationState { simulation }
    }

    /// Restore from [`Self::capture_state`]. Deep-copies the snapshot into this
    /// simulation (the snapshot remains unchanged and reusable); the contact
    /// event buffer is cleared on restore. Future steps reproduce the exact
    /// same hashes/events as an uninterrupted run from the captured tick.
    pub fn restore_state(&mut self, state: &SimulationState) {
        *self = state.simulation.clone();
        self.events.clear();
        self.events_dropped = 0;
    }
}

/// Clone the ECS world by respawning every entity's component bundle in query
/// order (all simulation entities use the same five-component bundle, so this
/// preserves table/iteration order and is deterministic).
fn clone_world(world: &World) -> World {
    let mut out = World::new();
    for (id, pos, vel, body, motion) in world
        .query::<(&ParticleId, &Position, &Velocity, &Body, &Motion)>()
        .iter()
    {
        out.spawn((*id, *pos, *vel, *body, motion.clone()));
    }
    debug_assert_eq!(out.len(), world.len());
    out
}

/// Active carry relation: `entity` is held by `carrier` at `carrier.position + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CarryState {
    carrier: u32,
    entity: u32,
    offset: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct DoorState {
    entity: u32,
    open: crate::scenario::DoorOpen,
    progress: f32,
    pressed: bool,
    interact: bool,
    want_open: bool,
}

#[derive(Clone, Copy, Debug)]
struct ButtonState {
    top: f32,
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
    door_idx: usize,
}

#[derive(Clone, Copy, Debug)]
struct SeesawState {
    entity: u32,
    pivot: crate::scenario::PivotDef,
    /// Radians; positive raises the +X end (negative lowers +X / raises -X).
    tilt: f32,
}

#[derive(Clone, Copy, Debug)]
struct ElevatorState {
    entity: u32,
    axis: Axis,
    range: f32,
    speed: f32,
    mode: crate::scenario::ElevatorMode,
    phase: f32,
    last_offset: f32,
}

#[derive(Clone, Debug, Default)]
struct Mechanics {
    doors: Vec<DoorState>,
    buttons: Vec<ButtonState>,
    elevators: Vec<ElevatorState>,
    seesaws: Vec<SeesawState>,
    has_any: bool,
}

impl Mechanics {
    fn from_parts(scenario: &Scenario, world: &World) -> Self {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<u32, (Vec3, f32, Motion)> = BTreeMap::new();
        for (id, pos, body, motion) in world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            map.insert(id.0, (pos.0, body.size, motion.clone()));
        }
        let entities = &scenario.entities;
        let mut doors = Vec::new();
        for (i, ent) in entities.iter().enumerate() {
            if let Some(door) = ent.door {
                doors.push(DoorState {
                    entity: i as u32,
                    open: door.open,
                    progress: 0.0,
                    pressed: false,
                    interact: door.interact,
                    want_open: false,
                });
            }
        }
        let mut buttons = Vec::new();
        let mut elevators = Vec::new();
        let mut seesaws = Vec::new();
        for (i, ent) in entities.iter().enumerate() {
            let Some((pos, size, motion)) = map.get(&(i as u32)) else { continue };
            let (top, min_x, max_x, min_z, max_z) = if motion.collider_boxes.is_empty() {
                (*&pos.y + *size, pos.x - *size, pos.x + *size, pos.z - *size, pos.z + *size)
            } else {
                let mut top = f32::NEG_INFINITY;
                let mut min_x = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut min_z = f32::INFINITY;
                let mut max_z = f32::NEG_INFINITY;
                for cb in &motion.collider_boxes {
                    let cx = pos.x + cb.center[0];
                    let cy = pos.y + cb.center[1];
                    let cz = pos.z + cb.center[2];
                    top = top.max(cy + cb.half_extents[1]);
                    min_x = min_x.min(cx - cb.half_extents[0]);
                    max_x = max_x.max(cx + cb.half_extents[0]);
                    min_z = min_z.min(cz - cb.half_extents[2]);
                    max_z = max_z.max(cz + cb.half_extents[2]);
                }
                (top, min_x, max_x, min_z, max_z)
            };
            if let Some(target) = &ent.trigger_door {
                let t = target.strip_prefix("door:").unwrap_or(target);
                let target_entity = t.parse::<usize>().ok().filter(|j| *j < entities.len()).map(|j| j as u32)
                    .or_else(|| entities.iter().position(|e| e.name.as_deref() == Some(t)).map(|j| j as u32));
                if let Some(te) = target_entity {
                    if let Some(di) = doors.iter().position(|d| d.entity == te) {
                        buttons.push(ButtonState {
                            top,
                            min_x,
                            max_x,
                            min_z,
                            max_z,
                            door_idx: di,
                        });
                    }
                }
            }
            if let Some(el) = ent.elevator {
                let offset = elevator_offset(&el, 0.0);
                elevators.push(ElevatorState {
                    entity: i as u32,
                    axis: el.axis,
                    range: el.range,
                    speed: el.speed,
                    mode: el.mode,
                    phase: el.phase,
                    last_offset: offset,
                });
            }
            if let Some(pivot) = motion.pivot {
                // Rest pose: +max_tilt puts the -X end on the ground (asset default).
                seesaws.push(SeesawState {
                    entity: i as u32,
                    pivot,
                    tilt: pivot.max_tilt,
                });
            }
        }
        let has_conveyor = map.values().any(|(_, _, m)| m.conveyor.is_some());
        let has_mud = map.values().any(|(_, _, m)| m.mud_speed_factor.is_some());
        let has_any = has_conveyor
            || has_mud
            || !doors.is_empty()
            || !buttons.is_empty()
            || !elevators.is_empty()
            || !seesaws.is_empty();
        Self { doors, buttons, elevators, seesaws, has_any }
    }
}

fn elevator_offset(def: &ElevatorDef, time: f32) -> f32 {
    elevator_offset_values(def.mode, def.range, def.speed, def.phase, time)
}

fn elevator_offset_values(
    mode: crate::scenario::ElevatorMode,
    range: f32,
    speed: f32,
    phase: f32,
    time: f32,
) -> f32 {
    let range = range.max(0.0);
    let cycle = match mode {
        crate::scenario::ElevatorMode::PingPong => 2.0 * range,
        crate::scenario::ElevatorMode::Loop => range,
    };
    if cycle <= 1.0e-6 {
        return 0.0;
    }
    let d = (phase * cycle + time * speed).rem_euclid(cycle);
    match mode {
        crate::scenario::ElevatorMode::PingPong => {
            if d <= range { d } else { 2.0 * range - d }
        }
        crate::scenario::ElevatorMode::Loop => d,
    }
}

fn static_surface_area(pos: Vec3, size: f32, motion: &Motion) -> (f32, f32, f32, f32, f32) {
    if motion.collider_boxes.is_empty() {
        return (pos.y + size, pos.x - size, pos.x + size, pos.z - size, pos.z + size);
    }
    let mut top = f32::NEG_INFINITY;
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for cb in &motion.collider_boxes {
        let cx = pos.x + cb.center[0];
        let cy = pos.y + cb.center[1];
        let cz = pos.z + cb.center[2];
        top = top.max(cy + cb.half_extents[1]);
        min_x = min_x.min(cx - cb.half_extents[0]);
        max_x = max_x.max(cx + cb.half_extents[0]);
        min_z = min_z.min(cz - cb.half_extents[2]);
        max_z = max_z.max(cz + cb.half_extents[2]);
    }
    (top, min_x, max_x, min_z, max_z)
}

/// Top surface height of a pivot plank at world `(x, z)` or `None` outside footprint.
fn pivot_surface_at(
    pivot: &crate::scenario::PivotDef,
    base_y: f32,
    cx: f32,
    cz: f32,
    tilt: f32,
    x: f32,
    z: f32,
) -> Option<f32> {
    let cos = tilt.cos();
    let sin = tilt.sin();
    if cos <= 1.0e-4 {
        return None;
    }
    let dx = x - cx;
    let dz = z - cz;
    if dz.abs() > pivot.half_width + 1.0e-6 {
        return None;
    }
    let half_t = pivot.thickness * 0.5;
    let s = (dx + half_t * sin) / cos;
    if s.abs() > pivot.half_length + 1.0e-6 {
        return None;
    }
    let pivot_y = base_y + pivot.pivot_height;
    Some(pivot_y + dx * (sin / cos) + half_t / cos)
}

/// Highest pivot-plank top under the body's footprint (box corners or center).
fn pivot_support_surface(
    pivot: &crate::scenario::PivotDef,
    base_y: f32,
    cx: f32,
    cz: f32,
    tilt: f32,
    p: Vec3,
    half: f32,
    is_box: bool,
) -> Option<f32> {
    let mut best: Option<f32> = None;
    let mut consider = |x: f32, z: f32| {
        if let Some(s) = pivot_surface_at(pivot, base_y, cx, cz, tilt, x, z) {
            best = Some(best.map_or(s, |b: f32| b.max(s)));
        }
    };
    if is_box {
        consider(p.x, p.z);
        consider(p.x - half, p.z - half);
        consider(p.x + half, p.z - half);
        consider(p.x - half, p.z + half);
        consider(p.x + half, p.z + half);
    } else {
        consider(p.x, p.z);
    }
    best
}

/// The headless simulation world: deterministic, fixed-timestep, serializable.
pub struct Simulation {
    config: SimConfig,
    rng: DeterministicRng,
    world: World,
    tick: u64,
    time: f64,
    /// Half-extent of the bouncing box (walls at ±half_extent).
    half_extent: f32,
    /// Gravity acceleration applied to `physics` bodies.
    gravity: Vec3,
    /// Linear velocity damping applied to `physics` bodies (1/s).
    damping: f32,
    /// Wall/sphere collision restitution for `physics` bodies.
    restitution: f32,
    /// Scenario-level default friction for `physics`/`static` bodies.
    friction: f32,
    /// Physics integration substeps per fixed timestep (`1..=16`).
    substeps: u32,
    /// Contact events recorded during the most recent fixed step (cleared at step start).
    events: Vec<ContactEvent>,
    /// Number of events dropped due to [`MAX_CONTACT_EVENTS_PER_STEP`] in the last step.
    events_dropped: usize,
    /// True if the world contains at least one `physics` or `static` body. Fixed for
    /// the lifetime of the world (behaviors are fixed at spawn); bounce-only worlds
    /// take the legacy fast stepping path.
    has_physics: bool,
    /// True if the world contains any legacy `bounce` body (skips the bounce pass for
    /// physics-only scenarios).
    has_bounce: bool,
    /// True if the world contains any `static` collider (skips static snapshot scans).
    has_static: bool,
    /// Reused collision-resolution scratch buffers (no per-step allocations).
    physics_scratch: PhysicsScratch,
    /// Set when built from a scenario; `reset()` rebuilds from it.
    scenario: Option<Scenario>,
    /// Active carry relation (excluded from physics/collisions while held).
    carried: Option<CarryState>,
    /// Buttons/doors/elevators runtime state (deterministic, snapshot-safe).
    mechanics: Mechanics,
}

impl Clone for Simulation {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            rng: self.rng.clone(),
            world: clone_world(&self.world),
            tick: self.tick,
            time: self.time,
            half_extent: self.half_extent,
            gravity: self.gravity,
            damping: self.damping,
            restitution: self.restitution,
            friction: self.friction,
            substeps: self.substeps,
            events: self.events.clone(),
            events_dropped: self.events_dropped,
            has_physics: self.has_physics,
            has_bounce: self.has_bounce,
            has_static: self.has_static,
            physics_scratch: self.physics_scratch.clone(),
            scenario: self.scenario.clone(),
            carried: self.carried,
            mechanics: self.mechanics.clone(),
        }
    }
}

impl Simulation {
    pub fn new(config: SimConfig) -> Self {
        let config = config.sanitized();
        let mut sim = Self {
            rng: DeterministicRng::new(config.seed),
            world: World::new(),
            tick: 0,
            time: 0.0,
            config,
            half_extent: 1.0,
            gravity: Vec3::from_array(DEFAULT_GRAVITY),
            damping: 0.0,
            restitution: DEFAULT_RESTITUTION,
            friction: DEFAULT_FRICTION,
            substeps: 1,
            events: Vec::new(),
            events_dropped: 0,
            has_physics: false,
            has_bounce: false,
            has_static: false,
            physics_scratch: PhysicsScratch::default(),
            scenario: None,
            carried: None,
            mechanics: Mechanics::default(),
        };
        sim.rebuild();
        sim
    }

    /// Crate-internal constructor used by `Scenario::build`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_scenario_parts(
        config: SimConfig,
        world: World,
        half_extent: f32,
        gravity: [f32; 3],
        damping: f32,
        restitution: f32,
        friction: f32,
        substeps: u32,
        rng: DeterministicRng,
        scenario: Scenario,
    ) -> Self {
        let mut has_physics = false;
        let mut has_bounce = false;
        let mut has_static = false;
        for m in world.query::<&Motion>().iter() {
            match m.behavior {
                Behavior::Bounce => has_bounce = true,
                Behavior::Physics => has_physics = true,
                Behavior::Static => has_static = true,
            }
        }
        let mechanics = Mechanics::from_parts(&scenario, &world);
        Self {
            config,
            rng,
            world,
            tick: 0,
            time: 0.0,
            half_extent,
            gravity: Vec3::from_array(gravity),
            damping,
            restitution,
            friction,
            substeps: substeps.max(1),
            events: Vec::new(),
            events_dropped: 0,
            has_physics,
            has_bounce,
            has_static,
            physics_scratch: PhysicsScratch::default(),
            scenario: Some(scenario),
            carried: None,
            mechanics,
        }
    }

    pub fn half_extent(&self) -> f32 {
        self.half_extent
    }

    /// Gravity vector applied to `physics` bodies.
    pub fn gravity(&self) -> [f32; 3] {
        self.gravity.to_array()
    }

    /// Linear damping coefficient (1/s) applied to `physics` bodies.
    pub fn damping(&self) -> f32 {
        self.damping
    }

    /// Restitution for `physics` body walls and sphere-sphere collisions.
    pub fn restitution(&self) -> f32 {
        self.restitution
    }

    /// Scenario-level default friction coefficient for `physics`/`static` bodies.
    pub fn friction(&self) -> f32 {
        self.friction
    }

    /// Physics integration substeps per fixed timestep.
    pub fn substeps(&self) -> u32 {
        self.substeps
    }

    pub fn config(&self) -> &SimConfig {
        &self.config
    }

    /// Scenario this simulation was built from, if any (includes kind shape
    /// hints and per-kind parameters).
    pub fn scenario(&self) -> Option<&Scenario> {
        self.scenario.as_ref()
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    /// Reset state using the current config (or stored scenario, if built from one).
    pub fn reset(&mut self) {
        if let Some(scenario) = self.scenario.clone() {
            if let Ok(fresh) = scenario.build() {
                *self = fresh;
                return;
            }
        }
        self.rebuild();
    }

    /// Reset with new seed and particle count (fixed_dt is kept; clears scenario).
    pub fn reset_with(&mut self, seed: u64, particle_count: u32) {
        self.config.seed = seed;
        self.config.particle_count = particle_count.clamp(1, 16_384);
        self.scenario = None;
        self.half_extent = 1.0;
        self.gravity = Vec3::from_array(DEFAULT_GRAVITY);
        self.damping = 0.0;
        self.restitution = DEFAULT_RESTITUTION;
        self.friction = DEFAULT_FRICTION;
        self.substeps = 1;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rng = DeterministicRng::new(self.config.seed);
        self.world = World::new();
        self.tick = 0;
        self.time = 0.0;
        self.events.clear();
        self.events_dropped = 0;
        self.has_physics = false;
        self.has_bounce = true;
        self.has_static = false;
        self.carried = None;
        self.mechanics = Mechanics::default();
        let extent = self.half_extent;
        let inner = 0.6 * extent;

        for id in 0..self.config.particle_count {
            // Start inside the box so the first frames are not dominated by wall hits.
            let position = Vec3::new(
                self.rng.range_f32(-inner, inner),
                self.rng.range_f32(-inner, inner),
                self.rng.range_f32(-inner, inner),
            );
            let dir = loop {
                let v = Vec3::new(
                    self.rng.range_f32(-1.0, 1.0),
                    self.rng.range_f32(-1.0, 1.0),
                    self.rng.range_f32(-1.0, 1.0),
                );
                if v.length_squared() > 1.0e-4 {
                    break v.normalize();
                }
            };
            let speed = self.rng.range_f32(0.25, 0.95);
            let size = self.rng.range_f32(0.03, 0.06);
            self.world.spawn((
                ParticleId(id),
                Position(position),
                Velocity(dir * speed),
                Body { size },
                Motion {
                    behavior: Behavior::Bounce,
                    shape: Shape::Cube,
                    friction: 0.0,
                    restitution: DEFAULT_RESTITUTION,
                    damping: 0.0,
                    collider_boxes: Vec::new(),
                    collider_ramp: None,
                    collider_arc: None,
                    conveyor: None,
                    trigger_door: None,
                    door: None,
                    elevator: None,
                    mud_speed_factor: None,
                    pivot: None,
                    capsule_seg: 0.0,
                },
            ));
        }
    }

    fn open_door_ids(&self) -> Vec<u32> {
        self.mechanics
            .doors
            .iter()
            .filter(|d| d.progress >= 0.5)
            .map(|d| d.entity)
            .collect()
    }

    /// Current open progress (0 closed .. 1 open) of a door entity.
    pub fn door_progress(&self, entity: u32) -> Option<f32> {
        self.mechanics.doors.iter().find(|d| d.entity == entity).map(|d| d.progress)
    }

    /// Door open progress for all door entities (sorted by entity id).
    pub fn door_progress_map(&self) -> BTreeMap<u32, f32> {
        self.mechanics.doors.iter().map(|d| (d.entity, d.progress)).collect()
    }

    /// Door open style (`swing`/`slide`) for a door entity.
    pub fn door_open_kind(&self, entity: u32) -> Option<crate::scenario::DoorOpen> {
        self.mechanics.doors.iter().find(|d| d.entity == entity).map(|d| d.open)
    }

    /// Whether a door entity is configured interactive (`door.interact = true`).
    pub fn is_interact_door(&self, entity: u32) -> bool {
        self.mechanics.doors.iter().any(|d| d.entity == entity && d.interact)
    }

    /// Entity ids of all interactive doors (ascending).
    pub fn interact_door_ids(&self) -> Vec<u32> {
        self.mechanics.doors.iter().filter(|d| d.interact).map(|d| d.entity).collect()
    }

    /// Toggle an interactive door's target state (`true` = open, `false` = closed).
    /// Returns `Some(new_want_open)` when `entity` is an interactive door;
    /// non-interactive/button doors and non-door entities return `None` and are
    /// unchanged. Progress animates in subsequent simulation steps and exposes
    /// through `door_progress`/`open_door_ids`; included in snapshots/hashes via
    /// the enclosed simulation state.
    pub fn toggle_interact_door(&mut self, entity: u32) -> Option<bool> {
        let d = self.mechanics.doors.iter_mut().find(|d| d.entity == entity && d.interact)?;
        d.want_open = !d.want_open;
        Some(d.want_open)
    }

    /// Target state of an interactive door (`Some(true)` open requested,
    /// `Some(false)` closed requested, `None` if not an interactive door).
    pub fn interact_door_target(&self, entity: u32) -> Option<bool> {
        self.mechanics.doors.iter().find(|d| d.entity == entity && d.interact).map(|d| d.want_open)
    }

    /// Current kinematic elevator offset along its axis (relative to the start
    /// phase offset; the platform displacement is `offset - offset(0)`).
    pub fn elevator_offset(&self, entity: u32) -> Option<f32> {
        self.mechanics.elevators.iter().find(|e| e.entity == entity).map(|e| e.last_offset)
    }

    /// Seesaw tilt angle in radians for pivot entity `entity` (positive raises
    /// the +X end, negative lowers it), or `None` if not a pivot plank.
    pub fn seesaw_tilt(&self, entity: u32) -> Option<f32> {
        self.mechanics.seesaws.iter().find(|s| s.entity == entity).map(|s| s.tilt)
    }

    /// Seesaw tilt angle in degrees for rendering.
    pub fn seesaw_tilt_deg(&self, entity: u32) -> Option<f32> {
        self.seesaw_tilt(entity).map(|r| r.to_degrees())
    }

    /// All seesaw tilts `(entity, radians)` in deterministic entity order.
    pub fn seesaw_tilts(&self) -> Vec<(u32, f32)> {
        self.mechanics.seesaws.iter().map(|s| (s.entity, s.tilt)).collect()
    }

    /// Mud slowdown factor currently affecting `entity` (`Some(factor)` when it is
    /// a physics body resting on a mud pad, else `None`). Exposed for HUD/tests.
    pub fn mud_factor_at(&self, entity: u32) -> Option<f32> {
        let mut target: Option<(Vec3, f32)> = None;
        let mut muds: Vec<(f32, f32, f32, f32, f32, f32)> = Vec::new();
        for (id, pos, body, motion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if id.0 == entity {
                if motion.behavior != Behavior::Physics {
                    return None;
                }
                target = Some((pos.0, body.size));
            } else if motion.behavior == Behavior::Static {
                if let Some(factor) = motion.mud_speed_factor {
                    let (top, min_x, max_x, min_z, max_z) = static_surface_area(pos.0, body.size, motion);
                    muds.push((top, min_x, max_x, min_z, max_z, factor));
                }
            }
        }
        let (p, size) = target?;
        let bottom = p.y - size;
        for &(top, min_x, max_x, min_z, max_z, factor) in &muds {
            if (bottom - top).abs() <= 0.08
                && p.x >= min_x - 0.05
                && p.x <= max_x + 0.05
                && p.z >= min_z - 0.05
                && p.z <= max_z + 0.05
            {
                return Some(factor);
            }
        }
        None
    }

    fn update_mechanics(&mut self, dt: f32) {
        if !self.mechanics.has_any {
            return;
        }
        let carried = self.carried.map(|c| c.entity);
        // Buttons: pressed when a dynamic body rests on the cap area.
        let buttons = self.mechanics.buttons.clone();
        let mut pressed = vec![false; buttons.len()];
        for (bi, b) in buttons.iter().enumerate() {
            for (id, pos, body, motion) in self
                .world
                .query::<(&ParticleId, &Position, &Body, &Motion)>()
                .iter()
            {
                if Some(id.0) == carried || motion.behavior != Behavior::Physics {
                    continue;
                }
                let bottom = pos.0.y - body.size;
                if (bottom - b.top).abs() <= 0.06
                    && pos.0.x >= b.min_x - 0.02
                    && pos.0.x <= b.max_x + 0.02
                    && pos.0.z >= b.min_z - 0.02
                    && pos.0.z <= b.max_z + 0.02
                {
                    pressed[bi] = true;
                    break;
                }
            }
        }
        for di in 0..self.mechanics.doors.len() {
            let is_pressed = self
                .mechanics
                .buttons
                .iter()
                .enumerate()
                .any(|(bi, b)| b.door_idx == di && pressed[bi]);
            let d = &mut self.mechanics.doors[di];
            d.pressed = is_pressed;
            let target_open = is_pressed || (d.interact && d.want_open);
            if target_open {
                d.progress = (d.progress + 4.0 * dt).min(1.0);
            } else {
                d.progress = (d.progress - 4.0 * dt).max(0.0);
            }
        }
        // Elevators: deterministic motion + carry riders by platform delta.
        let time = (self.tick + 1) as f32 * dt;
        let elevators = self.mechanics.elevators.clone();
        let mut pos_updates: Vec<(u32, Vec3)> = Vec::new();
        for (ei, el) in elevators.iter().enumerate() {
            let new_offset = elevator_offset_values(el.mode, el.range, el.speed, el.phase, time);
            let delta = new_offset - el.last_offset;
            self.mechanics.elevators[ei].last_offset = new_offset;
            if delta.abs() < 1.0e-9 {
                continue;
            }
            let axis_idx = match el.axis {
                Axis::X => 0,
                Axis::Y => 1,
                Axis::Z => 2,
            };
            let mut entity_pos = None;
            let mut area = None;
            for (id, pos, body, motion) in self
                .world
                .query::<(&ParticleId, &Position, &Body, &Motion)>()
                .iter()
            {
                if id.0 == el.entity {
                    entity_pos = Some(pos.0);
                    area = Some(static_surface_area(pos.0, body.size, motion));
                }
            }
            let (Some(ep), Some((top, min_x, max_x, min_z, max_z))) = (entity_pos, area) else {
                continue;
            };
            let mut riders = Vec::new();
            for (id, pos, body, motion) in self
                .world
                .query::<(&ParticleId, &Position, &Body, &Motion)>()
                .iter()
            {
                if Some(id.0) == carried || motion.behavior != Behavior::Physics {
                    continue;
                }
                let bottom = pos.0.y - body.size;
                if (bottom - top).abs() <= 0.08
                    && pos.0.x >= min_x - 0.05
                    && pos.0.x <= max_x + 0.05
                    && pos.0.z >= min_z - 0.05
                    && pos.0.z <= max_z + 0.05
                {
                    riders.push((id.0, pos.0));
                }
            }
            let mut dvec = Vec3::ZERO;
            dvec[axis_idx] = delta;
            pos_updates.push((el.entity, ep + dvec));
            for (rid, rp) in riders {
                pos_updates.push((rid, rp + dvec));
            }
        }
        if !pos_updates.is_empty() {
            for (id, pos) in &mut self.world.query::<(&ParticleId, &mut Position)>() {
                if let Some((_, np)) = pos_updates.iter().find(|(uid, _)| *uid == id.0) {
                    pos.0 = *np;
                }
            }
        }
        // Conveyors: carry resting dynamic bodies up to surface speed.
        let mut surfaces = Vec::new();
        for (_id, pos, body, motion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if motion.behavior != Behavior::Static {
                continue;
            }
            if let Some(c) = motion.conveyor {
                let (top, min_x, max_x, min_z, max_z) = static_surface_area(pos.0, body.size, motion);
                surfaces.push((c, top, min_x, max_x, min_z, max_z));
            }
        }
        if !surfaces.is_empty() {
            for (id, pos, vel, body, motion) in &mut self.world.query::<(
                &ParticleId,
                &Position,
                &mut Velocity,
                &Body,
                &Motion,
            )>() {
                if Some(id.0) == carried || motion.behavior != Behavior::Physics {
                    continue;
                }
                let bottom = pos.0.y - body.size;
                for (c, top, min_x, max_x, min_z, max_z) in &surfaces {
                    if (bottom - top).abs() <= 0.07
                        && pos.0.x >= *min_x - 0.03
                        && pos.0.x <= *max_x + 0.03
                        && pos.0.z >= *min_z - 0.03
                        && pos.0.z <= *max_z + 0.03
                    {
                        let u = c.dir.vec();
                        let along = vel.0.x * u[0] + vel.0.z * u[1];
                        // Carry resting/passive bodies up to surface speed. Opposing
                        // velocity (controller input composed with surface velocity in
                        // engine-game) is left alone instead of being overwritten.
                        if along >= -1.0e-4 && along < c.speed {
                            let add = c.speed - along;
                            vel.0.x += u[0] * add;
                            vel.0.z += u[1] * add;
                        }
                    }
                }
            }
        }
        // Mud pads: slow horizontal velocity of physics bodies resting on the pad.
        let mut mud_surfaces: Vec<(f32, f32, f32, f32, f32, f32)> = Vec::new();
        for (_, pos, body, motion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if motion.behavior != Behavior::Static {
                continue;
            }
            let Some(factor) = motion.mud_speed_factor else { continue };
            let (top, min_x, max_x, min_z, max_z) = static_surface_area(pos.0, body.size, motion);
            mud_surfaces.push((top, min_x, max_x, min_z, max_z, factor));
        }
        if !mud_surfaces.is_empty() {
            for (id, pos, vel, body, motion) in &mut self.world.query::<(
                &ParticleId,
                &Position,
                &mut Velocity,
                &Body,
                &Motion,
            )>() {
                if Some(id.0) == carried || motion.behavior != Behavior::Physics {
                    continue;
                }
                let bottom = pos.0.y - body.size;
                for &(top, min_x, max_x, min_z, max_z, factor) in &mud_surfaces {
                    if (bottom - top).abs() <= 0.08
                        && pos.0.x >= min_x - 0.05
                        && pos.0.x <= max_x + 0.05
                        && pos.0.z >= min_z - 0.05
                        && pos.0.z <= max_z + 0.05
                    {
                        vel.0.x *= factor;
                        vel.0.z *= factor;
                        break;
                    }
                }
            }
        }
        // Seesaws: weight-driven tilt updates (smooth, deterministic).
        if !self.mechanics.seesaws.is_empty() {
            let mut bases: Vec<(u32, Vec3, f32)> = Vec::new();
            let mut bodies: Vec<(Vec3, f32, bool)> = Vec::new();
            for (id, pos, body, motion) in self
                .world
                .query::<(&ParticleId, &Position, &Body, &Motion)>()
                .iter()
            {
                if motion.behavior == Behavior::Static && motion.pivot.is_some() {
                    bases.push((id.0, pos.0, body.size));
                } else if motion.behavior == Behavior::Physics && Some(id.0) != carried {
                    bodies.push((pos.0, body.size, matches!(motion.shape, Shape::Box | Shape::Cube)));
                }
            }
            for ss in &mut self.mechanics.seesaws {
                let Some(&(_, base_pos, base_size)) = bases.iter().find(|(e, _, _)| *e == ss.entity) else {
                    continue;
                };
                let base_y = base_pos.y - base_size;
                let pivot = ss.pivot;
                let mut total_weight = 0.0f32;
                let mut moment = 0.0f32;
                for &(p, size, is_box) in &bodies {
                    let Some(surface) = pivot_support_surface(
                        &pivot,
                        base_y,
                        base_pos.x,
                        base_pos.z,
                        ss.tilt,
                        p,
                        size,
                        is_box,
                    ) else {
                        continue;
                    };
                    let bottom = p.y - size;
                    if (bottom - surface).abs() > 0.09 {
                        continue;
                    }
                    let weight = if is_box { size * size * size } else { size * size };
                    let dx = p.x - base_pos.x;
                    total_weight += weight;
                    moment += weight * dx;
                }
                let target = if total_weight <= 1.0e-6 {
                    // Empty: rest with the -X end on the ground (+tilt raises +X).
                    pivot.max_tilt
                } else if moment.abs() <= total_weight * pivot.half_length * 0.02 {
                    // Balanced near the pivot: settle level.
                    0.0
                } else if moment > 0.0 {
                    // Loaded +X side lowers -> negative tilt.
                    -pivot.max_tilt
                } else {
                    pivot.max_tilt
                };
                let max_step = pivot.tilt_speed * dt;
                let delta = (target - ss.tilt).clamp(-max_step, max_step);
                ss.tilt = (ss.tilt + delta).clamp(-pivot.max_tilt, pivot.max_tilt);
            }
        }
    }

    /// Advance one fixed timestep.
    ///
    /// `bounce` bodies keep the legacy linear motion + elastic wall reflection.
    /// `physics` bodies integrate gravity/damping/wall restitution/friction over
    /// `substeps` equal sub-intervals `dt / substeps`, with swept static-obstacle
    /// checks each substep (no tunneling through static obstacles at any speed),
    /// then resolve sphere-sphere collisions (equal-density spheres, impulse with
    /// per-entity restitution, deterministic ordering by entity id).
    pub fn step(&mut self) {
        let dt = self.config.fixed_dt;
        if !self.has_physics {
            self.step_bounce_only(dt);
            return;
        }
        self.update_mechanics(dt);
        let open_doors = self.open_door_ids();
        let half_extent = self.half_extent;
        let gravity = self.gravity;
        let substeps = self.substeps.max(1) as u32;
        let h = dt / substeps as f32;
        // Reuse the event buffer and scratch allocations across steps.
        let mut new_events = std::mem::take(&mut self.events);
        new_events.clear();
        self.events_dropped = 0;
        let mut dropped = 0usize;
        let mut scratch = std::mem::take(&mut self.physics_scratch);

        // Legacy bounce bodies integrate once per fixed step (unchanged).
        if self.has_bounce {
            for (id, pos, vel, body, motion) in &mut self.world.query::<(
                &ParticleId,
                &mut Position,
                &mut Velocity,
                &Body,
                &Motion,
            )>() {
                if motion.behavior != Behavior::Bounce {
                    continue;
                }
                pos.0 += vel.0 * dt;
                let bound = half_extent - body.size;
                for axis in 0..3 {
                    if pos.0[axis] > bound {
                        pos.0[axis] = 2.0 * bound - pos.0[axis];
                        let impact = vel.0[axis];
                        vel.0[axis] = -vel.0[axis];
                        if impact > 0.0 && axis_enum(axis).is_some() {
                            record_contact(
                                &mut new_events,
                                &mut dropped,
                                ContactEvent::Wall {
                                    entity: id.0,
                                    axis: axis_enum(axis).unwrap(),
                                    side: 1,
                                    speed: impact,
                                },
                            );
                        }
                    } else if pos.0[axis] < -bound {
                        pos.0[axis] = -2.0 * bound - pos.0[axis];
                        let impact = -vel.0[axis];
                        vel.0[axis] = -vel.0[axis];
                        if impact > 0.0 && axis_enum(axis).is_some() {
                            record_contact(
                                &mut new_events,
                                &mut dropped,
                                ContactEvent::Wall {
                                    entity: id.0,
                                    axis: axis_enum(axis).unwrap(),
                                    side: -1,
                                    speed: impact,
                                },
                            );
                        }
                    }
                }
            }
        }

        // Static collider snapshot for swept checks (sorted by id for determinism).
        scratch.statics.clear();
        scratch.ramps.clear();
        scratch.arcs.clear();
        scratch.pivots.clear();
        let seesaw_tilts: Vec<(u32, f32)> = self
            .mechanics
            .seesaws
            .iter()
            .map(|s| (s.entity, s.tilt))
            .collect();
        if self.has_static {
            for (id, pos, body, motion) in &mut self.world
                .query::<(&ParticleId, &Position, &Body, &Motion)>()
            {
                if motion.behavior == Behavior::Static && !open_doors.contains(&id.0) {
                    if let Some(pivot) = motion.pivot {
                        let tilt = seesaw_tilts
                            .iter()
                            .find(|(e, _)| *e == id.0)
                            .map(|(_, t)| *t)
                            .unwrap_or(pivot.max_tilt);
                        scratch.pivots.push(PivotCollider::new(
                            id.0,
                            pos.0,
                            body.size,
                            pivot,
                            tilt,
                            motion.friction.clamp(0.0, MAX_FRICTION),
                        ));
                        continue;
                    }
                    let friction = motion.friction.clamp(0.0, MAX_FRICTION);
                    let restitution = motion.restitution.clamp(0.0, 1.0);
                    if let Some(ramp) = motion.collider_ramp {
                        scratch.ramps.push(RampCollider::new(
                            id.0,
                            pos.0,
                            body.size,
                            ramp,
                            friction,
                        ));
                    }
                    if let Some(arc) = motion.collider_arc {
                        scratch.arcs.push(ArcCollider::new(id.0, pos.0, body.size, arc));
                    }
                    if motion.collider_boxes.is_empty() && motion.collider_ramp.is_none() && motion.collider_arc.is_none() {
                        scratch.statics.push(StaticCollider {
                            id: id.0,
                            pos: pos.0,
                            size: body.size,
                            friction,
                            restitution,
                            is_box: matches!(motion.shape, Shape::Box | Shape::Cube),
                            half: Vec3::splat(body.size),
                            part: 0,
                        });
                    } else {
                        for (pi, cb) in motion.collider_boxes.iter().enumerate() {
                            let half = Vec3::from_array(cb.half_extents);
                            scratch.statics.push(StaticCollider {
                                id: id.0,
                                pos: pos.0 + Vec3::from_array(cb.center),
                                size: half.max_element(),
                                friction,
                                restitution,
                                is_box: true,
                                half,
                                part: (pi + 1) as u16,
                            });
                        }
                    }
                }
            }
            scratch
                .statics
                .sort_unstable_by_key(|s| (s.id, s.part));
            scratch.ramps.sort_unstable_by_key(|r| r.id);
            scratch.arcs.sort_unstable_by_key(|a| a.id);
            scratch.pivots.sort_unstable_by_key(|p| p.id);
        }
        let carried_entity = self.carried.map(|c| c.entity);
        for _ in 0..substeps {
            let statics = &scratch.statics;
            scratch.ramp_prev.clear();
            for (id, pos, vel, body, motion) in &mut self.world.query::<(
                &ParticleId,
                &mut Position,
                &mut Velocity,
                &Body,
                &Motion,
            )>() {
                if motion.behavior != Behavior::Physics || Some(id.0) == carried_entity {
                    continue;
                }
                let mut p = pos.0;
                let mut v = vel.0;
                let damping = motion.damping.clamp(0.0, MAX_DAMPING);
                let restitution = motion.restitution.clamp(0.0, 1.0);
                let friction = motion.friction.clamp(0.0, MAX_FRICTION);
                v += gravity * h;
                if damping > 0.0 {
                    v *= 1.0 / (1.0 + damping * h);
                }
                let p_start = p;
                scratch.ramp_prev.push((id.0, p_start));
                p += v * h;
                // Swept static-obstacle check: stop at first contact along the
                // substep segment instead of tunneling through.
                if !statics.is_empty() {
                    let is_box = matches!(motion.shape, Shape::Box | Shape::Cube);
                    p = if is_box {
                        sweep_static_obstacles_box(
                            id.0,
                            p_start,
                            p,
                            &mut v,
                            body.size,
                            friction,
                            restitution,
                            statics,
                            &mut new_events,
                            &mut dropped,
                        )
                    } else {
                        sweep_static_obstacles(
                            id.0,
                            p_start,
                            p,
                            &mut v,
                            body.size,
                            motion.capsule_seg,
                            friction,
                            restitution,
                            statics,
                            &mut new_events,
                            &mut dropped,
                        )
                    };
                }
                respond_wall(
                    id.0,
                    &mut p,
                    &mut v,
                    body.size,
                    motion.capsule_seg,
                    half_extent,
                    restitution,
                    friction,
                    &mut new_events,
                    &mut dropped,
                );
                pos.0 = p;
                vel.0 = v;
            }
            self.resolve_physics_collisions(
                half_extent,
                &mut new_events,
                &mut dropped,
                &mut scratch,
            );
            if !scratch.ramps.is_empty() {
                self.resolve_ramp_contacts(&scratch.ramps, &scratch.ramp_prev, gravity, h);
            }
            if !scratch.pivots.is_empty() {
                self.resolve_pivot_contacts(&scratch.pivots, &scratch.ramp_prev, gravity, h);
            }
            if !scratch.arcs.is_empty() {
                self.resolve_arc_contacts(&scratch.arcs);
            }
        }
        self.time += dt as f64;
        self.tick += 1;
        self.events = new_events;
        self.events_dropped = dropped;
        self.physics_scratch = scratch;
        self.sync_carried();
    }

    /// Legacy bounce-only fast path: no physics pre-pass, broad phase, collision
    /// buffer or substep loop; identical bounce math, wall events and state hash.
    fn step_bounce_only(&mut self, dt: f32) {
        let half_extent = self.half_extent;
        self.events.clear();
        self.events_dropped = 0;
        let world = &mut self.world;
        let events = &mut self.events;
        let dropped = &mut self.events_dropped;
        for (id, pos, vel, body) in &mut world.query::<(
            &ParticleId,
            &mut Position,
            &mut Velocity,
            &Body,
        )>() {
            pos.0 += vel.0 * dt;
            let bound = half_extent - body.size;
            for axis in 0..3 {
                if pos.0[axis] > bound {
                    pos.0[axis] = 2.0 * bound - pos.0[axis];
                    let impact = vel.0[axis];
                    vel.0[axis] = -vel.0[axis];
                    if impact > 0.0 {
                        if let Some(a) = axis_enum(axis) {
                            record_contact(
                                events,
                                dropped,
                                ContactEvent::Wall {
                                    entity: id.0,
                                    axis: a,
                                    side: 1,
                                    speed: impact,
                                },
                            );
                        }
                    }
                } else if pos.0[axis] < -bound {
                    pos.0[axis] = -2.0 * bound - pos.0[axis];
                    let impact = -vel.0[axis];
                    vel.0[axis] = -vel.0[axis];
                    if impact > 0.0 {
                        if let Some(a) = axis_enum(axis) {
                            record_contact(
                                events,
                                dropped,
                                ContactEvent::Wall {
                                    entity: id.0,
                                    axis: a,
                                    side: -1,
                                    speed: impact,
                                },
                            );
                        }
                    }
                }
            }
        }
        self.time += dt as f64;
        self.tick += 1;
    }

    /// Sphere-sphere collisions among `physics` (dynamic) bodies and `static`
    /// collider bodies, using a uniform grid broad phase (cell size = 2 * max
    /// radius) in deterministic id order. Static bodies have inverse mass 0
    /// (immovable). Tangential friction uses a Coulomb-clamped impulse with
    /// `mu = sqrt(friction_a * friction_b)`.
    fn resolve_physics_collisions(
        &mut self,
        half_extent: f32,
        events: &mut Vec<ContactEvent>,
        dropped: &mut usize,
        scratch: &mut PhysicsScratch,
    ) {
        scratch.bodies.clear();
        let carried_entity = self.carried.map(|c| c.entity);
        let open_doors = self.open_door_ids();
        for (id, pos, vel, body, motion) in &mut self
            .world
            .query::<(&ParticleId, &Position, &Velocity, &Body, &Motion)>()
        {
            if Some(id.0) == carried_entity {
                continue;
            }
            match motion.behavior {
                Behavior::Physics => {
                    let is_box = matches!(motion.shape, Shape::Box | Shape::Cube);
                    let inv_mass = if is_box {
                        1.0 / (body.size * body.size * body.size).max(1.0e-8)
                    } else {
                        1.0 / (body.size * body.size).max(1.0e-8)
                    };
                    scratch.bodies.push(PhysicsState {
                        id: id.0,
                        pos: pos.0,
                        vel: vel.0,
                        size: body.size,
                        friction: motion.friction.clamp(0.0, MAX_FRICTION),
                        restitution: motion.restitution.clamp(0.0, 1.0),
                        is_box,
                        half: Vec3::splat(body.size),
                        part: 0,
                        capsule_seg: if is_box { 0.0 } else { motion.capsule_seg },
                        inv_mass,
                    });
                }
                Behavior::Static => {
                    if open_doors.contains(&id.0) {
                        continue;
                    }
                    if motion.pivot.is_some() {
                        continue;
                    }
                    let friction = motion.friction.clamp(0.0, MAX_FRICTION);
                    let restitution = motion.restitution.clamp(0.0, 1.0);
                    if motion.collider_boxes.is_empty() && motion.collider_ramp.is_none() && motion.collider_arc.is_none() {
                        scratch.bodies.push(PhysicsState {
                            id: id.0,
                            pos: pos.0,
                            vel: Vec3::ZERO,
                            size: body.size,
                            friction,
                            restitution,
                            is_box: matches!(motion.shape, Shape::Box | Shape::Cube),
                            half: Vec3::splat(body.size),
                            part: 0,
                            capsule_seg: 0.0,
                            inv_mass: 0.0,
                        });
                    } else {
                        for (pi, cb) in motion.collider_boxes.iter().enumerate() {
                            let half = Vec3::from_array(cb.half_extents);
                            scratch.bodies.push(PhysicsState {
                                id: id.0,
                                pos: pos.0 + Vec3::from_array(cb.center),
                                vel: Vec3::ZERO,
                                size: half.max_element(),
                                friction,
                                restitution,
                                is_box: true,
                                half,
                                part: (pi + 1) as u16,
                                capsule_seg: 0.0,
                                inv_mass: 0.0,
                            });
                        }
                    }
                }
                Behavior::Bounce => {}
            }
        }
        if scratch.bodies.len() < 2 || !scratch.bodies.iter().any(|b| b.inv_mass > 0.0) {
            return;
        }
        if !scratch.bodies.is_sorted_by_key(|b| (b.id, b.part)) {
            scratch
                .bodies
                .sort_unstable_by_key(|b| (b.id, b.part));
        }
        let n = scratch.bodies.len();
        let max_r = scratch
            .bodies
            .iter()
            .map(|b| b.size + b.capsule_seg)
            .fold(0.005_f32, f32::max);
        let cell = (2.0 * max_r).max(1.0e-3);
        scratch.keys.clear();
        let mut min_k = (i32::MAX, i32::MAX, i32::MAX);
        let mut max_k = (i32::MIN, i32::MIN, i32::MIN);
        for b in &scratch.bodies {
            let k = cell_key(b.pos, cell);
            min_k.0 = min_k.0.min(k.0);
            min_k.1 = min_k.1.min(k.1);
            min_k.2 = min_k.2.min(k.2);
            max_k.0 = max_k.0.max(k.0);
            max_k.1 = max_k.1.max(k.1);
            max_k.2 = max_k.2.max(k.2);
            scratch.keys.push(k);
        }
        let dim_x = max_k.0 as i64 - min_k.0 as i64 + 1;
        let dim_y = max_k.1 as i64 - min_k.1 as i64 + 1;
        let dim_z = max_k.2 as i64 - min_k.2 as i64 + 1;
        let cells = (dim_x as u64)
            .saturating_mul(dim_y as u64)
            .saturating_mul(dim_z as u64);
        let use_dense = cells <= DENSE_GRID_LIMIT as u64;
        let mut stride_x = 0usize;
        let mut stride_y = 0usize;
        if use_dense {
            let nx = dim_x as usize;
            let ny = dim_y as usize;
            let nz = dim_z as usize;
            stride_y = nz;
            stride_x = ny * nz;
            let cells = nx * ny * nz;
            if scratch.dense_head.len() < cells {
                scratch.dense_head.resize(cells, -1);
                scratch.dense_gen.resize(cells, 0);
            }
            scratch.dense_gen_cur = scratch.dense_gen_cur.wrapping_add(1);
            if scratch.dense_gen_cur == 0 {
                for g in &mut scratch.dense_gen {
                    *g = 0;
                }
                scratch.dense_gen_cur = 1;
            }
            let generation = scratch.dense_gen_cur;
            if scratch.next.len() < n {
                scratch.next.resize(n, -1);
            }
            for i in 0..n {
                let k = scratch.keys[i];
                let idx = (k.0 - min_k.0) as usize * stride_x
                    + (k.1 - min_k.1) as usize * stride_y
                    + (k.2 - min_k.2) as usize;
                scratch.next[i] = -1;
                if scratch.dense_gen[idx] != generation {
                    scratch.dense_gen[idx] = generation;
                    scratch.dense_head[idx] = i as i32;
                } else {
                    scratch.next[i] = scratch.dense_head[idx];
                    scratch.dense_head[idx] = i as i32;
                }
            }
        } else {
            let cap = grid_capacity(n);
            scratch.slots.clear();
            scratch
                .slots
                .resize(cap, GridSlot { key: (0, 0, 0), head: -1 });
            scratch.next.clear();
            scratch.next.resize(n, -1);
            let mask = cap - 1;
            for i in 0..n {
                let key = scratch.keys[i];
                let mut slot = cell_hash(key) & mask;
                loop {
                    let head = scratch.slots[slot].head;
                    if head < 0 {
                        scratch.slots[slot].key = key;
                        scratch.slots[slot].head = i as i32;
                        break;
                    }
                    if scratch.slots[slot].key == key {
                        scratch.next[i] = head;
                        scratch.slots[slot].head = i as i32;
                        break;
                    }
                    slot = (slot + 1) & mask;
                }
            }
        }
        // Pairs are processed in the same deterministic order as before:
        // outer i ascending, inner j > i ascending.
        let mask = grid_capacity(n) - 1;
        let word_count = (n + 63) / 64;
        if scratch.cand_bits.len() < word_count {
            scratch.cand_bits.resize(word_count, 0);
        }
        for i in 0..n {
            for b in &mut scratch.cand_bits[..word_count] {
                *b = 0;
            }
            let key = scratch.keys[i];
            if use_dense {
                let generation = scratch.dense_gen_cur;
                for dx in -1..=1 {
                    let kx = key.0 + dx;
                    if kx < min_k.0 || kx > max_k.0 {
                        continue;
                    }
                    let base_x = (kx - min_k.0) as usize * stride_x;
                    for dy in -1..=1 {
                        let ky = key.1 + dy;
                        if ky < min_k.1 || ky > max_k.1 {
                            continue;
                        }
                        let base_xy = base_x + (ky - min_k.1) as usize * stride_y;
                        for dz in -1..=1 {
                            let kz = key.2 + dz;
                            if kz < min_k.2 || kz > max_k.2 {
                                continue;
                            }
                            let idx = base_xy + (kz - min_k.2) as usize;
                            if scratch.dense_gen[idx] != generation {
                                continue;
                            }
                            let mut cur = scratch.dense_head[idx];
                            while cur >= 0 {
                                let j = cur as usize;
                                if j > i {
                                    scratch.cand_bits[j >> 6] |= 1u64 << (j & 63);
                                }
                                cur = scratch.next[j];
                            }
                        }
                    }
                }
            } else {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            let nk = (key.0 + dx, key.1 + dy, key.2 + dz);
                            let mut slot = cell_hash(nk) & mask;
                            loop {
                                let head = scratch.slots[slot].head;
                                if head < 0 {
                                    break;
                                }
                                if scratch.slots[slot].key == nk {
                                    let mut cur = head;
                                    while cur >= 0 {
                                        let j = cur as usize;
                                        if j > i {
                                            scratch.cand_bits[j >> 6] |= 1u64 << (j & 63);
                                        }
                                        cur = scratch.next[j];
                                    }
                                    break;
                                }
                                slot = (slot + 1) & mask;
                            }
                        }
                    }
                }
            }
            let bodies = &mut scratch.bodies;
            let bits = &scratch.cand_bits;
            for w_idx in (i >> 6)..word_count {
                let mut w = bits[w_idx];
                if w_idx == (i >> 6) {
                    let rem = i & 63;
                    if rem == 63 {
                        w = 0;
                    } else {
                        w &= !0u64 << (rem + 1);
                    }
                }
                while w != 0 {
                    let bit = w.trailing_zeros() as usize;
                    let j = (w_idx << 6) + bit;
                    w &= w - 1;
                    if bodies[i].is_box && bodies[j].is_box {
                        let sum = bodies[i].size + bodies[j].size;
                        if (bodies[j].pos.x - bodies[i].pos.x).abs() >= sum
                            || (bodies[j].pos.y - bodies[i].pos.y).abs() >= sum
                            || (bodies[j].pos.z - bodies[i].pos.z).abs() >= sum
                        {
                            continue;
                        }
                    }
                    resolve_pair_dispatch(bodies, i, j, events, dropped);
                }
            }
        }
        for b in &mut scratch.bodies {
            if b.inv_mass == 0.0 {
                continue;
            }
            let bound = (half_extent - b.size).max(0.0);
            if b.capsule_seg > 0.0 {
                let lower = -bound;
                let upper = (half_extent - b.size - b.capsule_seg).max(lower);
                b.pos.x = b.pos.x.clamp(-bound, bound);
                b.pos.z = b.pos.z.clamp(-bound, bound);
                b.pos.y = b.pos.y.clamp(lower, upper);
            } else {
                for axis in 0..3 {
                    b.pos[axis] = b.pos[axis].clamp(-bound, bound);
                }
            }
        }
        for (id, pos, vel, _body, motion) in &mut self
            .world
            .query::<(&ParticleId, &mut Position, &mut Velocity, &Body, &Motion)>()
        {
            if motion.behavior != Behavior::Physics {
                continue;
            }
            if let Ok(idx) = scratch.bodies.binary_search_by_key(&(id.0, 0u16), |b| (b.id, b.part)) {
                pos.0 = scratch.bodies[idx].pos;
                vel.0 = scratch.bodies[idx].vel;
            }
        }
    }

    /// Block dynamic bodies against static curved-wall arc colliders.
    /// Apply static seesaw pivot-plank support to physics bodies for one substep
    /// (one-sided support surface; deterministic entity order; carried skipped).
    fn resolve_pivot_contacts(
        &mut self,
        pivots: &[PivotCollider],
        prev: &[(u32, Vec3)],
        gravity: Vec3,
        h: f32,
    ) {
        let carried_entity = self.carried.map(|c| c.entity);
        for (id, pos, vel, body, motion) in &mut self.world.query::<(
            &ParticleId,
            &mut Position,
            &mut Velocity,
            &Body,
            &Motion,
        )>() {
            if motion.behavior != Behavior::Physics || Some(id.0) == carried_entity {
                continue;
            }
            let is_box = matches!(motion.shape, Shape::Box | Shape::Cube);
            let mut p = pos.0;
            let mut v = vel.0;
            let p0 = prev.iter().find(|(pid, _)| *pid == id.0).map(|(_, q)| *q);
            let mut touched = false;
            for pivot in pivots {
                if pivot.id == id.0 {
                    continue;
                }
                let mut surface = pivot.support_surface(p, body.size, is_box);
                if let Some(p0) = p0 {
                    for k in 1..=4 {
                        let t = k as f32 / 4.0;
                        let q = p0.lerp(p, t);
                        if let Some(s) = pivot.support_surface(q, body.size, is_box) {
                            if q.y - body.size < s {
                                surface = Some(surface.map_or(s, |cur: f32| cur.max(s)));
                            }
                        }
                    }
                }
                let Some(surface) = surface else {
                    continue;
                };
                let n = pivot.normal();
                let bottom = p.y - body.size;
                if bottom >= surface {
                    // Moving-tilt contact: follow the plank downward while it
                    // rotates away under a resting body (never pull a jumper up).
                    if bottom - surface <= 0.12 && v.dot(n) <= 0.05 {
                        p.y = surface + body.size;
                        let vn = v.dot(n);
                        if vn < 0.0 {
                            v -= n * vn;
                        }
                        touched = true;
                    }
                    continue;
                }
                p.y = surface + body.size;
                let vn = v.dot(n);
                if vn < 0.0 {
                    v -= n * vn;
                }
                // Pivot planks are grippy so standing bodies ride the tilt instead of sliding off.
                let mu = pivot.friction.clamp(0.0, MAX_FRICTION).max(motion.friction.clamp(0.0, MAX_FRICTION));
                if mu > 0.0 {
                    let gn = (-gravity.dot(n)).max(0.0);
                    let vt = v - n * v.dot(n);
                    let slip = vt.length();
                    if slip > 1.0e-8 && gn > 0.0 {
                        let reduce = (mu * gn * h).min(slip);
                        v -= (vt / slip) * reduce;
                    }
                }
                touched = true;
            }
            if touched {
                pos.0 = p;
                vel.0 = v;
            }
        }
    }

    fn resolve_arc_contacts(&mut self, arcs: &[ArcCollider]) {
        let carried = self.carried.map(|c| c.entity);
        for (id, pos, vel, body, motion) in &mut self.world.query::<(
            &ParticleId,
            &mut Position,
            &mut Velocity,
            &Body,
            &Motion,
        )>() {
            if Some(id.0) == carried || motion.behavior != Behavior::Physics {
                continue;
            }
            let is_box = matches!(motion.shape, Shape::Box | Shape::Cube);
            let half = if is_box { body.size * 1.4142135 } else { body.size };
            let (vmin, vmax) = if is_box {
                (pos.0.y - body.size, pos.0.y + body.size)
            } else {
                (pos.0.y - body.size, pos.0.y + motion.capsule_seg + body.size)
            };
            for arc in arcs {
                if vmax <= arc.base_y || vmin >= arc.base_y + arc.height {
                    continue;
                }
                let dx = pos.0.x - arc.cx;
                let dz = pos.0.z - arc.cz;
                let r = (dx * dx + dz * dz).sqrt();
                if r < 1.0e-5 {
                    continue;
                }
                let ang = dz.atan2(dx).to_degrees().rem_euclid(360.0);
                let d = (ang - arc.start_deg).rem_euclid(360.0);
                let tol = (half / r).atan().to_degrees();
                let inside = arc.arc_deg >= 360.0 - 1.0e-4
                    || d <= arc.arc_deg + tol
                    || d >= 360.0 - tol;
                if !inside {
                    continue;
                }
                if r + half <= arc.r_in || r - half >= arc.r_out {
                    continue;
                }
                let ux = dx / r;
                let uz = dz / r;
                let mid = 0.5 * (arc.r_in + arc.r_out);
                let (target_r, nx, nz) = if r < mid {
                    ((arc.r_in - half).max(0.0), -ux, -uz)
                } else {
                    (arc.r_out + half, ux, uz)
                };
                pos.0.x = arc.cx + ux * target_r;
                pos.0.z = arc.cz + uz * target_r;
                let vn = vel.0.x * nx + vel.0.z * nz;
                if vn < 0.0 {
                    vel.0.x -= nx * vn;
                    vel.0.z -= nz * vn;
                }
            }
        }
    }

    /// Apply static ramp heightfield support to all dynamic physics bodies for
    /// one substep (deterministic entity order; carried bodies skipped).
    fn resolve_ramp_contacts(
        &mut self,
        ramps: &[RampCollider],
        prev: &[(u32, Vec3)],
        gravity: Vec3,
        h: f32,
    ) {
        let carried_entity = self.carried.map(|c| c.entity);
        for (id, pos, vel, body, motion) in &mut self.world.query::<(
            &ParticleId,
            &mut Position,
            &mut Velocity,
            &Body,
            &Motion,
        )>() {
            if motion.behavior != Behavior::Physics || Some(id.0) == carried_entity {
                continue;
            }
            let is_box = matches!(motion.shape, Shape::Box | Shape::Cube);
            let mut p = pos.0;
            let mut v = vel.0;
            let p0 = prev.iter().find(|(pid, _)| *pid == id.0).map(|(_, q)| *q);
            let mut touched = false;
            for ramp in ramps {
                // Swept guard: sample the substep path so fast bodies cannot tunnel
                // across the footprint; use the highest surface the body was below.
                let mut surface = ramp.support_surface(p, body.size, is_box);
                if let Some(p0) = p0 {
                    for k in 1..=4 {
                        let t = k as f32 / 4.0;
                        let q = p0.lerp(p, t);
                        if let Some(s) = ramp.support_surface(q, body.size, is_box) {
                            if q.y - body.size < s {
                                surface = Some(surface.map_or(s, |cur: f32| cur.max(s)));
                            }
                        }
                    }
                }
                let Some(surface) = surface else {
                    continue;
                };
                let bottom = p.y - body.size;
                if bottom >= surface {
                    continue;
                }
                p.y = surface + body.size;
                let n = ramp.normal();
                let vn = v.dot(n);
                if vn < 0.0 {
                    v -= n * vn;
                }
                let mu = (motion.friction.clamp(0.0, MAX_FRICTION) * ramp.friction).sqrt();
                if mu > 0.0 {
                    let gn = (-gravity.dot(n)).max(0.0);
                    let vt = v - n * v.dot(n);
                    let slip = vt.length();
                    if slip > 1.0e-8 && gn > 0.0 {
                        let reduce = (mu * gn * h).min(slip);
                        v -= (vt / slip) * reduce;
                    }
                }
                touched = true;
            }
            if touched {
                pos.0 = p;
                vel.0 = v;
            }
        }
    }

    /// Advance by `steps` fixed timesteps.
    pub fn step_n(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step();
        }
    }

    /// Contact events recorded during the most recent fixed step (deterministic
    /// order, capped at [`MAX_CONTACT_EVENTS_PER_STEP`]). Not part of state/hash.
    pub fn events(&self) -> &[ContactEvent] {
        &self.events
    }

    /// Take and clear the contact events of the most recent step.
    pub fn take_events(&mut self) -> Vec<ContactEvent> {
        std::mem::take(&mut self.events)
    }

    /// Number of contact events recorded in the most recent fixed step.
    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    /// Number of events dropped by the per-step cap in the most recent fixed step.
    pub fn events_dropped(&self) -> usize {
        self.events_dropped
    }

    // Contact event cap. Not part of state/hash.

    /// Apply one deterministic per-entity control action. Validation happens before
    /// any mutation: on error the simulation state is unchanged. Unknown entity ids
    /// and non-finite/out-of-range values return a clear [`ActionError`].
    pub fn apply_entity_action(&mut self, action: EntityAction) -> Result<(), ActionError> {
        let entity = action.entity();
        let half_extent = self.half_extent;
        let entity_count = self.world.query::<&ParticleId>().iter().count();
        let mut found = false;
        for (id, pos, vel, body) in
            &mut self
                .world
                .query::<(&ParticleId, &mut Position, &mut Velocity, &mut Body)>()
        {
            if id.0 != entity {
                continue;
            }
            found = true;
            apply_action_to_entity(entity, pos, vel, body, action, half_extent)?;
            break;
        }
        if !found {
            return Err(ActionError::new(
                Some(entity),
                "entity",
                format!(
                    "unknown entity id {entity}; expected 0..{entity_count}"
                ),
            ));
        }
        Ok(())
    }

    /// Apply a sequence of entity actions in order. Stops at the first error
    /// (actions before the failing one remain applied).
    pub fn apply_entity_actions(&mut self, actions: &[EntityAction]) -> Result<(), ActionError> {
        for action in actions {
            self.apply_entity_action(*action)?;
        }
        Ok(())
    }

    /// Deterministically ordered read-only view of all particles.
    pub fn view(&self) -> Vec<ParticleView> {
        let mut out: Vec<ParticleView> = self
            .world
            .query::<(&ParticleId, &Position, &Velocity, &Body)>()
            .iter()
            .map(|(id, pos, vel, body)| ParticleView {
                id: id.0,
                position: pos.0.to_array(),
                velocity: vel.0.to_array(),
                size: body.size,
                speed: vel.0.length(),
            })
            .collect();
        out.sort_unstable_by_key(|p| p.id);
        out
    }

    /// Current surface/zone velocity (world m/s) acting on `entity`.
    ///
    /// Generic support query for input composition (conveyor belts today;
    /// wind/water zones can contribute through the same API). A body resting
    /// on a static conveyor surface gets that surface's horizontal velocity;
    /// otherwise zero.
    pub fn surface_velocity_at(&self, entity: u32) -> [f32; 3] {
        let mut target: Option<([f32; 3], f32)> = None;
        for (id, pos, body) in self
            .world
            .query::<(&ParticleId, &Position, &Body)>()
            .iter()
        {
            if id.0 == entity {
                target = Some((pos.0.to_array(), body.size));
                break;
            }
        }
        let Some((p, size)) = target else {
            return [0.0; 3];
        };
        let bottom = p[1] - size;
        let mut out = [0.0f32; 3];
        for (_sid, spos, sbody, smotion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if smotion.behavior != Behavior::Static {
                continue;
            }
            let Some(c) = smotion.conveyor else {
                continue;
            };
            let (top, min_x, max_x, min_z, max_z) =
                static_surface_area(spos.0, sbody.size, smotion);
            if (bottom - top).abs() <= 0.07
                && p[0] >= min_x - 0.03
                && p[0] <= max_x + 0.03
                && p[2] >= min_z - 0.03
                && p[2] <= max_z + 0.03
            {
                let u = c.dir.vec();
                out[0] += u[0] * c.speed;
                out[2] += u[1] * c.speed;
            }
        }
        out
    }

    /// Mechanical door swing progress in entity order: `(entity, progress)`.
    /// Part of `state_hash`; exposed for data recorders that hash a particle
    /// view directly.
    pub fn door_progress_states(&self) -> Vec<(u32, f32)> {
        self.mechanics
            .doors
            .iter()
            .map(|d| (d.entity, d.progress))
            .collect()
    }

    /// Currently carried entity id, if any.
    pub fn carried_entity(&self) -> Option<u32> {
        self.carried.map(|c| c.entity)
    }

    /// Active carry pair `(carrier, entity)`, if any.
    pub fn carried_by(&self) -> Option<(u32, u32)> {
        self.carried.map(|c| (c.carrier, c.entity))
    }

    pub fn is_carried(&self, entity: u32) -> bool {
        self.carried.is_some_and(|c| c.entity == entity)
    }

    fn entity_pos_behavior(&self, entity: u32) -> Option<(Vec3, Behavior, bool, f32)> {
        for (id, pos, body, motion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if id.0 == entity {
                return Some((pos.0, motion.behavior, matches!(motion.shape, Shape::Box | Shape::Cube), body.size));
            }
        }
        None
    }

    /// Pick the nearest grabbable movable dynamic body to `carrier` within
    /// `reach`: any `physics` behavior body (any shape — box/cube, sphere/ball,
    /// future shapes), excluding `carrier`, the currently carried entity, and
    /// bodies larger than `max_size` (body `size <= max_size`). Reach rule:
    /// center distance <= `reach + body.size`. Deterministic tie-break: lower
    /// distance, then lower entity id.
    pub fn nearest_grabbable(&self, carrier: u32, reach: f32, max_size: f32) -> Option<u32> {
        self.nearest_grabbable_excluding(carrier, reach, max_size, &[])
    }

    /// Same as [`Simulation::nearest_grabbable`], also excluding the listed
    /// entity ids (e.g. player entities that must not be grabbed).
    pub fn nearest_grabbable_excluding(
        &self,
        carrier: u32,
        reach: f32,
        max_size: f32,
        exclude: &[u32],
    ) -> Option<u32> {
        if max_size.is_nan() {
            return None;
        }
        let Some((cpos, _, _, _)) = self.entity_pos_behavior(carrier) else {
            return None;
        };
        let mut best: Option<(f32, u32)> = None;
        for (id, pos, body, motion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if id.0 == carrier || self.is_carried(id.0) || exclude.contains(&id.0) {
                continue;
            }
            if motion.behavior != Behavior::Physics || body.size > max_size + 1.0e-6 {
                continue;
            }
            let dist = (pos.0 - cpos).length();
            if dist > reach + body.size {
                continue;
            }
            let better = match best {
                None => true,
                Some((bd, bid)) => dist < bd - 1.0e-6 || ((dist - bd).abs() <= 1.0e-6 && id.0 < bid),
            };
            if better {
                best = Some((dist, id.0));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Backwards-compatible generic alias: nearest grabbable with no size limit.
    pub fn nearest_movable_box(&self, carrier: u32, reach: f32) -> Option<u32> {
        self.nearest_grabbable(carrier, reach, f32::INFINITY)
    }

    /// Attach a dynamic physics entity to `carrier` at offset `carrier.pos + offset`.
    /// The carried body is excluded from gravity/collisions/walls while held.
    pub fn attach_carried(
        &mut self,
        carrier: u32,
        entity: u32,
        offset: [f32; 3],
    ) -> Result<(), ActionError> {
        if carrier == entity {
            return Err(ActionError::new(Some(entity), "carried", "entity cannot carry itself"));
        }
        if offset.iter().any(|c| !c.is_finite()) {
            return Err(ActionError::new(Some(entity), "offset", "carry offset must be finite"));
        }
        let Some((_, carrier_behavior, _, _)) = self.entity_pos_behavior(carrier) else {
            return Err(ActionError::new(Some(carrier), "carrier", "carrier entity does not exist"));
        };
        if carrier_behavior == Behavior::Bounce {
            return Err(ActionError::new(Some(carrier), "carrier", "bounce body cannot carry"));
        }
        let Some((_, behavior, _, _)) = self.entity_pos_behavior(entity) else {
            return Err(ActionError::new(Some(entity), "entity", "carried entity does not exist"));
        };
        if behavior != Behavior::Physics {
            return Err(ActionError::new(
                Some(entity),
                "entity",
                "only movable dynamic physics entities can be carried",
            ));
        }
        self.carried = Some(CarryState {
            carrier,
            entity,
            offset,
        });
        self.sync_carried();
        Ok(())
    }

    /// Update the relative carry anchor and immediately snap the carried body.
    pub fn set_carry_offset(&mut self, offset: [f32; 3]) -> Result<(), ActionError> {
        if offset.iter().any(|c| !c.is_finite()) {
            return Err(ActionError::new(None, "offset", "carry offset must be finite"));
        }
        let Some(carried) = self.carried.as_mut() else {
            return Ok(());
        };
        carried.offset = offset;
        self.sync_carried();
        Ok(())
    }

    /// Release the carried body with `velocity`; returns the released entity id.
    pub fn release_carried(&mut self, velocity: [f32; 3]) -> Result<Option<u32>, ActionError> {
        for (i, c) in velocity.iter().enumerate() {
            if !c.is_finite() {
                return Err(ActionError::new(None, &format!("velocity[{i}]"), "value must be finite"));
            }
        }
        let speed = Vec3::from_array(velocity).length();
        if !speed.is_finite() || speed > MAX_ENTITY_SPEED {
            return Err(ActionError::new(
                None,
                "velocity",
                format!("speed {speed} out of range; expected 0..={MAX_ENTITY_SPEED}"),
            ));
        }
        let Some(c) = self.carried.take() else {
            return Ok(None);
        };
        for (id, vel) in &mut self.world.query::<(&ParticleId, &mut Velocity)>() {
            if id.0 == c.entity {
                vel.0 = Vec3::from_array(velocity);
                return Ok(Some(c.entity));
            }
        }
        Ok(Some(c.entity))
    }

    fn sync_carried(&mut self) {
        let Some(c) = self.carried else {
            return;
        };
        let Some((carrier_pos, _, _, _)) = self.entity_pos_behavior(c.carrier) else {
            return;
        };
        let pos = carrier_pos + Vec3::from_array(c.offset);
        for (id, p, v) in &mut self
            .world
            .query::<(&ParticleId, &mut Position, &mut Velocity)>()
        {
            if id.0 == c.entity {
                p.0 = pos;
                v.0 = Vec3::ZERO;
                return;
            }
        }
    }

    /// True when `entity` is supported from below: on the world floor, on a
    /// static collider top (box/cube, multi-box `collider_boxes`, or static
    /// sphere) or on a dynamic body top (e.g. a crate), within a small contact
    /// tolerance. Used for grounded-only jumping. Deterministic, read-only.
    pub fn is_supported(&self, entity: u32) -> bool {
        let tol = 0.04_f32;
        let htol = 0.05_f32;
        let mut target: Option<(Vec3, Vec3, f32)> = None;
        for (id, pos, vel, body, _motion) in self
            .world
            .query::<(&ParticleId, &Position, &Velocity, &Body, &Motion)>()
            .iter()
        {
            if id.0 == entity {
                target = Some((pos.0, vel.0, body.size));
                break;
            }
        }
        let Some((pos, vel, size)) = target else {
            return false;
        };
        // Falling fast past the surface is not grounded (prevents late air taps
        // near the floor from counting as support).
        if vel.y < -0.75 {
            return false;
        }
        let bottom = pos.y - size;
        if bottom <= -self.half_extent + tol {
            return true;
        }
        let open_doors = self.open_door_ids();
        for (id, opos, obody, omotion) in self
            .world
            .query::<(&ParticleId, &Position, &Body, &Motion)>()
            .iter()
        {
            if id.0 == entity || omotion.behavior == Behavior::Bounce || self.is_carried(id.0) {
                continue;
            }
            if omotion.behavior == Behavior::Static && open_doors.contains(&id.0) {
                continue;
            }
            let is_box_o = matches!(omotion.shape, Shape::Box | Shape::Cube);
            if omotion.behavior == Behavior::Static {
                if let Some(pivot) = omotion.pivot {
                    let tilt = self
                        .mechanics
                        .seesaws
                        .iter()
                        .find(|s| s.entity == id.0)
                        .map(|s| s.tilt)
                        .unwrap_or(pivot.max_tilt);
                    if let Some(surface) = pivot_support_surface(
                        &pivot,
                        opos.0.y - obody.size,
                        opos.0.x,
                        opos.0.z,
                        tilt,
                        pos,
                        size,
                        is_box_o,
                    ) {
                        if (bottom - surface).abs() <= tol.max(0.12) {
                            return true;
                        }
                    }
                    continue;
                }
                if let Some(ramp) = omotion.collider_ramp {
                    let rc = RampCollider::new(id.0, opos.0, obody.size, ramp, omotion.friction.clamp(0.0, MAX_FRICTION));
                    if let Some(surface) = rc.support_surface(pos, size, is_box_o) {
                        if (bottom - surface).abs() <= tol {
                            return true;
                        }
                    }
                }
            }
            if omotion.behavior == Behavior::Static && !omotion.collider_boxes.is_empty() {
                for cb in &omotion.collider_boxes {
                    let top = opos.0.y + cb.center[1] + cb.half_extents[1];
                    if (bottom - top).abs() <= tol
                        && (pos.x - (opos.0.x + cb.center[0])).abs() <= cb.half_extents[0] + htol
                        && (pos.z - (opos.0.z + cb.center[2])).abs() <= cb.half_extents[2] + htol
                    {
                        return true;
                    }
                }
                continue;
            }
            if omotion.behavior == Behavior::Static
                && omotion.collider_boxes.is_empty()
                && (omotion.collider_ramp.is_some() || omotion.collider_arc.is_some())
            {
                continue;
            }
            let is_box = is_box_o;
            if is_box {
                let top = opos.0.y + obody.size;
                if (bottom - top).abs() <= tol
                    && (pos.x - opos.0.x).abs() <= obody.size + htol
                    && (pos.z - opos.0.z).abs() <= obody.size + htol
                {
                    return true;
                }
            } else if omotion.behavior == Behavior::Static {
                let top = opos.0.y + obody.size;
                let dx = pos.x - opos.0.x;
                let dz = pos.z - opos.0.z;
                if (bottom - top).abs() <= tol && (dx * dx + dz * dz).sqrt() <= obody.size + htol {
                    return true;
                }
            }
        }
        false
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            tick: self.tick,
            time: self.time,
            particles: self.view(),
        }
    }

    pub fn stats(&self) -> SimStats {
        let particles = self.view();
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

    /// Fast, deterministic hash of the complete world state (FNV-1a 64).
    /// Equal state => equal hash; used for replay/determinism tests.
    pub fn state_hash(&self) -> u64 {
        let snapshot = self.snapshot();
        let mut h = Fnv1a::new();
        h.write_u64(snapshot.tick);
        h.write_u64(snapshot.time.to_bits());
        for p in &snapshot.particles {
            h.write_u32(p.id);
            for c in p.position {
                h.write_u32(c.to_bits());
            }
            for c in p.velocity {
                h.write_u32(c.to_bits());
            }
            h.write_u32(p.size.to_bits());
        }
        for d in &self.mechanics.doors {
            h.write_u32(d.entity);
            h.write_u32(d.progress.to_bits());
        }
        for s in &self.mechanics.seesaws {
            h.write_u32(s.entity);
            h.write_u32(s.tilt.to_bits());
        }
        h.finish()
    }
}

#[derive(Clone, Copy, Debug)]
struct PhysicsState {
    id: u32,
    pos: Vec3,
    vel: Vec3,
    size: f32,
    friction: f32,
    restitution: f32,
    /// Box/cube shapes collide as AABBs; other shapes keep sphere colliders.
    is_box: bool,
    /// Per-axis half extents when `is_box` (uniform `size` for normal boxes;
    /// arbitrary box half-extents for multi-box static collider parts).
    half: Vec3,
    /// Deterministic part order within one entity (0 = base collider, 1.. = boxes).
    part: u16,
    /// Extra vertical capsule segment length (0 => sphere); non-box dynamic bodies.
    capsule_seg: f32,
    /// Inverse mass; 0 for static colliders (immovable, infinite mass).
    inv_mass: f32,
}

#[derive(Clone, Copy, Debug)]
struct StaticCollider {
    id: u32,
    pos: Vec3,
    size: f32,
    friction: f32,
    restitution: f32,
    /// Box/cube shapes collide as AABBs; other shapes keep sphere colliders.
    is_box: bool,
    half: Vec3,
    /// Deterministic part order within one entity (0 = base collider, 1.. = boxes).
    part: u16,
}

#[derive(Clone, Copy, Debug)]
struct ArcCollider {
    id: u32,
    cx: f32,
    cz: f32,
    base_y: f32,
    r_in: f32,
    r_out: f32,
    height: f32,
    start_deg: f32,
    arc_deg: f32,
}

impl ArcCollider {
    fn new(id: u32, pos: Vec3, size: f32, arc: ColliderArc) -> Self {
        let mid = arc.radius;
        let half_t = arc.thickness * 0.5;
        Self {
            id,
            cx: pos.x,
            cz: pos.z,
            base_y: pos.y - size,
            r_in: (mid - half_t).max(0.0),
            r_out: mid + half_t,
            height: arc.height,
            start_deg: arc.start_angle,
            arc_deg: arc.arc_deg,
        }
    }
}

/// Static sloped ramp runtime collider: horizontal footprint rectangle centered
/// on the entity position, base at `position.y - size`, rising `height` over
/// `length` along `axis` (uphill direction), `width` across.
#[derive(Clone, Copy, Debug)]
struct RampCollider {
    id: u32,
    cx: f32,
    cz: f32,
    base_y: f32,
    axis: RampAxis,
    width: f32,
    length: f32,
    height: f32,
    friction: f32,
}

impl RampCollider {
    fn new(id: u32, pos: Vec3, size: f32, ramp: ColliderRamp, friction: f32) -> Self {
        Self {
            id,
            cx: pos.x,
            cz: pos.z,
            base_y: pos.y - size,
            axis: ramp.axis,
            width: ramp.width.max(1.0e-5),
            length: ramp.length.max(1.0e-5),
            height: ramp.height.max(0.0),
            friction,
        }
    }

    /// Surface normal (pointing up) of the ramp slope.
    fn normal(&self) -> Vec3 {
        let u = self.axis.uphill();
        let k = self.height / self.length;
        Vec3::new(-k * u[0], 1.0, -k * u[1]).normalize()
    }

    fn height_and_progress(&self, x: f32, z: f32) -> Option<f32> {
        let u = self.axis.uphill();
        let dx = x - self.cx;
        let dz = z - self.cz;
        let along = dx * u[0] + dz * u[1];
        let across = dx * (-u[1]) + dz * u[0];
        if across.abs() > self.width * 0.5 + 1.0e-6 || along.abs() > self.length * 0.5 + 1.0e-6 {
            return None;
        }
        let progress = ((along + self.length * 0.5) / self.length).clamp(0.0, 1.0);
        Some(progress * self.height)
    }

    /// Highest ramp surface y under the body's horizontal footprint (sphere:
    /// center point; AABB box: center + four bottom corners), or `None` when no
    /// footprint sample lies on the ramp.
    fn support_surface(&self, p: Vec3, half: f32, is_box: bool) -> Option<f32> {
        let mut best: Option<f32> = None;
        let mut consider = |x: f32, z: f32| {
            if let Some(h) = self.height_and_progress(x, z) {
                let surface = self.base_y + h;
                best = Some(best.map_or(surface, |b: f32| b.max(surface)));
            }
        };
        if is_box {
            consider(p.x, p.z);
            consider(p.x - half, p.z - half);
            consider(p.x + half, p.z - half);
            consider(p.x - half, p.z + half);
            consider(p.x + half, p.z + half);
        } else {
            consider(p.x, p.z);
        }
        best
    }
}

#[derive(Clone, Copy, Debug)]
struct PivotCollider {
    id: u32,
    pivot: crate::scenario::PivotDef,
    base_y: f32,
    cx: f32,
    cz: f32,
    tilt: f32,
    friction: f32,
}

impl PivotCollider {
    fn new(
        id: u32,
        pos: Vec3,
        size: f32,
        pivot: crate::scenario::PivotDef,
        tilt: f32,
        friction: f32,
    ) -> Self {
        Self {
            id,
            pivot,
            base_y: pos.y - size,
            cx: pos.x,
            cz: pos.z,
            tilt,
            friction,
        }
    }

    fn normal(&self) -> Vec3 {
        Vec3::new(-self.tilt.sin(), self.tilt.cos(), 0.0)
    }

    fn support_surface(&self, p: Vec3, half: f32, is_box: bool) -> Option<f32> {
        pivot_support_surface(
            &self.pivot,
            self.base_y,
            self.cx,
            self.cz,
            self.tilt,
            p,
            half,
            is_box,
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct GridSlot {
    key: (i32, i32, i32),
    /// Head index into `PhysicsScratch::next` (linked list of body indices in this
    /// cell); -1 means the slot is empty.
    head: i32,
}

/// Upper bound on dense-grid cell count before falling back to the hash grid.
const DENSE_GRID_LIMIT: usize = 1 << 18;

/// Per-simulation reusable buffers for collision resolution (capacity only grows,
/// so dense physics steps do not allocate each frame).
#[derive(Clone, Debug, Default)]
struct PhysicsScratch {
    bodies: Vec<PhysicsState>,
    keys: Vec<(i32, i32, i32)>,
    /// Hash-grid fallback (sparse/large extents): open-addressed slots.
    slots: Vec<GridSlot>,
    next: Vec<i32>,
    /// Bitset used to dedup/order candidate pairs without sorting (same order).
    cand_bits: Vec<u64>,
    statics: Vec<StaticCollider>,
    ramps: Vec<RampCollider>,
    arcs: Vec<ArcCollider>,
    pivots: Vec<PivotCollider>,
    /// Pre-integration positions per substep (id, position) for ramp sweep guard.
    ramp_prev: Vec<(u32, Vec3)>,
    /// Dense grid (used when the body cell-key bounding box is small enough):
    /// generation-stamped head pointers, so no full clear is needed per step.
    dense_head: Vec<i32>,
    dense_gen: Vec<u32>,
    dense_gen_cur: u32,
}

/// Power-of-two cell table size for `n` bodies (load factor <= 0.5).
fn grid_capacity(n: usize) -> usize {
    (n.saturating_mul(2)).next_power_of_two().max(8)
}

fn cell_hash(key: (i32, i32, i32)) -> usize {
    let mut h = (key.0 as u32).wrapping_mul(0x9E37_79B1)
        ^ (key.1 as u32).wrapping_mul(0x85EB_CA77)
        ^ (key.2 as u32).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h as usize
}

fn axis_enum(axis: usize) -> Option<Axis> {
    match axis {
        0 => Some(Axis::X),
        1 => Some(Axis::Y),
        2 => Some(Axis::Z),
        _ => None,
    }
}

/// Wall response for one dynamic physics body: reflect normal velocity with
/// restitution and scale tangential velocity by `(1 - friction)` on contact.
fn respond_wall(
    id: u32,
    p: &mut Vec3,
    v: &mut Vec3,
    size: f32,
    capsule_seg: f32,
    half_extent: f32,
    restitution: f32,
    friction: f32,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let bound = (half_extent - size).max(0.0);
    for axis in 0..3 {
        let (lower, upper) = if axis == 1 && capsule_seg > 0.0 {
            (-bound, (half_extent - size - capsule_seg).max(-bound))
        } else {
            (-bound, bound)
        };
        let mut contact = false;
        if p[axis] > upper {
            let impact = v[axis];
            p[axis] = (2.0 * upper - p[axis]).max(lower);
            if v[axis] > 0.0 {
                v[axis] = -v[axis] * restitution;
            }
            if impact > 0.0 {
                if let Some(a) = axis_enum(axis) {
                    record_contact(
                        events,
                        dropped,
                        ContactEvent::Wall {
                            entity: id,
                            axis: a,
                            side: 1,
                            speed: impact,
                        },
                    );
                }
            }
            contact = true;
        } else if p[axis] < lower {
            let impact = -v[axis];
            p[axis] = (2.0 * lower - p[axis]).min(upper);
            if v[axis] < 0.0 {
                v[axis] = -v[axis] * restitution;
            }
            if impact > 0.0 {
                if let Some(a) = axis_enum(axis) {
                    record_contact(
                        events,
                        dropped,
                        ContactEvent::Wall {
                            entity: id,
                            axis: a,
                            side: -1,
                            speed: impact,
                        },
                    );
                }
            }
            contact = true;
        }
        if contact && friction > 0.0 {
            for t in 0..3 {
                if t != axis {
                    v[t] *= 1.0 - friction;
                }
            }
        }
    }
}

fn record_contact(
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
    event: ContactEvent,
) {
    if events.len() >= MAX_CONTACT_EVENTS_PER_STEP {
        *dropped += 1;
    } else {
        events.push(event);
    }
}

/// Swept sphere-vs-static-spheres check along the substep segment `p0 -> p1`.
/// Returns the earliest contact position (or `p1` when there is no hit) and
/// reflects the velocity (normal restitution + Coulomb friction with infinite
/// mass static colliders).
#[allow(clippy::too_many_arguments)]
fn sweep_static_obstacles(
    id_dyn: u32,
    p0: Vec3,
    p1: Vec3,
    v: &mut Vec3,
    r_dyn: f32,
    capsule_seg: f32,
    friction_dyn: f32,
    restitution_dyn: f32,
    statics: &[StaticCollider],
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) -> Vec3 {
    let d = p1 - p0;
    let a = d.length_squared();
    if a <= 1.0e-12 {
        return p1;
    }
    let mut best: Option<(f32, Vec3, u32, f32, f32, Vec3)> = None; // (t, normal, obstacle id, friction, restitution, contact point)
    let n_spheres = capsule_count(capsule_seg, r_dyn);
    for si in 0..n_spheres {
        let off = Vec3::new(0.0, capsule_offset(capsule_seg, n_spheres, si), 0.0);
        let p0s = p0 + off;
        let p1s = p1 + off;
        for s in statics {
            if s.is_box {
                let Some(mut hit) = sweep_segment_box(p0s, p1s, r_dyn, s.pos, s.half) else {
                    continue;
                };
                if hit.t < 0.0 || hit.t > 1.0 {
                    continue;
                }
                // Upper capsule sub-spheres: project edge/corner hits with a
                // side component horizontally so pushing/jumping along a box
                // side cannot convert horizontal motion into upward velocity.
                if capsule_seg > 0.0 && (si > 0 || v.y.abs() > 1.8) && hit.normal.y.abs() > 1.0e-6 {
                    let hlen = (hit.normal.x * hit.normal.x + hit.normal.z * hit.normal.z).sqrt();
                    if hlen > 1.0e-6 {
                        hit.normal = Vec3::new(hit.normal.x / hlen, 0.0, hit.normal.z / hlen);
                    }
                }
                if best.is_some_and(|(bt, ..)| hit.t >= bt) {
                    continue;
                }
                best = Some((
                    hit.t,
                    hit.normal,
                    s.id,
                    s.friction,
                    s.restitution,
                    hit.contact,
                ));
                continue;
            }
            let m = p0s - s.pos;
            let r_sum = r_dyn + s.size;
            let c0 = m.length_squared() - r_sum * r_sum;
            if c0 <= 0.0 {
                continue;
            }
            let b = 2.0 * m.dot(d);
            let disc = b * b - 4.0 * a * c0;
            if disc < 0.0 {
                continue;
            }
            let t = (-b - disc.sqrt()) / (2.0 * a);
            if t <= 1.0e-7 || t > 1.0 {
                continue;
            }
            if best.is_some_and(|(bt, ..)| t >= bt) {
                continue;
            }
            let p_hit = p0s + d * t;
            let offset = p_hit - s.pos;
            let n = if offset.length_squared() > 1.0e-12 {
                offset.normalize()
            } else {
                (-d).normalize()
            };
            best = Some((t, n, s.id, s.friction, s.restitution, p_hit));
        }
    }
    let Some((t, n, obstacle_id, friction_s, restitution_s, contact_point)) = best else {
        return p1;
    };
    let restitution = 0.5 * (restitution_dyn + restitution_s);
    let vn = v.dot(n);
    let p_hit = p0 + d * t;
    if vn < 0.0 {
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: id_dyn,
                obstacle: obstacle_id,
                speed: -vn,
                point: contact_point.to_array(),
                normal: n.to_array(),
            },
        );
        let j_n = -(1.0 + restitution) * vn;
        let mut new_v = *v + n * j_n;
        let mu = (friction_dyn * friction_s).max(0.0).sqrt();
        if mu > 0.0 && j_n > 0.0 {
            let vt = if capsule_seg > 0.0 {
                contact_slip(*v, n, vn)
            } else {
                *v - n * vn
            };
            let slip = vt.length();
            if slip > 1.0e-8 {
                let tdir = vt / slip;
                let reduce = slip.min(mu * j_n);
                new_v -= tdir * reduce;
            }
        }
        *v = new_v;
    }
    p_hit
}

fn capsule_count(seg: f32, r: f32) -> usize {
    if seg <= 1.0e-6 {
        1
    } else {
        let n = (seg / r.max(1.0e-6)).ceil() as usize;
        n.max(1) + 1
    }
}

fn capsule_offset(seg: f32, count: usize, idx: usize) -> f32 {
    if count <= 1 {
        0.0
    } else {
        seg * idx as f32 / (count - 1) as f32
    }
}

fn cell_key(pos: Vec3, cell: f32) -> (i32, i32, i32) {
    (
        (pos.x / cell).floor() as i32,
        (pos.y / cell).floor() as i32,
        (pos.z / cell).floor() as i32,
    )
}

/// Closest point on an axis-aligned box (center `c`, per-axis half-extents `h`) to `p`.
fn box_closest_point(p: Vec3, c: Vec3, h: Vec3) -> (Vec3, Vec3) {
    let rel = p - c;
    let qrel = Vec3::new(
        rel.x.clamp(-h.x, h.x),
        rel.y.clamp(-h.y, h.y),
        rel.z.clamp(-h.z, h.z),
    );
    let q = c + qrel;
    (q, p - q)
}

/// Side-wall friction slip: for mostly horizontal contact normals (static box
/// sides, walls) exclude the vertical velocity component from friction so
/// continuously pushing into a wall cannot cancel gravity/jump motion and hang
/// the body mid-air. Top/bottom faces and slopes keep full tangential friction.
fn contact_slip(v: Vec3, n: Vec3, vn: f32) -> Vec3 {
    let vt = v - n * vn;
    if n.y.abs() < 0.5 {
        Vec3::new(vt.x, 0.0, vt.z)
    } else {
        vt
    }
}

/// Project a sphere-box corner contact with a horizontal side component onto
/// the horizontal side normal (penetration measured to the side). Used for
/// upper capsule sub-spheres so pressing/jumping against a box side cannot lift
/// the player up the face via upward penetration correction.
fn project_side_corner(p: Vec3, q: Vec3, normal: Vec3, penetration: f32, r: f32) -> (Vec3, f32) {
    if normal.y.abs() > 1.0e-6 {
        let hx = p.x - q.x;
        let hz = p.z - q.z;
        let hlen = (hx * hx + hz * hz).sqrt();
        if hlen > 1.0e-6 {
            return (Vec3::new(hx / hlen, 0.0, hz / hlen), (r - hlen).max(0.0));
        }
    }
    (normal, penetration)
}

/// Sphere-vs-box contact: returns (outward normal from box to sphere, contact
/// point on the box, penetration) when the sphere overlaps the box.
fn box_contact(p: Vec3, c: Vec3, h: Vec3, r: f32) -> Option<(Vec3, Vec3, f32)> {
    let (q, diff) = box_closest_point(p, c, h);
    let dist_sq = diff.length_squared();
    if dist_sq > 1.0e-12 {
        let dist = dist_sq.sqrt();
        if dist >= r {
            return None;
        }
        Some((diff / dist, q, r - dist))
    } else {
        // Sphere center inside/on the box: push out through the nearest face.
        let rel = p - c;
        let dx = h.x - rel.x.abs();
        let dy = h.y - rel.y.abs();
        let dz = h.z - rel.z.abs();
        let (axis, depth) = if dx <= dy && dx <= dz {
            (0usize, dx)
        } else if dy <= dz {
            (1, dy)
        } else {
            (2, dz)
        };
        let sign = if rel[axis] >= 0.0 { 1.0 } else { -1.0 };
        let mut n = [0.0f32; 3];
        n[axis] = sign;
        let mut contact = p;
        contact[axis] = c[axis] + sign * h[axis];
        Some((Vec3::from_array(n), contact, depth + r))
    }
}

/// Discrete sphere (dynamic `di`) vs static AABB box (`bi`) collision.
fn resolve_sphere_box(
    bodies: &mut [PhysicsState],
    di: usize,
    bi: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let p = bodies[di].pos;
    let r = bodies[di].size;
    let seg = bodies[di].capsule_seg;
    let c = bodies[bi].pos;
    let h = bodies[bi].half;
    let n_sph = capsule_count(seg, r);
    let fast_vertical = bodies[di].vel.y.abs() > 1.8;
    let mut best: Option<(Vec3, Vec3, f32)> = None;
    for k in 0..n_sph {
        let off = Vec3::new(0.0, capsule_offset(seg, n_sph, k), 0.0);
        let p_s = p + off;
        if let Some((mut normal, contact, mut penetration)) = box_contact(p_s, c, h, r) {
            if seg > 0.0 && (k > 0 || fast_vertical) {
                (normal, penetration) = project_side_corner(p_s, contact, normal, penetration, r);
            }
            if best.is_none_or(|(_, _, bp)| penetration > bp) {
                best = Some((normal, contact, penetration));
            }
        }
    }
    let Some((normal, contact, penetration)) = best else {
        return;
    };
    bodies[di].pos = p + normal * penetration;
    let v = bodies[di].vel;
    let vn = v.dot(normal);
    if vn >= 0.0 {
        return;
    }
    let inv_sum = bodies[di].inv_mass; // static box has inverse mass 0
    if inv_sum <= 0.0 {
        return;
    }
    let restitution = 0.5 * (bodies[di].restitution + bodies[bi].restitution);
    let j_n = -(1.0 + restitution) * vn / inv_sum;
    let mut new_v = v + normal * (j_n * inv_sum);
    let mu = (bodies[di].friction * bodies[bi].friction).max(0.0).sqrt();
    if mu > 0.0 && j_n > 0.0 {
        let vt = if bodies[di].capsule_seg > 0.0 {
            contact_slip(v, normal, vn)
        } else {
            v - normal * vn
        };
        let slip = vt.length();
        if slip > 1.0e-8 {
            let tdir = vt / slip;
            let reduce = slip.min(mu * j_n * inv_sum);
            new_v -= tdir * reduce;
        }
    }
    bodies[di].vel = new_v;
    record_contact(
        events,
        dropped,
        ContactEvent::StaticObstacle {
            entity: bodies[di].id,
            obstacle: bodies[bi].id,
            speed: -vn,
            point: contact.to_array(),
            normal: normal.to_array(),
        },
    );
}

struct SweepBoxHit {
    t: f32,
    normal: Vec3,
    contact: Vec3,
}

/// Swept sphere-vs-AABB along segment `p0 -> p1` (sphere radius `r`, box center
/// `c`, half-extent `h`). Returns first contact time/normal/box-surface point.
fn sweep_segment_box(p0: Vec3, p1: Vec3, r: f32, c: Vec3, h: Vec3) -> Option<SweepBoxHit> {
    let d = p1 - p0;
    // Overlap/touching at start is handled by the discrete pass. Include a tiny
    // skin so a body resting against a face/corner is not reported as a t = 0
    // hit here (that would freeze tangent/outward sliding).
    let (_q0, diff0) = box_closest_point(p0, c, h);
    let r2 = r * r;
    if diff0.length_squared() <= r2 * 1.000_004 + 1.0e-9 {
        return None;
    }
    let ext = Vec3::new(h.x + r, h.y + r, h.z + r);
    let rel0 = p0 - c;
    let mut t_enter = 0.0f32;
    let mut t_exit = 1.0f32;
    for axis in 0..3 {
        let r0 = rel0[axis];
        let da = d[axis];
        if da.abs() < 1.0e-12 {
            if r0.abs() > ext[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / da;
            let mut t1 = (-ext[axis] - r0) * inv;
            let mut t2 = (ext[axis] - r0) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            if t1 > t_enter {
                t_enter = t1;
            }
            if t2 < t_exit {
                t_exit = t2;
            }
            if t_enter > t_exit {
                return None;
            }
        }
    }
    if t_exit < 0.0 || t_enter > 1.0 {
        return None;
    }
    let t_lo = t_enter.max(0.0);
    let t_hi = t_exit.min(1.0);
    if t_lo > t_hi {
        return None;
    }
    let contact_at = |t: f32| -> Option<(Vec3, Vec3)> {
        let p = p0 + d * t;
        let (q, diff) = box_closest_point(p, c, h);
        let ds = diff.length_squared();
        if ds <= r * r * 1.000_002 + 1.0e-9 && ds > 1.0e-16 {
            Some((diff / ds.sqrt(), q))
        } else {
            None
        }
    };
    if t_lo <= 1.0e-7 {
        // Starting in contact: no swept impact; let the discrete pass resolve.
        return None;
    }
    if let Some((normal, contact)) = contact_at(t_lo) {
        return Some(SweepBoxHit {
            t: t_lo,
            normal,
            contact,
        });
    }
    // Corner/edge path: deterministic ternary search for closest approach in
    // the expanded-box interval, then bisection to the first contact.
    let dist_sq = |t: f32| -> f32 {
        let p = p0 + d * t;
        let (_q, diff) = box_closest_point(p, c, h);
        diff.length_squared()
    };
    let mut lo = t_lo;
    let mut hi = t_hi;
    for _ in 0..28 {
        let m1 = lo + (hi - lo) / 3.0;
        let m2 = hi - (hi - lo) / 3.0;
        if dist_sq(m1) <= dist_sq(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    let tm = 0.5 * (lo + hi);
    if dist_sq(tm) > r * r * 1.000_002 + 1.0e-9 {
        return None;
    }
    let mut a = t_lo;
    let mut b = tm;
    for _ in 0..28 {
        let mid = 0.5 * (a + b);
        if dist_sq(mid) <= r * r {
            b = mid;
        } else {
            a = mid;
        }
    }
    let t = b;
    if t <= 1.0e-7 {
        return None;
    }
    let p = p0 + d * t;
    let (q, diff) = box_closest_point(p, c, h);
    let ds = diff.length_squared();
    let normal = if ds > 1.0e-16 {
        diff / ds.sqrt()
    } else {
        Vec3::Y
    };
    Some(SweepBoxHit {
        t,
        normal,
        contact: q,
    })
}

/// Swept dynamic-box (AABB half-extent `h_dyn`) vs static colliders. Static
/// boxes use expanded-AABB slab sweeps; static spheres use the sphere-vs-box
/// sweep with relative coordinates. Event points lie on the static surface and
/// normals point static -> dynamic.
#[allow(clippy::too_many_arguments)]
fn sweep_static_obstacles_box(
    id_dyn: u32,
    p0: Vec3,
    p1: Vec3,
    v: &mut Vec3,
    h_dyn: f32,
    friction_dyn: f32,
    restitution_dyn: f32,
    statics: &[StaticCollider],
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) -> Vec3 {
    let d = p1 - p0;
    let mut best: Option<(f32, Vec3, u32, f32, f32, Vec3)> = None;
    for s in statics {
        let hit: Option<(f32, Vec3, Vec3)> = if s.is_box {
            let ext = s.half + Vec3::splat(h_dyn);
            let rel0 = p0 - s.pos;
            let mut start_overlap = true;
            for a in 0..3 {
                // Treat a body resting within a tiny skin above a face as
                // overlapping at t=0 so the swept pass does not clip tangential
                // motion; the discrete pass resolves support/friction.
                if rel0[a].abs() > ext[a] + 1.0e-4 {
                    start_overlap = false;
                    break;
                }
            }
            if start_overlap {
                None
            } else {
                let mut t_enter = f32::NEG_INFINITY;
                let mut t_exit = 1.0f32;
                let mut enter_axis: Option<usize> = None;
                let mut enter_sign = 1.0f32;
                let mut ok = true;
                for a in 0..3 {
                    let r0 = rel0[a];
                    let da = d[a];
                    if da.abs() < 1.0e-12 {
                        if r0.abs() > ext[a] {
                            ok = false;
                            break;
                        }
                    } else {
                        let inv = 1.0 / da;
                        let ta = (-ext[a] - r0) * inv;
                        let tb = (ext[a] - r0) * inv;
                        let t_near = ta.min(tb);
                        let t_far = ta.max(tb);
                        if t_near > t_enter {
                            t_enter = t_near;
                            enter_axis = Some(a);
                            enter_sign = if da > 0.0 { -1.0 } else { 1.0 };
                        }
                        if t_far < t_exit {
                            t_exit = t_far;
                        }
                        if t_enter > t_exit {
                            ok = false;
                            break;
                        }
                    }
                }
                // Only real approaches count: touching/overlapping or moving
                // away/tangent at t = 0 is left to the discrete collision pass.
                if !ok
                    || t_exit <= 1.0e-7
                    || t_enter <= 1.0e-7
                    || t_enter > 1.0
                    || enter_axis.is_none()
                    || t_enter > t_exit.min(1.0)
                {
                    None
                } else {
                    let t = t_enter;
                    let mut n = [0.0f32; 3];
                    n[enter_axis.unwrap()] = enter_sign;
                    let p_hit = p0 + d * t;
                    let q = box_closest_point(p_hit, s.pos, s.half).0;
                    Some((t, Vec3::from_array(n), q))
                }
            }
        } else {
            match sweep_segment_box(
                p0 - s.pos,
                p1 - s.pos,
                s.size,
                Vec3::ZERO,
                Vec3::splat(h_dyn),
            ) {
                Some(h) => {
                    let contact = s.pos + h.normal * s.size;
                    Some((h.t, h.normal, contact))
                }
                None => None,
            }
        };
        let Some((t, normal, contact)) = hit else {
            continue;
        };
        if t < 0.0 || t > 1.0 {
            continue;
        }
        if best.is_some_and(|(bt, ..)| t >= bt) {
            continue;
        }
        best = Some((
            t,
            normal,
            s.id,
            s.friction,
            s.restitution,
            contact,
        ));
    }
    let Some((t, n, obstacle_id, friction_s, restitution_s, contact_point)) = best else {
        return p1;
    };
    let restitution = 0.5 * (restitution_dyn + restitution_s);
    let vn = v.dot(n);
    let p_hit = p0 + d * t;
    if vn < 0.0 {
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: id_dyn,
                obstacle: obstacle_id,
                speed: -vn,
                point: contact_point.to_array(),
                normal: n.to_array(),
            },
        );
        let j_n = -(1.0 + restitution) * vn;
        let mut new_v = *v + n * j_n;
        let mu = (friction_dyn * friction_s).max(0.0).sqrt();
        if mu > 0.0 && j_n > 0.0 {
            let vt = *v - n * vn;
            let slip = vt.length();
            if slip > 1.0e-8 {
                let tdir = vt / slip;
                let reduce = slip.min(mu * j_n);
                new_v -= tdir * reduce;
            }
        }
        *v = new_v;
    }
    p_hit
}

fn box_box_contact(
    pi: Vec3,
    hi: Vec3,
    pj: Vec3,
    hj: Vec3,
) -> Option<(Vec3, f32, usize, f32)> {
    let mut best = f32::INFINITY;
    let mut axis = 0usize;
    let mut sign = 1.0f32;
    for a in 0..3 {
        let delta = pj[a] - pi[a];
        let overlap = hi[a] + hj[a] - delta.abs();
        if overlap <= 0.0 {
            return None;
        }
        if overlap < best {
            best = overlap;
            axis = a;
            sign = if delta >= 0.0 { 1.0 } else { -1.0 };
        }
    }
    let mut n = [0.0f32; 3];
    n[axis] = sign;
    Some((Vec3::from_array(n), best, axis, sign))
}

/// AABB-vs-AABB collision for dynamic/static boxes (no rotation). Boxes need not
/// be cubes in mass terms; half-extent = size on every axis. Works for dynamic-
/// dynamic and dynamic-static; normal points from body i to body j.
fn resolve_box_box(
    bodies: &mut [PhysicsState],
    i: usize,
    j: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let pi = bodies[i].pos;
    let hi = bodies[i].half;
    let pj = bodies[j].pos;
    let hj = bodies[j].half;
    let Some((n, pen, _axis, _sign)) = box_box_contact(pi, hi, pj, hj) else {
        return;
    };
    let im_i = bodies[i].inv_mass;
    let im_j = bodies[j].inv_mass;
    let inv_sum = im_i + im_j;
    if inv_sum <= 0.0 {
        return;
    }
    bodies[i].pos = pi - n * (pen * (im_i / inv_sum));
    bodies[j].pos = pj + n * (pen * (im_j / inv_sum));
    let vi = bodies[i].vel;
    let vj = bodies[j].vel;
    let rel_v = vj - vi;
    let vn = rel_v.dot(n);
    if vn >= 0.0 {
        return;
    }
    let restitution = 0.5 * (bodies[i].restitution + bodies[j].restitution);
    let j_n = -(1.0 + restitution) * vn / inv_sum;
    let mut vi_new = vi - n * (j_n * im_i);
    let mut vj_new = vj + n * (j_n * im_j);
    let mu = (bodies[i].friction * bodies[j].friction).max(0.0).sqrt();
    if mu > 0.0 && j_n > 0.0 {
        let vt = rel_v - n * vn;
        let slip = vt.length();
        if slip > 1.0e-8 {
            let t = vt / slip;
            let jt = -(slip / inv_sum).min(mu * j_n);
            vi_new -= t * (jt * im_i);
            vj_new += t * (jt * im_j);
        }
    }
    bodies[i].vel = vi_new;
    bodies[j].vel = vj_new;
    if im_i == 0.0 {
        let q = box_closest_point(pj, pi, hi).0;
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: bodies[j].id,
                obstacle: bodies[i].id,
                speed: -vn,
                point: q.to_array(),
                normal: n.to_array(),
            },
        );
    } else if im_j == 0.0 {
        let q = box_closest_point(pi, pj, hj).0;
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: bodies[i].id,
                obstacle: bodies[j].id,
                speed: -vn,
                point: q.to_array(),
                normal: (-n).to_array(),
            },
        );
    } else {
        record_contact(
            events,
            dropped,
            ContactEvent::DynamicPair {
                a: bodies[i].id,
                b: bodies[j].id,
                speed: -vn,
            },
        );
    }
}

/// Dynamic sphere (si) vs dynamic box (bi) collision; `n` points box -> sphere.
fn resolve_sphere_box_dynamic(
    bodies: &mut [PhysicsState],
    si: usize,
    bi: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let ps = bodies[si].pos;
    let rs = bodies[si].size;
    let seg = bodies[si].capsule_seg;
    let pb = bodies[bi].pos;
    let hb = bodies[bi].half;
    let n_sph = capsule_count(seg, rs);
    let fast_vertical = bodies[si].vel.y.abs() > 1.8;
    let mut best: Option<(Vec3, f32)> = None;
    for k in 0..n_sph {
        let off = Vec3::new(0.0, capsule_offset(seg, n_sph, k), 0.0);
        let p_s = ps + off;
        if let Some((mut n, contact, mut pen)) = box_contact(p_s, pb, hb, rs) {
            if seg > 0.0 && (k > 0 || fast_vertical) {
                (n, pen) = project_side_corner(p_s, contact, n, pen, rs);
            }
            if best.is_none_or(|(_, bp)| pen > bp) {
                best = Some((n, pen));
            }
        }
    }
    let Some((n, pen)) = best else {
        return;
    };
    let im_s = bodies[si].inv_mass;
    let im_b = bodies[bi].inv_mass;
    let inv_sum = im_s + im_b;
    if inv_sum <= 0.0 {
        return;
    }
    bodies[si].pos = ps + n * (pen * (im_s / inv_sum));
    bodies[bi].pos = pb - n * (pen * (im_b / inv_sum));
    let vs = bodies[si].vel;
    let vb = bodies[bi].vel;
    let rel = vs - vb;
    let vn = rel.dot(n);
    if vn >= 0.0 {
        return;
    }
    let restitution = 0.5 * (bodies[si].restitution + bodies[bi].restitution);
    let j_n = -(1.0 + restitution) * vn / inv_sum;
    let mut vs_new = vs + n * (j_n * im_s);
    let mut vb_new = vb - n * (j_n * im_b);
    let mu = (bodies[si].friction * bodies[bi].friction).max(0.0).sqrt();
    if mu > 0.0 && j_n > 0.0 {
        let vt = if bodies[si].capsule_seg > 0.0 {
            contact_slip(rel, n, vn)
        } else {
            rel - n * vn
        };
        let slip = vt.length();
        if slip > 1.0e-8 {
            let t = vt / slip;
            let jt = -(slip / inv_sum).min(mu * j_n);
            vs_new += t * (jt * im_s);
            vb_new -= t * (jt * im_b);
        }
    }
    bodies[si].vel = vs_new;
    bodies[bi].vel = vb_new;
    let (a, b) = if bodies[si].id < bodies[bi].id {
        (bodies[si].id, bodies[bi].id)
    } else {
        (bodies[bi].id, bodies[si].id)
    };
    record_contact(
        events,
        dropped,
        ContactEvent::DynamicPair {
            a,
            b,
            speed: -vn,
        },
    );
}

/// Dynamic box (`di`) vs static sphere (`si`).
fn resolve_box_sphere_static(
    bodies: &mut [PhysicsState],
    di: usize,
    si: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let pb = bodies[di].pos;
    let hb = bodies[di].half;
    let ps = bodies[si].pos;
    let rs = bodies[si].size;
    let Some((n_box_to_sphere, _contact, pen)) = box_contact(ps, pb, hb, rs) else {
        return;
    };
    let n = -n_box_to_sphere; // static sphere -> dynamic box
    bodies[di].pos = pb + n * pen;
    let v = bodies[di].vel;
    let vn = v.dot(n);
    if vn >= 0.0 {
        return;
    }
    let inv_sum = bodies[di].inv_mass;
    if inv_sum <= 0.0 {
        return;
    }
    let restitution = 0.5 * (bodies[di].restitution + bodies[si].restitution);
    let j_n = -(1.0 + restitution) * vn / inv_sum;
    let mut new_v = v + n * (j_n * inv_sum);
    let mu = (bodies[di].friction * bodies[si].friction).max(0.0).sqrt();
    if mu > 0.0 && j_n > 0.0 {
        let vt = v - n * vn;
        let slip = vt.length();
        if slip > 1.0e-8 {
            let tdir = vt / slip;
            let reduce = slip.min(mu * j_n * inv_sum);
            new_v -= tdir * reduce;
        }
    }
    bodies[di].vel = new_v;
    let point = ps + n * rs;
    record_contact(
        events,
        dropped,
        ContactEvent::StaticObstacle {
            entity: bodies[di].id,
            obstacle: bodies[si].id,
            speed: -vn,
            point: point.to_array(),
            normal: n.to_array(),
        },
    );
}

/// Dispatch one candidate body pair to the matching collider resolver.
#[inline]
fn resolve_pair_dispatch(
    bodies: &mut [PhysicsState],
    i: usize,
    j: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let i_dyn = bodies[i].inv_mass > 0.0;
    let j_dyn = bodies[j].inv_mass > 0.0;
    if !i_dyn && !j_dyn {
        return;
    }
    let i_box = bodies[i].is_box;
    let j_box = bodies[j].is_box;
    if i_dyn && j_dyn {
        match (i_box, j_box) {
            (false, false) => resolve_sphere_pair(bodies, i, j, events, dropped),
            (true, true) => resolve_box_box(bodies, i, j, events, dropped),
            (true, false) => resolve_sphere_box_dynamic(bodies, j, i, events, dropped),
            (false, true) => resolve_sphere_box_dynamic(bodies, i, j, events, dropped),
        }
    } else if i_dyn {
        match (i_box, j_box) {
            (false, false) => resolve_sphere_pair(bodies, i, j, events, dropped),
            (true, true) => resolve_box_box(bodies, i, j, events, dropped),
            (false, true) => resolve_sphere_box(bodies, i, j, events, dropped),
            (true, false) => resolve_box_sphere_static(bodies, i, j, events, dropped),
        }
    } else {
        match (j_box, i_box) {
            (false, false) => resolve_sphere_pair(bodies, i, j, events, dropped),
            (true, true) => resolve_box_box(bodies, i, j, events, dropped),
            (false, true) => resolve_sphere_box(bodies, j, i, events, dropped),
            (true, false) => resolve_box_sphere_static(bodies, j, i, events, dropped),
        }
    }
}

/// Resolve one sphere-sphere overlap/impulse pair (equal-density spheres, mass ~
/// size^2; static bodies have inverse mass 0). Applies a normal impulse with
/// restitution and a Coulomb-clamped tangential friction impulse (`mu = sqrt(f_i*f_j)`).
#[inline]
fn resolve_sphere_pair(
    bodies: &mut [PhysicsState],
    i: usize,
    j: usize,
    events: &mut Vec<ContactEvent>,
    dropped: &mut usize,
) {
    let pi = bodies[i].pos;
    let pj = bodies[j].pos;
    let ri = bodies[i].size;
    let rj = bodies[j].size;
    let seg_i = bodies[i].capsule_seg;
    let seg_j = bodies[j].capsule_seg;
    let min_dist = ri + rj;
    let ni = capsule_count(seg_i, ri);
    let nj = capsule_count(seg_j, rj);
    let mut best: Option<(f32, Vec3, Vec3, Vec3, usize, usize)> = None;
    for ai in 0..ni {
        let ci = pi + Vec3::new(0.0, capsule_offset(seg_i, ni, ai), 0.0);
        for aj in 0..nj {
            let cj = pj + Vec3::new(0.0, capsule_offset(seg_j, nj, aj), 0.0);
            let delta = cj - ci;
            let dist_sq = delta.length_squared();
            if !dist_sq.is_finite() || dist_sq >= min_dist * min_dist {
                continue;
            }
            if best.is_none_or(|(bd, ..)| dist_sq < bd) {
                best = Some((dist_sq, ci, cj, delta, ai, aj));
            }
        }
    }
    let Some((dist_sq, ci, _cj, delta, _, _)) = best else {
        return;
    };
    let im_i = bodies[i].inv_mass;
    let im_j = bodies[j].inv_mass;
    let inv_sum = im_i + im_j;
    if inv_sum <= 0.0 {
        return;
    }
    let dist = dist_sq.sqrt();
    let n = if dist > 1.0e-6 {
        delta / dist
    } else {
        Vec3::X
    };
    let overlap = min_dist - dist;
    bodies[i].pos = pi - n * (overlap * (im_i / inv_sum));
    bodies[j].pos = pj + n * (overlap * (im_j / inv_sum));
    let vi = bodies[i].vel;
    let vj = bodies[j].vel;
    let rel_v = vj - vi;
    let vn = rel_v.dot(n);
    if vn >= 0.0 {
        return;
    }
    let restitution = 0.5 * (bodies[i].restitution + bodies[j].restitution);
    let j_n = -(1.0 + restitution) * vn / inv_sum;
    let id_i = bodies[i].id;
    let id_j = bodies[j].id;
    if im_i == 0.0 {
        let contact = ci + n * ri;
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: id_j,
                obstacle: id_i,
                speed: -vn,
                point: contact.to_array(),
                normal: n.to_array(),
            },
        );
    } else if im_j == 0.0 {
        let contact = ci + n * ri;
        record_contact(
            events,
            dropped,
            ContactEvent::StaticObstacle {
                entity: id_i,
                obstacle: id_j,
                speed: -vn,
                point: contact.to_array(),
                normal: (-n).to_array(),
            },
        );
    } else {
        record_contact(
            events,
            dropped,
            ContactEvent::DynamicPair {
                a: id_i,
                b: id_j,
                speed: -vn,
            },
        );
    }
    let mut vi_new = vi - n * (j_n * im_i);
    let mut vj_new = vj + n * (j_n * im_j);
    let mu = (bodies[i].friction * bodies[j].friction).max(0.0).sqrt();
    if mu > 0.0 && j_n > 0.0 {
        let vt = rel_v - n * vn;
        let slip = vt.length();
        if slip > 1.0e-8 {
            let t = vt / slip;
            let jt = -(slip / inv_sum).min(mu * j_n);
            vi_new -= t * (jt * im_i);
            vj_new += t * (jt * im_j);
        }
    }
    bodies[i].vel = vi_new;
    bodies[j].vel = vj_new;
}

struct Fnv1a(u64);

impl Fnv1a {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_same_seed_same_trajectory() {
        let cfg = SimConfig {
            seed: 7,
            particle_count: 128,
            fixed_dt: 1.0 / 60.0,
        };
        let mut a = Simulation::new(cfg.clone());
        let mut b = Simulation::new(cfg);
        assert_eq!(a.state_hash(), b.state_hash());
        for step in 0..600 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash(), "diverged at step {step}");
        }
        assert_eq!(a.tick(), 600);
        assert_eq!(a.snapshot(), b.snapshot());
    }

    #[test]
    fn different_seed_diverges() {
        let a = Simulation::new(SimConfig {
            seed: 1,
            ..Default::default()
        });
        let b = Simulation::new(SimConfig {
            seed: 2,
            ..Default::default()
        });
        assert_ne!(a.state_hash(), b.state_hash());
    }

    #[test]
    fn reset_restores_identical_state() {
        let mut sim = Simulation::new(SimConfig {
            seed: 99,
            particle_count: 64,
            ..Default::default()
        });
        let initial = sim.state_hash();
        sim.step_n(250);
        assert_ne!(sim.state_hash(), initial);
        sim.reset();
        assert_eq!(sim.state_hash(), initial);
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.time(), 0.0);
    }

    #[test]
    fn particles_stay_inside_box() {
        let mut sim = Simulation::new(SimConfig {
            seed: 3,
            particle_count: 256,
            ..Default::default()
        });
        sim.step_n(2_000);
        for p in sim.view() {
            for c in p.position {
                assert!(c.is_finite());
                assert!(c.abs() <= 1.0 - p.size + 1.0e-5, "escaped box: {p:?}");
            }
        }
    }

    #[test]
    fn simulation_does_not_mutate_rng_when_only_reading() {
        let sim = Simulation::new(SimConfig::default());
        let h1 = sim.state_hash();
        let _ = sim.view();
        let _ = sim.stats();
        let _ = sim.snapshot();
        assert_eq!(sim.state_hash(), h1);
    }

    #[test]
    fn config_parses_from_toml() {
        let cfg = SimConfig::from_toml_str(
            r#"
            seed = 123
            particle_count = 512
            fixed_dt = 0.008333333
            "#,
        )
        .unwrap();
        assert_eq!(cfg.seed, 123);
        assert_eq!(cfg.particle_count, 512);
        assert!((cfg.fixed_dt - 1.0 / 120.0).abs() < 1.0e-6);
    }

    #[test]
    fn invalid_config_is_sanitized() {
        let cfg = SimConfig {
            seed: 1,
            particle_count: 0,
            fixed_dt: -1.0,
        };
        let sim = Simulation::new(cfg);
        assert_eq!(sim.config().particle_count, 1);
        assert!((sim.config().fixed_dt - 1.0 / 60.0).abs() < 1.0e-6);
        assert_eq!(sim.view().len(), 1);
    }

    fn assert_action_err(err: ActionError, entity: u32, field: &str, needle: &str) {
        assert_eq!(err.entity, Some(entity), "{err}");
        assert_eq!(err.field, field, "{err}");
        assert!(err.message.contains(needle), "expected '{needle}' in: {err}");
        assert!(err.to_string().contains(needle), "{err}");
    }

    #[test]
    fn entity_action_changes_state_and_hash() {
        let mut sim = Simulation::new(SimConfig {
            seed: 5,
            particle_count: 16,
            fixed_dt: 1.0 / 60.0,
        });
        let before_views = sim.view();
        let hash0 = sim.state_hash();
        let snap0 = sim.snapshot();

        sim.apply_entity_action(EntityAction::Impulse {
            entity: 0,
            delta: [1.0, 0.0, 0.0],
        })
        .unwrap();
        let after = sim.view();
        assert!((after[0].velocity[0] - (before_views[0].velocity[0] + 1.0)).abs() < 1.0e-6);
        assert_ne!(sim.state_hash(), hash0);
        assert_ne!(sim.snapshot(), snap0);
        let hash1 = sim.state_hash();

        sim.apply_entity_action(EntityAction::SetVelocity {
            entity: 1,
            velocity: [0.25, -0.5, 0.75],
        })
        .unwrap();
        let v1 = sim.view()[1];
        assert_eq!(v1.velocity, [0.25, -0.5, 0.75]);
        assert!((v1.speed - (0.25f32 * 0.25 + 0.25 + 0.5625).sqrt()).abs() < 1.0e-5);
        assert_ne!(sim.state_hash(), hash1);

        sim.apply_entity_action(EntityAction::SetVelocityComponent {
            entity: 2,
            axis: Axis::Y,
            value: -0.5,
        })
        .unwrap();
        assert_eq!(sim.view()[2].velocity[1], -0.5);

        let old_size = sim.view()[3].size;
        sim.apply_entity_action(EntityAction::SetSize {
            entity: 3,
            size: 0.1,
        })
        .unwrap();
        assert_eq!(sim.view()[3].size, 0.1);
        assert_ne!(sim.view()[3].size, old_size);

        sim.apply_entity_action(EntityAction::SetSpeed {
            entity: 4,
            speed: 2.0,
        })
        .unwrap();
        assert!((sim.view()[4].speed - 2.0).abs() < 1.0e-5);

        // Zero speed clears velocity; setting it again uses deterministic +X direction.
        sim.apply_entity_action(EntityAction::SetSpeed {
            entity: 4,
            speed: 0.0,
        })
        .unwrap();
        assert!(sim.view()[4].speed.abs() < 1.0e-6);
        sim.apply_entity_action(EntityAction::SetSpeed {
            entity: 4,
            speed: 1.5,
        })
        .unwrap();
        assert_eq!(sim.view()[4].velocity, [1.5, 0.0, 0.0]);

        // State changes also flow through stepping.
        let hash_before_step = sim.state_hash();
        sim.step();
        assert_ne!(sim.state_hash(), hash_before_step);
    }

    #[test]
    fn same_action_sequence_same_hash_and_reset_reproduces() {
        let cfg = SimConfig {
            seed: 11,
            particle_count: 8,
            fixed_dt: 1.0 / 60.0,
        };
        let actions = [
            EntityAction::Impulse {
                entity: 0,
                delta: [0.5, 0.25, -0.25],
            },
            EntityAction::SetVelocityComponent {
                entity: 1,
                axis: Axis::X,
                value: -0.4,
            },
            EntityAction::SetSize {
                entity: 2,
                size: 0.08,
            },
            EntityAction::SetSpeed {
                entity: 3,
                speed: 1.2,
            },
            EntityAction::SetVelocity {
                entity: 4,
                velocity: [0.1, 0.2, 0.3],
            },
        ];
        let mut a = Simulation::new(cfg.clone());
        let mut b = Simulation::new(cfg);
        for action in actions {
            a.apply_entity_action(action).unwrap();
            b.apply_entity_action(action).unwrap();
            assert_eq!(a.state_hash(), b.state_hash());
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
            assert_eq!(a.snapshot(), b.snapshot());
        }
        let final_hash = a.state_hash();
        a.reset();
        assert_ne!(a.state_hash(), final_hash);
        for action in actions {
            a.apply_entity_action(action).unwrap();
            a.step();
        }
        assert_eq!(a.state_hash(), final_hash);
        assert_eq!(a.snapshot(), b.snapshot());
    }

    #[test]
    fn invalid_entity_action_errors_leave_state_unchanged() {
        let mut sim = Simulation::new(SimConfig {
            seed: 3,
            particle_count: 4,
            fixed_dt: 1.0 / 60.0,
        });
        let hash0 = sim.state_hash();

        let err = sim
            .apply_entity_action(EntityAction::Impulse {
                entity: 99,
                delta: [0.1, 0.0, 0.0],
            })
            .unwrap_err();
        assert_eq!(err.entity, Some(99));
        assert_eq!(err.field, "entity");
        assert!(err.message.contains("unknown entity id 99"), "{err}");
        assert!(err.message.contains("expected 0..4"), "{err}");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetSize {
                entity: 0,
                size: 9.0,
            })
            .unwrap_err();
        assert_action_err(err, 0, "size", "out of range");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetSize {
                entity: 0,
                size: 0.0001,
            })
            .unwrap_err();
        assert_action_err(err, 0, "size", "out of range");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::Impulse {
                entity: 0,
                delta: [f32::NAN, 0.0, 0.0],
            })
            .unwrap_err();
        assert_action_err(err, 0, "delta[0]", "finite");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetVelocity {
                entity: 0,
                velocity: [100.0, 0.0, 0.0],
            })
            .unwrap_err();
        assert_action_err(err, 0, "velocity", "out of range");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetVelocityComponent {
                entity: 0,
                axis: Axis::Z,
                value: 100.0,
            })
            .unwrap_err();
        assert_action_err(err, 0, "value", "out of range");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetSpeed {
                entity: 0,
                speed: -1.0,
            })
            .unwrap_err();
        assert_action_err(err, 0, "speed", "out of range");
        assert_eq!(sim.state_hash(), hash0);

        let err = sim
            .apply_entity_action(EntityAction::SetSpeed {
                entity: 0,
                speed: f32::INFINITY,
            })
            .unwrap_err();
        assert_action_err(err, 0, "speed", "finite");
        assert_eq!(sim.state_hash(), hash0);

        // Batch apply stops at the first error; earlier actions remain applied.
        let hash_before = sim.state_hash();
        let err = sim
            .apply_entity_actions(&[
                EntityAction::SetSize {
                    entity: 1,
                    size: 0.07,
                },
                EntityAction::SetSize {
                    entity: 1,
                    size: 100.0,
                },
            ])
            .unwrap_err();
        assert_eq!(err.field, "size");
        assert_eq!(sim.view()[1].size, 0.07);
        assert_ne!(sim.state_hash(), hash_before);
    }

    #[test]
    fn snapshot_restore_preserves_rng_stream_and_clears_events() {
        let mut a = Simulation::new(SimConfig {
            seed: 17,
            particle_count: 8,
            fixed_dt: 1.0 / 60.0,
        });
        a.step_n(25);
        // Force events to exist on the live sim before capturing.
        a.apply_entity_action(EntityAction::Impulse {
            entity: 0,
            delta: [0.5, 0.0, 0.0],
        })
        .unwrap();
        a.step();
        let _ = a.take_events();
        let state = a.capture_state();
        assert_eq!(state.tick(), 26);
        assert_eq!(state.state_hash(), a.state_hash());

        // RNG stream continues identically from the snapshot.
        let mut expected_rng = a.rng.clone();
        let expected: Vec<u64> = (0..8).map(|_| expected_rng.next_u64()).collect();
        let mut restored = Simulation::new(SimConfig {
            seed: 999,
            particle_count: 2,
            fixed_dt: 0.5,
        });
        restored.restore_state(&state);
        assert_eq!(restored.tick(), 26);
        assert_eq!(restored.state_hash(), state.state_hash());
        assert!(restored.events().is_empty());
        assert_eq!(restored.events_dropped(), 0);
        let mut restored_rng = restored.rng.clone();
        let got: Vec<u64> = (0..8).map(|_| restored_rng.next_u64()).collect();
        assert_eq!(got, expected);

        // Clone also provides an independent snapshot (world components copied).
        let mut cloned = a.clone();
        let h = a.state_hash();
        cloned.step_n(10);
        assert_ne!(cloned.state_hash(), h);
        assert_eq!(a.state_hash(), h);
        let mut from_snap = Simulation::new(SimConfig::default());
        from_snap.restore_state(&state);
        assert_eq!(from_snap.capture_state().state_hash(), state.state_hash());
    }
}
