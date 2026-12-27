//! Validation and simple arithmetic for protein/fat/carb mass fractions.

use serde::{Deserialize, Serialize};

/// Tolerance for fraction-sum checks in TOML definitions.
pub const FRACTION_TOLERANCE: f64 = 1e-6;

/// Mass fractions of protein, fat and carbohydrate in a resource.
///
/// Each fraction is in `[0, 1]` and their sum must not exceed `1.0`; the
/// remainder is moisture, ash, and fiber. Composition is treated as data:
/// processes convert mass, and output compositions come from resource kinds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Composition {
    pub protein: f64,
    pub fat: f64,
    pub carb: f64,
}

impl Composition {
    pub fn new(protein: f64, fat: f64, carb: f64) -> Result<Self, String> {
        let c = Self { protein, fat, carb };
        c.validate()?;
        Ok(c)
    }

    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [
            ("protein", self.protein),
            ("fat", self.fat),
            ("carb", self.carb),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(format!("composition {name} fraction out of range: {v}"));
            }
        }
        let total = self.total();
        if total > 1.0 + FRACTION_TOLERANCE {
            return Err(format!(
                "composition fractions sum to {total}, which exceeds 1.0"
            ));
        }
        Ok(())
    }

    #[inline]
    pub fn total(&self) -> f64 {
        self.protein + self.fat + self.carb
    }

    /// Component masses in kg for a given total mass (fractions times mass).
    pub fn component_masses(&self, mass_kg: f64) -> [f64; 3] {
        [
            self.protein * mass_kg,
            self.fat * mass_kg,
            self.carb * mass_kg,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_fractions_including_remainder() {
        let c = Composition::new(0.36, 0.20, 0.30).unwrap();
        assert!((c.total() - 0.86).abs() < 1e-12);
        let masses = c.component_masses(100.0);
        assert!((masses[0] - 36.0).abs() < 1e-9);
        assert!((masses[1] - 20.0).abs() < 1e-9);
        assert!((masses[2] - 30.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_negative_or_oversubscribed_fractions() {
        assert!(Composition::new(-0.1, 0.5, 0.5).is_err());
        assert!(Composition::new(0.5, 0.5, 0.5).is_err());
        assert!(Composition::new(f64::NAN, 0.0, 0.0).is_err());
        assert!(Composition::new(1.0, 0.0, 0.0).is_ok());
    }
}
