//! Unified record schema (one sampled step), serialized as JSONL.
//!
//! Field names share the vocabulary of `engine-env`'s observation description:
//! header `sim_tick`, `time`, `mean_speed`, `max_speed`; per-entity `id`, `px`, `py`,
//! `pz`, `vx`, `vy`, `vz`, `size`, `speed`; plus `events` (contact events recorded
//! since the previous sample). `step` is the simulation step index and `state_hash`
//! is the deterministic core state hash at that step.
//!
//! Schema `v2` added `events`/`events_dropped`; `v3` adds `actions` (entity actions
//! applied since the previous sample). Older records (v1/v2) still deserialize
//! because the added fields default to empty/zero.

use serde::{Deserialize, Serialize};

use crate::recorder::hex64;

/// Record schema identifier written into every record and manifest.
pub const RECORD_SCHEMA: &str = "engine-data/record/v3";

/// One entity's data in a record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityRecord {
    pub id: u32,
    pub px: f32,
    pub py: f32,
    pub pz: f32,
    pub vx: f32,
    pub vy: f32,
    pub vz: f32,
    pub size: f32,
    pub speed: f32,
}

/// One contact event captured since the previous sample (normalized from the
/// core's `ContactEvent`; `kind` is `wall`, `static_obstacle`, or `dynamic_pair`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventRecord {
    pub kind: String,
    /// Primary entity: bouncing/contacting body (`wall`, `static_obstacle`) or the
    /// smaller id of a colliding pair (`dynamic_pair`).
    pub a: u32,
    /// Secondary id: obstacle id (`static_obstacle`) or second body id (`dynamic_pair`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<u32>,
    /// Impact / closing normal speed (positive).
    pub speed: f32,
    /// Wall axis (`x`|`y`|`z`) for `wall` events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<String>,
    /// Wall side (+1 for the `+` wall, -1 for the `-` wall) for `wall` events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<i8>,
    /// Contact position in world units (`static_obstacle`, `dynamic_pair`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<[f32; 3]>,
    /// Contact normal (`static_obstacle`, `dynamic_pair`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<[f32; 3]>,
}

impl EventRecord {
    pub fn from_contact(event: &engine_core::sim::ContactEvent) -> Self {
        use engine_core::sim::ContactEvent;
        match *event {
            ContactEvent::Wall { entity, axis, side, speed } => Self {
                kind: "wall".to_string(),
                a: entity,
                b: None,
                speed,
                axis: Some(match axis {
                    engine_core::Axis::X => "x",
                    engine_core::Axis::Y => "y",
                    engine_core::Axis::Z => "z",
                }.to_string()),
                side: Some(side),
                point: None,
                normal: None,
            },
            ContactEvent::StaticObstacle { entity, obstacle, speed, point, normal } => Self {
                kind: "static_obstacle".to_string(),
                a: entity,
                b: Some(obstacle),
                speed,
                axis: None,
                side: None,
                point: Some(point),
                normal: Some(normal),
            },
            ContactEvent::DynamicPair { a, b, speed } => Self {
                kind: "dynamic_pair".to_string(),
                a,
                b: Some(b),
                speed,
                axis: None,
                side: None,
                point: None,
                normal: None,
            },
        }
    }
}

/// One entity action applied to the simulation (normalized from the core's
/// `EntityAction`; JSON object tagged by `kind`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActionRecord {
    /// Add `delta` to the entity's velocity.
    Impulse { entity: u32, delta: [f32; 3] },
    /// Replace the entity's velocity vector.
    SetVelocity { entity: u32, velocity: [f32; 3] },
    /// Set one velocity component; `axis` is `x`|`y`|`z`.
    SetVelocityComponent { entity: u32, axis: String, value: f32 },
    /// Set the body size (half-extent).
    SetSize { entity: u32, size: f32 },
    /// Rescale velocity to the given speed.
    SetSpeed { entity: u32, speed: f32 },
}

impl ActionRecord {
    pub fn kind(&self) -> &'static str {
        match self {
            ActionRecord::Impulse { .. } => "impulse",
            ActionRecord::SetVelocity { .. } => "set_velocity",
            ActionRecord::SetVelocityComponent { .. } => "set_velocity_component",
            ActionRecord::SetSize { .. } => "set_size",
            ActionRecord::SetSpeed { .. } => "set_speed",
        }
    }

    pub fn entity(&self) -> u32 {
        match self {
            ActionRecord::Impulse { entity, .. }
            | ActionRecord::SetVelocity { entity, .. }
            | ActionRecord::SetVelocityComponent { entity, .. }
            | ActionRecord::SetSize { entity, .. }
            | ActionRecord::SetSpeed { entity, .. } => *entity,
        }
    }

    /// Convert to the core action type, validating field values that serde cannot
    /// (axis name, finite numbers). Range/entity checks happen in the core on apply.
    pub fn to_entity_action(&self) -> Result<engine_core::EntityAction, String> {
        use engine_core::{Axis, EntityAction};
        let finite = |vals: &[f32], field: &str| -> Result<(), String> {
            for (i, v) in vals.iter().enumerate() {
                if !v.is_finite() {
                    return Err(format!("{field}[{i}] must be a finite f32, got {v}"));
                }
            }
            Ok(())
        };
        match self {
            ActionRecord::Impulse { entity, delta } => {
                finite(delta, "delta")?;
                Ok(EntityAction::Impulse { entity: *entity, delta: *delta })
            }
            ActionRecord::SetVelocity { entity, velocity } => {
                finite(velocity, "velocity")?;
                Ok(EntityAction::SetVelocity { entity: *entity, velocity: *velocity })
            }
            ActionRecord::SetVelocityComponent { entity, axis, value } => {
                let axis = match axis.to_ascii_lowercase().as_str() {
                    "x" => Axis::X,
                    "y" => Axis::Y,
                    "z" => Axis::Z,
                    other => {
                        return Err(format!(
                            "axis '{other}' is invalid; expected one of: x, y, z"
                        ));
                    }
                };
                if !value.is_finite() {
                    return Err(format!("value must be a finite f32, got {value}"));
                }
                Ok(EntityAction::SetVelocityComponent { entity: *entity, axis, value: *value })
            }
            ActionRecord::SetSize { entity, size } => {
                if !size.is_finite() {
                    return Err(format!("size must be a finite f32, got {size}"));
                }
                Ok(EntityAction::SetSize { entity: *entity, size: *size })
            }
            ActionRecord::SetSpeed { entity, speed } => {
                if !speed.is_finite() {
                    return Err(format!("speed must be a finite f32, got {speed}"));
                }
                Ok(EntityAction::SetSpeed { entity: *entity, speed: *speed })
            }
        }
    }

    /// Build a record from a core action (inverse of [`Self::to_entity_action`]).
    pub fn from_entity_action(action: &engine_core::EntityAction) -> Self {
        use engine_core::{Axis, EntityAction};
        match *action {
            EntityAction::Impulse { entity, delta } => ActionRecord::Impulse { entity, delta },
            EntityAction::SetVelocity { entity, velocity } => {
                ActionRecord::SetVelocity { entity, velocity }
            }
            EntityAction::SetVelocityComponent { entity, axis, value } => {
                let axis = match axis {
                    Axis::X => "x",
                    Axis::Y => "y",
                    Axis::Z => "z",
                };
                ActionRecord::SetVelocityComponent {
                    entity,
                    axis: axis.to_string(),
                    value,
                }
            }
            EntityAction::SetSize { entity, size } => ActionRecord::SetSize { entity, size },
            EntityAction::SetSpeed { entity, speed } => ActionRecord::SetSpeed { entity, speed },
        }
    }
}

/// One sampled step (one JSONL line in `data.jsonl`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    /// Simulation step index (0 = initial state before any step).
    pub step: u64,
    /// Same value as `step`, named for consistency with `engine-env`'s `sim_tick`.
    pub sim_tick: u64,
    /// Simulation time in seconds at this step.
    pub time: f64,
    /// Deterministic state hash (FNV-1a 64, 16 hex chars).
    pub state_hash: String,
    pub mean_speed: f32,
    pub max_speed: f32,
    pub entity_count: usize,
    /// Entities in deterministic id order.
    pub entities: Vec<EntityRecord>,
    /// Contact events emitted since the previous sample (accumulated over
    /// `sample_every` steps; empty for the initial sample). Deterministic order.
    #[serde(default)]
    pub events: Vec<EventRecord>,
    /// Contact events dropped by the core's per-step cap since the previous sample.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub events_dropped: u64,
    /// Entity actions applied to the simulation since the previous sample, in
    /// application order (empty for the initial sample unless step-0 actions ran).
    #[serde(default)]
    pub actions: Vec<ActionRecord>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

impl Record {
    pub fn to_json_line(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json_line(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }

    /// Build a record from a simulation's current state (no events/actions).
    pub fn capture(sim: &engine_core::Simulation, step: u64) -> Self {
        Self::capture_full(sim, step, Vec::new(), 0, Vec::new())
    }

    /// Build a record from a simulation's current state plus events since the
    /// previous sample (no actions).
    pub fn capture_with_events(
        sim: &engine_core::Simulation,
        step: u64,
        events: Vec<EventRecord>,
        events_dropped: u64,
    ) -> Self {
        Self::capture_full(sim, step, events, events_dropped, Vec::new())
    }

    /// Build a full record: state + events + applied actions since the last sample.
    pub fn capture_full(
        sim: &engine_core::Simulation,
        step: u64,
        events: Vec<EventRecord>,
        events_dropped: u64,
        actions: Vec<ActionRecord>,
    ) -> Self {
        // One snapshot pass: derive stats and the state hash from the same view
        // (avoids the extra snapshot allocations inside sim.stats()/sim.state_hash()).
        let particles = sim.view();
        let (mean_speed, max_speed) = if particles.is_empty() {
            (0.0, 0.0)
        } else {
            let sum: f32 = particles.iter().map(|p| p.speed).sum();
            let max = particles
                .iter()
                .map(|p| p.speed)
                .fold(f32::NEG_INFINITY, f32::max);
            (sum / particles.len() as f32, max)
        };
        let state_hash = state_hash_of_view(
            sim.tick(),
            sim.time(),
            &particles,
            &sim.door_progress_states(),
            &sim.seesaw_tilts(),
        );
        let entities: Vec<EntityRecord> = particles
            .iter()
            .map(|p| EntityRecord {
                id: p.id,
                px: p.position[0],
                py: p.position[1],
                pz: p.position[2],
                vx: p.velocity[0],
                vy: p.velocity[1],
                vz: p.velocity[2],
                size: p.size,
                speed: p.speed,
            })
            .collect();
        Self {
            schema: RECORD_SCHEMA.to_string(),
            step,
            sim_tick: sim.tick(),
            time: sim.time(),
            state_hash: hex64(state_hash),
            mean_speed,
            max_speed,
            entity_count: entities.len(),
            entities,
            events,
            events_dropped,
            actions,
        }
    }
}

/// FNV-1a 64 state hash matching `Simulation::state_hash` (tick, time bits, then
/// per particle id/position/velocity/size in little-endian byte order).
fn state_hash_of_view(
    tick: u64,
    time: f64,
    particles: &[engine_core::ParticleView],
    doors: &[(u32, f32)],
    seesaws: &[(u32, f32)],
) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    #[inline]
    fn feed(mut h: u64, bytes: &[u8]) -> u64 {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(PRIME);
        }
        h
    }
    let mut h = OFFSET;
    h = feed(h, &tick.to_le_bytes());
    h = feed(h, &time.to_bits().to_le_bytes());
    for p in particles {
        h = feed(h, &p.id.to_le_bytes());
        for c in p.position {
            h = feed(h, &c.to_bits().to_le_bytes());
        }
        for c in p.velocity {
            h = feed(h, &c.to_bits().to_le_bytes());
        }
        h = feed(h, &p.size.to_bits().to_le_bytes());
    }
    for &(entity, progress) in doors {
        h = feed(h, &entity.to_le_bytes());
        h = feed(h, &progress.to_bits().to_le_bytes());
    }
    for &(entity, tilt) in seesaws {
        h = feed(h, &entity.to_le_bytes());
        h = feed(h, &tilt.to_bits().to_le_bytes());
    }
    h
}
