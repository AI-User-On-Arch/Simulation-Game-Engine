//! Process definitions loaded from `[[processes]]` TOML tables.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::resource::ResourceCatalog;

pub const RATIO_TOLERANCE: f64 = 1e-6;

/// One side of a process stoichiometry: mass share of a resource.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub resource: String,
    pub ratio: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessDef {
    pub id: String,
    pub name: String,
    /// Nominal input mass processed per second by one reactor.
    pub rate_kg_per_s: f64,
    /// Minimum reactor temperature in degrees Celsius for the process to run.
    pub temperature_c: f64,
    /// Energy in kJ per kg of input processed.
    pub energy_factor: f64,
    pub inputs: Vec<Flow>,
    pub outputs: Vec<Flow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessFile {
    #[serde(default)]
    pub processes: Vec<ProcessDef>,
}

fn validate_flows(
    process_id: &str,
    side: &str,
    flows: &[Flow],
    resources: Option<&ResourceCatalog>,
) -> Result<(), Error> {
    if flows.is_empty() {
        return Err(Error::new(format!("process '{process_id}' has no {side}")));
    }
    let mut seen = BTreeMap::new();
    let mut sum = 0.0;
    for f in flows {
        if f.resource.trim().is_empty() {
            return Err(Error::new(format!(
                "process '{process_id}' has an empty {side} resource id"
            )));
        }
        if !(f.ratio.is_finite() && f.ratio > 0.0 && f.ratio <= 1.0) {
            return Err(Error::new(format!(
                "process '{process_id}' {side} '{}' has invalid ratio {}",
                f.resource, f.ratio
            )));
        }
        if seen.insert(f.resource.clone(), ()).is_some() {
            return Err(Error::new(format!(
                "process '{process_id}' lists {side} resource '{}' twice",
                f.resource
            )));
        }
        if let Some(cat) = resources {
            if !cat.contains(&f.resource) {
                return Err(Error::new(format!(
                    "process '{process_id}' {side} references unknown resource '{}'",
                    f.resource
                )));
            }
        }
        sum += f.ratio;
    }
    if (sum - 1.0).abs() > RATIO_TOLERANCE {
        return Err(Error::new(format!(
            "process '{process_id}' {side} ratios sum to {sum}, expected 1.0"
        )));
    }
    Ok(())
}

impl ProcessDef {
    pub fn validate(&self, resources: Option<&ResourceCatalog>) -> Result<(), Error> {
        if self.id.trim().is_empty() {
            return Err(Error::new("process id must not be empty"));
        }
        if self.name.trim().is_empty() {
            return Err(Error::new(format!("process '{}' has empty name", self.id)));
        }
        if !(self.rate_kg_per_s.is_finite() && self.rate_kg_per_s > 0.0) {
            return Err(Error::new(format!(
                "process '{}' has invalid rate_kg_per_s: {}",
                self.id, self.rate_kg_per_s
            )));
        }
        if !self.temperature_c.is_finite() {
            return Err(Error::new(format!(
                "process '{}' has invalid temperature_c: {}",
                self.id, self.temperature_c
            )));
        }
        if !(self.energy_factor.is_finite() && self.energy_factor >= 0.0) {
            return Err(Error::new(format!(
                "process '{}' has invalid energy_factor: {}",
                self.id, self.energy_factor
            )));
        }
        validate_flows(&self.id, "input", &self.inputs, resources)?;
        validate_flows(&self.id, "output", &self.outputs, resources)?;
        Ok(())
    }
}

fn parse_process_file(source: &str) -> Result<ProcessFile, Error> {
    toml::from_str(source).map_err(|e| Error::new(format!("processes TOML: {e}")))
}

impl ProcessFile {
    pub fn from_toml_str(source: &str) -> Result<Self, Error> {
        parse_process_file(source)
    }
}

/// Deterministically ordered (BTreeMap) catalog of process definitions.
#[derive(Clone, Debug, Default)]
pub struct ProcessCatalog {
    by_id: BTreeMap<String, ProcessDef>,
}

impl ProcessCatalog {
    pub fn from_toml_str(source: &str, resources: &ResourceCatalog) -> Result<Self, Error> {
        let file = ProcessFile::from_toml_str(source)?;
        Self::from_defs(file.processes, resources)
    }

    pub fn from_file(path: impl AsRef<Path>, resources: &ResourceCatalog) -> Result<Self, Error> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path)
            .map_err(|e| Error::new(format!("read {}: {e}", path.display())))?;
        Self::from_toml_str(&source, resources)
    }

    pub fn from_defs(
        defs: impl IntoIterator<Item = ProcessDef>,
        resources: &ResourceCatalog,
    ) -> Result<Self, Error> {
        let mut by_id = BTreeMap::new();
        for def in defs {
            def.validate(Some(resources))?;
            if by_id.contains_key(&def.id) {
                return Err(Error::new(format!("duplicate process id '{}'", def.id)));
            }
            by_id.insert(def.id.clone(), def);
        }
        if by_id.is_empty() {
            return Err(Error::new("process catalog is empty"));
        }
        Ok(Self { by_id })
    }

    pub fn get(&self, id: &str) -> Option<&ProcessDef> {
        self.by_id.get(id)
    }

    pub fn require(&self, id: &str) -> Result<&ProcessDef, Error> {
        self.by_id
            .get(id)
            .ok_or_else(|| Error::new(format!("unknown process '{id}'")))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ProcessDef> {
        self.by_id.values()
    }
}
