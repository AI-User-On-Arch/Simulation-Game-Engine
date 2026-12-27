//! Resource kind definitions loaded from `[[resources]]` TOML tables.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::composition::Composition;
use crate::error::Error;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDef {
    pub id: String,
    pub name: String,
    #[serde(default = "default_mass_kg")]
    pub default_mass_kg: f64,
    pub composition: Composition,
}

fn default_mass_kg() -> f64 {
    1.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceFile {
    #[serde(default)]
    pub resources: Vec<ResourceDef>,
}

impl ResourceDef {
    pub fn validate(&self) -> Result<(), Error> {
        if self.id.trim().is_empty() {
            return Err(Error::new("resource id must not be empty"));
        }
        if self.name.trim().is_empty() {
            return Err(Error::new(format!("resource '{}' has empty name", self.id)));
        }
        if !(self.default_mass_kg.is_finite() && self.default_mass_kg > 0.0) {
            return Err(Error::new(format!(
                "resource '{}' has invalid default_mass_kg: {}",
                self.id, self.default_mass_kg
            )));
        }
        self.composition
            .validate()
            .map_err(|e| Error::new(format!("resource '{}': {e}", self.id)))?;
        Ok(())
    }
}

/// Deterministically ordered (BTreeMap) catalog of resource kinds.
#[derive(Clone, Debug, Default)]
pub struct ResourceCatalog {
    by_id: BTreeMap<String, ResourceDef>,
}

impl ResourceCatalog {
    pub fn from_toml_str(source: &str) -> Result<Self, Error> {
        let file: ResourceFile =
            toml::from_str(source).map_err(|e| Error::new(format!("resources TOML: {e}")))?;
        Self::from_defs(file.resources)
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path)
            .map_err(|e| Error::new(format!("read {}: {e}", path.display())))?;
        Self::from_toml_str(&source)
    }

    pub fn from_defs(defs: impl IntoIterator<Item = ResourceDef>) -> Result<Self, Error> {
        let mut by_id = BTreeMap::new();
        for def in defs {
            def.validate()?;
            if by_id.contains_key(&def.id) {
                return Err(Error::new(format!("duplicate resource id '{}'", def.id)));
            }
            by_id.insert(def.id.clone(), def);
        }
        if by_id.is_empty() {
            return Err(Error::new("resource catalog is empty"));
        }
        Ok(Self { by_id })
    }

    pub fn get(&self, id: &str) -> Option<&ResourceDef> {
        self.by_id.get(id)
    }

    pub fn require(&self, id: &str) -> Result<&ResourceDef, Error> {
        self.by_id
            .get(id)
            .ok_or_else(|| Error::new(format!("unknown resource '{id}'")))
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

    /// Resource kinds in deterministic id order.
    pub fn iter(&self) -> impl Iterator<Item = &ResourceDef> {
        self.by_id.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_resources() {
        let cat = ResourceCatalog::from_toml_str(
            r#"
            [[resources]]
            id = "soybean"
            name = "Soybean"
            default_mass_kg = 100.0
            [resources.composition]
            protein = 0.36
            fat = 0.20
            carb = 0.30
            "#,
        )
        .unwrap();
        assert_eq!(cat.len(), 1);
        let r = cat.require("soybean").unwrap();
        assert_eq!(r.name, "Soybean");
        assert_eq!(r.composition, Composition::new(0.36, 0.20, 0.30).unwrap());
    }

    #[test]
    fn rejects_duplicate_ids_and_bad_composition() {
        let dup = r#"
            [[resources]]
            id = "a"
            name = "A"
            [resources.composition]
            protein = 0.1
            fat = 0.1
            carb = 0.1
            [[resources]]
            id = "a"
            name = "A2"
            [resources.composition]
            protein = 0.1
            fat = 0.1
            carb = 0.1
        "#;
        assert!(ResourceCatalog::from_toml_str(dup).is_err());

        let bad = r#"
            [[resources]]
            id = "b"
            name = "B"
            [resources.composition]
            protein = 0.8
            fat = 0.8
            carb = 0.1
        "#;
        assert!(ResourceCatalog::from_toml_str(bad).is_err());
    }
}
