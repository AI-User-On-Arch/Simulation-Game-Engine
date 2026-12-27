//! `engine-core`: headless, deterministic simulation core.
//!
//! No window, GPU, or rendering dependencies are allowed in this crate.

pub mod rng;
pub mod scenario;
pub mod sim;

pub use rng::DeterministicRng;
pub use scenario::{
    ASSERT_ENTITY_FIELDS, AssertDef, AssertOp, AssertOutcome, AssertReport, AssertTarget, Axis,
    BEHAVIOR_BOUNCE, BEHAVIOR_PHYSICS, BEHAVIOR_STATIC, Behavior, ColliderArc, ColliderBox, ColliderRamp, ConveyorDef, ConveyorDir, DEFAULT_ENTITY_ROTATION, DoorDef, DoorOpen, ElevatorDef, ElevatorMode,
    DEFAULT_FRICTION, DEFAULT_GRAVITY, DEFAULT_RESTITUTION, Distribution, EntityDef, GroupDef, KindDef, LocationDef, MAX_COLLIDER_BOXES, MAX_ENTITY_ROTATION_DEG, MAX_ASSERT_STEP, MAX_DAMPING,
    MAX_EXTENDS_DEPTH, MAX_ENTITY_NAME_LEN, MAX_ENTITY_TAG_LEN, MAX_ENTITY_TAGS, MAX_FRICTION, MAX_GRAVITY,
    MAX_GROUP_NAME_LEN, MAX_GROUPS, MAX_LOCATION_NAME_LEN, MAX_LOCATIONS, MAX_SUBSTEPS, RampAxis,
    MIN_ENTITY_ROTATION_DEG, ParamDef, ParamRange, ParamType, Region, Scenario, ScenarioError,
    Shape, SpawnRule, evaluate_asserts, parse_state_hash, schema,
};
pub use sim::{
    ActionError, ContactEvent, EntityAction, MAX_CONTACT_EVENTS_PER_STEP, MAX_ENTITY_SIZE,
    MAX_ENTITY_SPEED, MIN_ENTITY_SIZE, ParticleView, SimConfig, SimStats, Simulation,
    SimulationState, Snapshot,
};
