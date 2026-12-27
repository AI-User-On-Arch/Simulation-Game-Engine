//! In-memory scenario overrides for `--set <path>=<toml value>` (repeatable).
//!
//! Supported paths:
//! - top-level: `seed`, `fixed_dt`, `half_extent`, `gravity` (`[x, y, z]`),
//!   `damping`, `restitution`, `friction`, `substeps`;
//! - kind parameters: `kinds.<kind>.<param>` or `kinds.<kind>.params.<param>`
//!   (sets that parameter's `default`), or the full
//!   `kinds.<kind>.params.<param>.<default|min|max|unit|type>`;
//!   `kinds.<kind>.behavior` (`bounce`|`physics`|`static`) is also accepted.
//!   Built-in kinds are materialized into `scenario.kinds` on first override;
//! - explicit entities: `entities.<index>.kind`,
//!   `entities.<index>.position|rotation|velocity` (`[x, y, z]`),
//!   `entities.<index>.params.<name>`.
//!
//! Values are parsed as TOML (`0.02`, `[0.0, -9.81, 0.0]`, `"text"`). Overrides
//! are applied in command-line order; `--seed` is applied after them (so
//! `--seed` wins if both set the seed). Invalid paths/values return an error
//! naming the `--set` spec; the resulting scenario is validated by the caller.

use engine_core::Scenario;

/// Collect values following every occurrence of `flag` in `flags` (order kept).
pub fn option_values(flags: &[String], flag: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < flags.len() {
        if flags[i] == flag {
            let Some(v) = flags.get(i + 1) else {
                return Err(format!("missing value for {flag}"));
            };
            out.push(v.clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn parse_value(path: &str, raw: &str) -> Result<toml::Value, String> {
    let wrapped = format!("v = {raw}");
    let parsed: toml::Table = toml::from_str(&wrapped)
        .map_err(|e| format!("--set {path}={raw}: invalid TOML value: {e}"))?;
    parsed
        .get("v")
        .cloned()
        .ok_or_else(|| format!("--set {path}={raw}: invalid TOML value"))
}

fn as_f32(path: &str, raw: &str, v: &toml::Value) -> Result<f32, String> {
    match v {
        toml::Value::Float(f) => Ok(*f as f32),
        toml::Value::Integer(i) => Ok(*i as f32),
        _ => Err(format!("--set {path}={raw}: expected a number")),
    }
}

fn as_u64(path: &str, raw: &str, v: &toml::Value) -> Result<u64, String> {
    match v {
        toml::Value::Integer(i) if *i >= 0 => Ok(*i as u64),
        toml::Value::Integer(i) => Err(format!("--set {path}={raw}: expected a non-negative integer, got {i}")),
        _ => Err(format!("--set {path}={raw}: expected an integer")),
    }
}

fn as_string<'a>(path: &str, raw: &str, v: &'a toml::Value) -> Result<&'a str, String> {
    v.as_str()
        .ok_or_else(|| format!("--set {path}={raw}: expected a string"))
}

fn as_vec3(path: &str, raw: &str, v: &toml::Value) -> Result<[f32; 3], String> {
    let arr = v
        .as_array()
        .ok_or_else(|| format!("--set {path}={raw}: expected [x, y, z] array"))?;
    if arr.len() != 3 {
        return Err(format!(
            "--set {path}={raw}: expected 3 numbers, got {}",
            arr.len()
        ));
    }
    let mut out = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        out[i] = as_f32(path, raw, item)?;
    }
    Ok(out)
}

fn ensure_kind<'a>(scenario: &'a mut Scenario, path: &str, raw: &str, name: &str) -> Result<&'a mut engine_core::KindDef, String> {
    if !scenario.kinds.contains_key(name) {
        match engine_core::scenario::builtin_kinds().remove(name) {
            Some(base) => {
                scenario.kinds.insert(name.to_string(), base);
            }
            None => {
                return Err(format!(
                    "--set {path}={raw}: unknown kind '{name}'; expected a built-in or scenario-defined kind"
                ));
            }
        }
    }
    Ok(scenario.kinds.get_mut(name).unwrap())
}

fn apply_one(scenario: &mut Scenario, path: &str, raw: &str) -> Result<(), String> {
    let value = parse_value(path, raw)?;
    let tokens: Vec<&str> = path.split('.').collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return Err(format!("--set {path}: empty path segment"));
    }
    match tokens.as_slice() {
        ["seed"] => scenario.seed = as_u64(path, raw, &value)?,
        ["fixed_dt"] => scenario.fixed_dt = as_f32(path, raw, &value)?,
        ["half_extent"] => scenario.half_extent = as_f32(path, raw, &value)?,
        ["damping"] => scenario.damping = as_f32(path, raw, &value)?,
        ["restitution"] => scenario.restitution = as_f32(path, raw, &value)?,
        ["friction"] => scenario.friction = as_f32(path, raw, &value)?,
        ["gravity"] => scenario.gravity = as_vec3(path, raw, &value)?,
        ["substeps"] => {
            let n = as_u64(path, raw, &value)?;
            scenario.substeps = u32::try_from(n)
                .map_err(|_| format!("--set {path}={raw}: substeps out of range"))?;
        }
        ["kinds", name, rest @ ..] => {
            let kind = ensure_kind(scenario, path, raw, name)?;
            match rest {
                ["behavior"] => {
                    let s = as_string(path, raw, &value)?;
                    kind.behavior = match s {
                        "bounce" => engine_core::Behavior::Bounce,
                        "physics" => engine_core::Behavior::Physics,
                        "static" => engine_core::Behavior::Static,
                        other => {
                            return Err(format!(
                                "--set {path}={raw}: unknown behavior '{other}'; expected bounce|physics|static"
                            ));
                        }
                    };
                }
                [param] => set_param_field(kind, path, raw, param, "default", &value)?,
                ["params", param] => set_param_field(kind, path, raw, param, "default", &value)?,
                ["params", param, field] => set_param_field(kind, path, raw, param, field, &value)?,
                _ => {
                    return Err(format!(
                        "--set {path}: unsupported kind path; expected behavior or kinds.<kind>[.params].<param>[.default|min|max|unit|type]"
                    ));
                }
            }
        }
        ["entities", idx_s, rest @ ..] => {
            let idx: usize = idx_s
                .parse()
                .map_err(|_| format!("--set {path}={raw}: entity index '{idx_s}' is not an integer"))?;
            if idx >= scenario.entities.len() {
                return Err(format!(
                    "--set {path}={raw}: entity index {idx} out of range; expected 0..{}",
                    scenario.entities.len()
                ));
            }
            let ent = &mut scenario.entities[idx];
            match rest {
                ["kind"] => ent.kind = as_string(path, raw, &value)?.to_string(),
                ["position"] => ent.position = as_vec3(path, raw, &value)?,
                ["rotation"] => ent.rotation = as_vec3(path, raw, &value)?,
                ["velocity"] => ent.velocity = Some(as_vec3(path, raw, &value)?),
                ["params", p] => {
                    ent.params.insert(p.to_string(), as_f32(path, raw, &value)?);
                }
                _ => {
                    return Err(format!(
                        "--set {path}: unsupported entity path; expected kind, position, velocity, rotation, or params.<name>"
                    ));
                }
            }
        }
        _ => {
            return Err(format!(
                "--set {path}: unsupported override path; supported: seed, fixed_dt, half_extent, gravity, damping, restitution, friction, substeps, kinds.<kind>[.params].<param>[.default|min|max|unit|type], entities.<index>.<field>"
            ));
        }
    }
    Ok(())
}

fn set_param_field(
    kind: &mut engine_core::KindDef,
    path: &str,
    raw: &str,
    param: &str,
    field: &str,
    value: &toml::Value,
) -> Result<(), String> {
    let Some(pdef) = kind.params.get_mut(param) else {
        return Err(format!(
            "--set {path}={raw}: unknown parameter '{param}'; expected one of: {}",
            kind.params.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
    };
    match field {
        "default" => pdef.default = as_f32(path, raw, value)?,
        "min" => pdef.min = as_f32(path, raw, value)?,
        "max" => pdef.max = as_f32(path, raw, value)?,
        "unit" => {
            let s = as_string(path, raw, value)?;
            pdef.unit = if s.is_empty() { None } else { Some(s.to_string()) };
        }
        "type" => {
            let s = as_string(path, raw, value)?;
            if s != "f32" {
                return Err(format!(
                    "--set {path}={raw}: only parameter type 'f32' is supported"
                ));
            }
        }
        other => {
            return Err(format!(
                "--set {path}: unsupported parameter field '{other}'; expected default, min, max, unit, or type"
            ));
        }
    }
    Ok(())
}

/// Apply `--set` specs (`path=value`, in order) to `scenario` in memory.
pub fn apply_set_specs(scenario: &mut Scenario, specs: &[String]) -> Result<(), String> {
    for spec in specs {
        let Some((path, raw)) = spec.split_once('=') else {
            return Err(format!("--set '{spec}': expected <path>=<value>"));
        };
        let path = path.trim();
        if path.is_empty() {
            return Err(format!("--set '{spec}': empty path"));
        }
        apply_one(scenario, path, raw.trim())?;
    }
    Ok(())
}
