//! Scenario definitions: initial equipment/reactor entities and batches.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::process::ProcessCatalog;
use crate::resource::ResourceCatalog;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    Reactor,
    Mixer,
    Dryer,
    Press,
    Separator,
    Heater,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquipmentDef {
    pub id: String,
    pub name: String,
    pub kind: EquipmentKind,
    /// Current operating temperature in degrees Celsius.
    pub temperature_c: f64,
    /// Process assigned to this equipment, if any.
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchDef {
    pub id: String,
    pub resource: String,
    pub mass_kg: f64,
    /// Equipment entity holding this batch; empty means unassigned.
    #[serde(default)]
    pub location: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioDef {
    pub id: String,
    pub name: String,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_dt")]
    pub fixed_dt: f64,
    #[serde(default)]
    pub equipment: Vec<EquipmentDef>,
    #[serde(default)]
    pub batches: Vec<BatchDef>,
}

fn default_seed() -> u64 {
    42
}

fn default_dt() -> f64 {
    0.5
}

impl ScenarioDef {
    pub fn from_toml_str(source: &str) -> Result<Self, Error> {
        let scenario: ScenarioDef =
            toml::from_str(source).map_err(|e| Error::new(format!("scenario TOML: {e}")))?;
        Ok(scenario)
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path)
            .map_err(|e| Error::new(format!("read {}: {e}", path.display())))?;
        Self::from_toml_str(&source)
    }

    pub fn validate(
        &self,
        resources: &ResourceCatalog,
        processes: &ProcessCatalog,
    ) -> Result<(), Error> {
        if self.id.trim().is_empty() {
            return Err(Error::new("scenario id must not be empty"));
        }
        if !(self.fixed_dt.is_finite() && self.fixed_dt > 0.0) {
            return Err(Error::new(format!(
                "scenario '{}' has invalid fixed_dt: {}",
                self.id, self.fixed_dt
            )));
        }
        let mut equipment_ids = BTreeMap::new();
        for e in &self.equipment {
            if e.id.trim().is_empty() {
                return Err(Error::new(format!(
                    "scenario '{}' has equipment with empty id",
                    self.id
                )));
            }
            if equipment_ids.insert(e.id.clone(), ()).is_some() {
                return Err(Error::new(format!(
                    "scenario '{}' has duplicate equipment id '{}'",
                    self.id, e.id
                )));
            }
            if !e.temperature_c.is_finite() {
                return Err(Error::new(format!(
                    "equipment '{}' has invalid temperature_c",
                    e.id
                )));
            }
            if let Some(pid) = &e.process {
                processes.require(pid)?;
            }
        }
        let mut batch_ids = BTreeMap::new();
        for b in &self.batches {
            if b.id.trim().is_empty() {
                return Err(Error::new(format!(
                    "scenario '{}' has batch with empty id",
                    self.id
                )));
            }
            if batch_ids.insert(b.id.clone(), ()).is_some() {
                return Err(Error::new(format!(
                    "scenario '{}' has duplicate batch id '{}'",
                    self.id, b.id
                )));
            }
            if !(b.mass_kg.is_finite() && b.mass_kg > 0.0) {
                return Err(Error::new(format!(
                    "batch '{}' has invalid mass_kg: {}",
                    b.id, b.mass_kg
                )));
            }
            resources.require(&b.resource)?;
            if let Some(loc) = &b.location {
                if !equipment_ids.contains_key(loc) {
                    return Err(Error::new(format!(
                        "batch '{}' location '{}' is not an equipment id",
                        b.id, loc
                    )));
                }
            }
        }
        Ok(())
    }
}
