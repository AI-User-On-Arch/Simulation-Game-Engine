//! Experiment definition, validation, expansion, and override application.

use std::collections::BTreeMap;
use std::path::Path;

use engine_core::Scenario;
use engine_core::scenario::ParamRange;
use serde::{Deserialize, Serialize};

use crate::SweepError;

/// Maximum number of variants one experiment may expand to.
pub const MAX_SWEEP_VARIANTS: usize = 1024;

/// Cartesian sweep matrix. Every non-empty list is one axis; the product expands
/// in axis order `seed -> fixed_dt -> half_extent -> params (sorted by name)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct SweepSpec {
    pub seed: Vec<u64>,
    pub fixed_dt: Vec<f32>,
    pub half_extent: Vec<f32>,
    pub params: BTreeMap<String, Vec<f32>>,
}

/// One named variant with overrides. Appended after the sweep matrix.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Variant {
    pub name: Option<String>,
    pub seed: Option<u64>,
    pub fixed_dt: Option<f32>,
    pub half_extent: Option<f32>,
    pub params: BTreeMap<String, f32>,
}

/// Concrete overrides applied on top of a base scenario for one variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct VariantOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_dt: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half_extent: Option<f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, f32>,
}

impl VariantOverrides {
    pub fn is_empty(&self) -> bool {
        self.seed.is_none()
            && self.fixed_dt.is_none()
            && self.half_extent.is_none()
            && self.params.is_empty()
    }
}

/// Where a variant came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariantOrigin {
    /// Generated from the `[sweep]` matrix.
    Sweep,
    /// Declared in `[[variants]]`.
    Named,
}

impl VariantOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            VariantOrigin::Sweep => "sweep",
            VariantOrigin::Named => "named",
        }
    }
}

/// One expanded variant (before scenario build/recording).
#[derive(Clone, Debug, PartialEq)]
pub struct ExpandedVariant {
    pub index: usize,
    pub name: String,
    pub origin: VariantOrigin,
    pub overrides: VariantOverrides,
}

/// Experiment definition, loadable from TOML (`id` and `base` required, rest defaulted).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Experiment {
    /// Experiment id; also the store directory name.
    pub id: String,
    /// Human-readable name (defaults to `id` when omitted).
    pub name: Option<String>,
    /// Path to the base scenario TOML, relative to the experiment file directory.
    pub base: String,
    /// Fixed simulation steps recorded per variant.
    pub steps: u64,
    /// Record every K steps (`>= 1`).
    pub sample_every: u32,
    /// Tags applied to every produced run (plus `experiment=<id>` and `variant=<name>`).
    pub tags: Vec<String>,
    /// Free-form notes copied into the experiment manifest.
    pub notes: String,
    /// Cartesian sweep matrix.
    pub sweep: SweepSpec,
    /// Explicit named variants, appended after the sweep.
    pub variants: Vec<Variant>,
}

impl Default for Experiment {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: None,
            base: String::new(),
            steps: 60,
            sample_every: 1,
            tags: Vec::new(),
            notes: String::new(),
            sweep: SweepSpec::default(),
            variants: Vec::new(),
        }
    }
}

impl Experiment {
    /// Parse experiment TOML (unknown keys rejected). Does not access the base file.
    pub fn from_toml_str(source: &str) -> Result<Self, SweepError> {
        toml::from_str(source).map_err(|err| {
            SweepError::new(
                String::new(),
                format!("invalid experiment TOML (unknown keys, wrong types, or syntax): {err}"),
            )
        })
    }

    /// Load experiment TOML from a file. Relative `base` paths resolve against the
    /// file's directory when running via [`Experiment::run`] or
    /// [`crate::run_experiment_file`].
    pub fn load(path: impl AsRef<Path>) -> Result<Self, SweepError> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path).map_err(|err| {
            SweepError::new(
                path.display().to_string(),
                format!("cannot read experiment file: {err}"),
            )
        })?;
        Self::from_toml_str(&source).map_err(|err| {
            SweepError::new(err.path, format!("{}: {}", path.display(), err.message))
        })
    }

    /// Experiment name stored in the manifest (`name` or `id`).
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.id.clone())
    }

    /// Validate the experiment definition (before touching the base scenario).
    pub fn validate(&self) -> Result<(), SweepError> {
        if self.id.is_empty() {
            return Err(SweepError::new(
                "id",
                "experiment requires a non-empty id (ASCII letters, digits, '-', '_', '.')",
            ));
        }
        let id_ok = self
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
            && !self.id.contains("..");
        if !id_ok {
            return Err(SweepError::new(
                "id",
                format!(
                    "invalid experiment id '{}'; expected ASCII letters, digits, '-', '_', '.' and no '..'",
                    self.id
                ),
            ));
        }
        if self.base.trim().is_empty() {
            return Err(SweepError::new(
                "base",
                "experiment requires base = \"<base scenario path>\"",
            ));
        }
        if self.sample_every == 0 {
            return Err(SweepError::new("sample_every", "sample_every must be >= 1"));
        }

        for (i, v) in self.sweep.fixed_dt.iter().enumerate() {
            if !v.is_finite() || *v <= 0.0 || *v > engine_core::scenario::MAX_FIXED_DT {
                return Err(SweepError::new(
                    format!("sweep.fixed_dt[{i}]"),
                    format!(
                        "value {v} is out of range; expected (0, {}] s",
                        engine_core::scenario::MAX_FIXED_DT
                    ),
                ));
            }
        }
        for (i, v) in self.sweep.half_extent.iter().enumerate() {
            if !v.is_finite() || *v <= 0.0 || *v > engine_core::scenario::MAX_HALF_EXTENT {
                return Err(SweepError::new(
                    format!("sweep.half_extent[{i}]"),
                    format!(
                        "value {v} is out of range; expected (0, {}] world units",
                        engine_core::scenario::MAX_HALF_EXTENT
                    ),
                ));
            }
        }
        for (name, values) in &self.sweep.params {
            for (i, v) in values.iter().enumerate() {
                if !v.is_finite() {
                    return Err(SweepError::new(
                        format!("sweep.params.{name}[{i}]"),
                        format!("value {v} must be a finite f32"),
                    ));
                }
            }
        }

        let mut names: Vec<&str> = Vec::new();
        for (i, v) in self.variants.iter().enumerate() {
            match &v.name {
                None => {
                    return Err(SweepError::new(
                        format!("variants[{i}].name"),
                        "named variant requires a non-empty name",
                    ));
                }
                Some(n) if n.trim().is_empty() => {
                    return Err(SweepError::new(
                        format!("variants[{i}].name"),
                        "named variant requires a non-empty name",
                    ));
                }
                Some(n) => {
                    if let Some(prev) = names.iter().position(|x| x == n) {
                        return Err(SweepError::new(
                            format!("variants[{i}].name"),
                            format!("duplicate variant name '{n}' (already used by variants[{prev}])"),
                        ));
                    }
                    names.push(n.as_str());
                }
            }
            if let Some(v) = v.fixed_dt {
                if !v.is_finite() || v <= 0.0 || v > engine_core::scenario::MAX_FIXED_DT {
                    return Err(SweepError::new(
                        format!("variants[{i}].fixed_dt"),
                        format!(
                            "value {v} is out of range; expected (0, {}] s",
                            engine_core::scenario::MAX_FIXED_DT
                        ),
                    ));
                }
            }
            if let Some(v) = v.half_extent {
                if !v.is_finite() || v <= 0.0 || v > engine_core::scenario::MAX_HALF_EXTENT {
                    return Err(SweepError::new(
                        format!("variants[{i}].half_extent"),
                        format!(
                            "value {v} is out of range; expected (0, {}] world units",
                            engine_core::scenario::MAX_HALF_EXTENT
                        ),
                    ));
                }
            }
            for (name, v) in &v.params {
                if !v.is_finite() {
                    return Err(SweepError::new(
                        format!("variants[{i}].params.{name}"),
                        format!("value {v} must be a finite f32"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Expand `[sweep]` (cartesian product) followed by `[[variants]]` into the
    /// ordered list of concrete variants. Deterministic and validates names/limits.
    pub fn expand_variants(&self) -> Result<Vec<ExpandedVariant>, SweepError> {
        self.validate()?;
        let mut axis_lengths: Vec<usize> = Vec::new();
        if !self.sweep.seed.is_empty() {
            axis_lengths.push(self.sweep.seed.len());
        }
        if !self.sweep.fixed_dt.is_empty() {
            axis_lengths.push(self.sweep.fixed_dt.len());
        }
        if !self.sweep.half_extent.is_empty() {
            axis_lengths.push(self.sweep.half_extent.len());
        }
        for values in self.sweep.params.values() {
            if !values.is_empty() {
                axis_lengths.push(values.len());
            }
        }
        let sweep_count: usize = if axis_lengths.is_empty() {
            0
        } else {
            axis_lengths
                .iter()
                .try_fold(1usize, |acc, n| acc.checked_mul(*n))
                .ok_or_else(|| {
                    SweepError::new(
                        "sweep",
                        format!(
                            "sweep expands to more than {MAX_SWEEP_VARIANTS} variants; shrink the matrix"
                        ),
                    )
                })?
        };
        let total = sweep_count.saturating_add(self.variants.len());
        if total > MAX_SWEEP_VARIANTS {
            return Err(SweepError::new(
                "sweep",
                format!(
                    "experiment expands to {total} variants; expected at most {MAX_SWEEP_VARIANTS}"
                ),
            ));
        }
        if total == 0 {
            return Err(SweepError::new(
                "variants",
                "experiment produces no variants; add non-empty [sweep] lists or [[variants]] entries",
            ));
        }

        let mut combos: Vec<VariantOverrides> = if sweep_count == 0 {
            Vec::new()
        } else {
            vec![VariantOverrides::default()]
        };
        if !self.sweep.seed.is_empty() {
            combos = expand_axis(combos, &self.sweep.seed, |o, v| o.seed = Some(*v));
        }
        if !self.sweep.fixed_dt.is_empty() {
            combos = expand_axis(combos, &self.sweep.fixed_dt, |o, v| o.fixed_dt = Some(*v));
        }
        if !self.sweep.half_extent.is_empty() {
            combos = expand_axis(combos, &self.sweep.half_extent, |o, v| {
                o.half_extent = Some(*v)
            });
        }
        for (pname, values) in &self.sweep.params {
            if !values.is_empty() {
                combos = expand_axis(combos, values, |o, v| {
                    o.params.insert(pname.clone(), *v);
                });
            }
        }

        let mut out = Vec::with_capacity(total);
        let mut seen_names: Vec<String> = Vec::new();
        for (i, overrides) in combos.into_iter().enumerate() {
            let name = format!("sweep-{i:04}");
            seen_names.push(name.clone());
            out.push(ExpandedVariant {
                index: i,
                name,
                origin: VariantOrigin::Sweep,
                overrides,
            });
        }
        for (i, v) in self.variants.iter().enumerate() {
            let name = v.name.clone().ok_or_else(|| {
                SweepError::new(
                    format!("variants[{i}].name"),
                    "named variant requires a non-empty name",
                )
            })?;
            if seen_names.iter().any(|n| n == &name) {
                return Err(SweepError::new(
                    format!("variants[{i}].name"),
                    format!("duplicate variant name '{name}'"),
                ));
            }
            seen_names.push(name.clone());
            let index = out.len();
            out.push(ExpandedVariant {
                index,
                name,
                origin: VariantOrigin::Named,
                overrides: VariantOverrides {
                    seed: v.seed,
                    fixed_dt: v.fixed_dt,
                    half_extent: v.half_extent,
                    params: v.params.clone(),
                },
            });
        }
        Ok(out)
    }
}

fn expand_axis<T: Clone>(
    combos: Vec<VariantOverrides>,
    values: &[T],
    mut apply: impl FnMut(&mut VariantOverrides, &T),
) -> Vec<VariantOverrides> {
    let mut out = Vec::with_capacity(combos.len() * values.len());
    for combo in &combos {
        for v in values {
            let mut next = combo.clone();
            apply(&mut next, v);
            out.push(next);
        }
    }
    out
}

impl VariantOverrides {
    /// Apply these overrides to a base scenario and validate the result.
    ///
    /// `params` entries set the parameter to a fixed value on every explicit entity
    /// and spawn rule whose kind declares that parameter (and are validated against
    /// the kind's declared range). Unknown parameter names are errors.
    pub fn apply(&self, base: &Scenario) -> Result<Scenario, SweepError> {
        let mut sc = base.clone();
        sc.extends = None;
        if let Some(seed) = self.seed {
            sc.seed = seed;
        }
        if let Some(dt) = self.fixed_dt {
            sc.fixed_dt = dt;
        }
        if let Some(extent) = self.half_extent {
            sc.half_extent = extent;
        }
        if !self.params.is_empty() {
            let kinds = sc.effective_kinds();
            let mut all_params: Vec<String> = Vec::new();
            for def in kinds.values() {
                all_params.extend(def.params.keys().cloned());
            }
            all_params.sort();
            all_params.dedup();
            for (pname, value) in &self.params {
                if !value.is_finite() {
                    return Err(SweepError::new(
                        format!("params.{pname}"),
                        format!("value {value} must be a finite f32"),
                    ));
                }
                let declaring: Vec<_> = kinds
                    .iter()
                    .filter(|(_, def)| def.params.contains_key(pname))
                    .collect();
                if declaring.is_empty() {
                    return Err(SweepError::new(
                        format!("params.{pname}"),
                        format!(
                            "unknown parameter '{pname}'; expected one of: {}",
                            if all_params.is_empty() {
                                "(none)".to_string()
                            } else {
                                all_params.join(", ")
                            }
                        ),
                    ));
                }
                for (kname, kdef) in &declaring {
                    let pdef = &kdef.params[pname];
                    if *value < pdef.min || *value > pdef.max {
                        let unit = pdef.unit.as_deref().unwrap_or("");
                        return Err(SweepError::new(
                            format!("params.{pname}"),
                            format!(
                                "parameter '{pname}': value {value} is out of range for kind '{kname}'; expected {}..={} {}",
                                pdef.min, pdef.max, unit
                            ),
                        ));
                    }
                }
                for ent in &mut sc.entities {
                    if kinds
                        .get(&ent.kind)
                        .is_some_and(|k| k.params.contains_key(pname))
                    {
                        ent.params.insert(pname.clone(), *value);
                    }
                }
                for rule in &mut sc.spawn_rules {
                    if kinds
                        .get(&rule.kind)
                        .is_some_and(|k| k.params.contains_key(pname))
                    {
                        rule.overrides
                            .insert(pname.clone(), ParamRange::Fixed(*value));
                    }
                }
            }
        }
        let issues = sc.validate();
        if !issues.is_empty() {
            let joined = issues
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(SweepError::new(
                String::new(),
                format!("scenario invalid after overrides ({} issue(s)): {joined}", issues.len()),
            ));
        }
        Ok(sc)
    }
}
