//! `sim-food`: first domain crate on top of `engine-core`.
//!
//! Models food production (proteins, fats, carbohydrates) as data-driven
//! resources, processes, and scenarios loaded from TOML. The world is
//! deterministic, tickable, mass-balanced, and independent of rendering.

pub mod composition;
pub mod error;
pub mod process;
pub mod resource;
pub mod scenario;
pub mod world;

pub use composition::Composition;
pub use error::Error;
pub use process::{Flow, ProcessCatalog, ProcessDef};
pub use resource::{ResourceCatalog, ResourceDef};
pub use scenario::{BatchDef, EquipmentDef, EquipmentKind, ScenarioDef};
pub use world::{
    Batch, BatchView, EntityId, Equipment, EquipmentView, FoodSim, FoodSnapshot, MassBalance,
};

/// TOML files bundled into the crate (also present under `crates/sim-food/data/`).
pub mod embedded {
    pub const RESOURCES_TOML: &str = include_str!("../data/resources.toml");
    pub const PROCESSES_TOML: &str = include_str!("../data/processes.toml");
    pub const SCENARIO_SOY_PRESS_TOML: &str = include_str!("../data/scenarios/soy_press.toml");
}

impl FoodSim {
    /// Build the bundled soy pressing scenario from embedded TOML data.
    pub fn bundled_soy_press() -> Result<Self, Error> {
        Self::from_toml_strs(
            embedded::RESOURCES_TOML,
            embedded::PROCESSES_TOML,
            embedded::SCENARIO_SOY_PRESS_TOML,
        )
    }
}
