//! Scenario-backed editor model.
//!
//! The `Scenario` is the authoritative editor state: the live simulation is
//! rebuilt from it after every edit, and Save serializes it back to TOML.
//! This module only maps scenario entities onto the live particle view for
//! rendering/picking and keeps an audit log of edits since the last save.

use std::collections::BTreeMap;

use engine_core::scenario::Axis;
use engine_core::{
    Distribution, KindDef, ParamRange, ParticleView, Region, Scenario, SpawnRule,
};

/// One kind offered by the editor palette (derived from `Scenario::effective_kinds`).
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteKind {
    pub name: String,
    pub blurb: String,
    pub default_size: f32,
    pub default_speed: f32,
}

/// Palette entries sorted by kind name. Built-in and scenario-defined kinds all appear.
pub fn palette_kinds(scenario: &Scenario) -> Vec<PaletteKind> {
    scenario
        .effective_kinds()
        .iter()
        .map(|(name, def)| PaletteKind {
            name: name.clone(),
            blurb: kind_blurb(def),
            default_size: param_default(def, "size", 0.045),
            default_speed: param_default(def, "speed", 0.6),
        })
        .collect()
}

fn kind_blurb(def: &KindDef) -> String {
    let params: Vec<String> = def
        .params
        .iter()
        .map(|(name, p)| format!("{name} {:.3}..{:.3}", p.min, p.max))
        .collect();
    format!(
        "behavior: {} · params: {}",
        def.behavior.as_str(),
        if params.is_empty() {
            "(none)".to_owned()
        } else {
            params.join(", ")
        }
    )
}

pub fn param_default(def: &KindDef, name: &str, fallback: f32) -> f32 {
    def.params
        .get(name)
        .map(|p| p.default)
        .unwrap_or(fallback)
}

/// Default uniform box spawn rule for `kind`, sized to the scenario box.
pub fn default_spawn_rule(kind: &str, count: u32, scenario: &Scenario) -> SpawnRule {
    let inner = 0.6 * scenario.half_extent;
    let mut overrides = BTreeMap::new();
    if let Some(kind_def) = scenario.effective_kinds().get(kind) {
        if let Some(p) = kind_def.params.get("size") {
            overrides.insert(
                "size".to_string(),
                ParamRange::Range {
                    min: p.default * 0.7,
                    max: p.default * 1.3,
                },
            );
        }
        if let Some(p) = kind_def.params.get("speed") {
            overrides.insert(
                "speed".to_string(),
                ParamRange::Range {
                    min: p.default * 0.5,
                    max: p.default * 1.5,
                },
            );
        }
    }
    SpawnRule {
        kind: kind.to_string(),
        count: count.max(1),
        region: Region::Box {
            min: [-inner, -inner, -inner],
            max: [inner, inner, inner],
        },
        distribution: Distribution::Uniform,
        overrides,
    }
}

/// Append a default spawn rule and return its index.
pub fn add_spawn_rule(scenario: &mut Scenario, kind: &str) -> usize {
    let rule = default_spawn_rule(kind, 16, scenario);
    scenario.spawn_rules.push(rule);
    scenario.spawn_rules.len() - 1
}

/// Duplicate the spawn rule at `index`, returning the new rule's index.
pub fn duplicate_spawn_rule(scenario: &mut Scenario, index: usize) -> Option<usize> {
    let rule = scenario.spawn_rules.get(index)?.clone();
    scenario.spawn_rules.push(rule);
    Some(scenario.spawn_rules.len() - 1)
}

/// Remove the spawn rule at `index`.
pub fn remove_spawn_rule(scenario: &mut Scenario, index: usize) -> bool {
    if index < scenario.spawn_rules.len() {
        scenario.spawn_rules.remove(index);
        true
    } else {
        false
    }
}

/// Center and half-extents of a region, for uniform center/size editing.
pub fn region_parts(region: &Region) -> ([f32; 3], [f32; 3]) {
    match region {
        Region::Box { min, max } => (
            [
                (min[0] + max[0]) * 0.5,
                (min[1] + max[1]) * 0.5,
                (min[2] + max[2]) * 0.5,
            ],
            [
                (max[0] - min[0]).abs() * 0.5,
                (max[1] - min[1]).abs() * 0.5,
                (max[2] - min[2]).abs() * 0.5,
            ],
        ),
        Region::Plane { axis, at, u, v } => {
            let (ua, va) = plane_axes(*axis);
            let fixed = axis_index(*axis);
            let mut center = [0.0f32; 3];
            let mut half = [0.0f32; 3];
            center[fixed] = *at;
            center[ua] = (u[0] + u[1]) * 0.5;
            center[va] = (v[0] + v[1]) * 0.5;
            half[fixed] = 0.0;
            half[ua] = (u[1] - u[0]).abs() * 0.5;
            half[va] = (v[1] - v[0]).abs() * 0.5;
            (center, half)
        }
    }
}

/// Build a box region from center + non-negative half-extents.
pub fn box_region_from_parts(center: [f32; 3], half: [f32; 3]) -> Region {
    let half = [half[0].abs(), half[1].abs(), half[2].abs()];
    Region::Box {
        min: [
            center[0] - half[0],
            center[1] - half[1],
            center[2] - half[2],
        ],
        max: [
            center[0] + half[0],
            center[1] + half[1],
            center[2] + half[2],
        ],
    }
}

/// Build a plane region from axis, fixed coordinate, and axis spans.
pub fn plane_region(axis: Axis, at: f32, u: [f32; 2], v: [f32; 2]) -> Region {
    let u = if u[0] <= u[1] { u } else { [u[1], u[0]] };
    let v = if v[0] <= v[1] { v } else { [v[1], v[0]] };
    Region::Plane { axis, at, u, v }
}

/// Axis label helper for UI.
pub fn axis_label(axis: Axis) -> &'static str {
    match axis {
        Axis::X => "X",
        Axis::Y => "Y",
        Axis::Z => "Z",
    }
}

fn axis_index(axis: Axis) -> usize {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

fn plane_axes(axis: Axis) -> (usize, usize) {
    match axis {
        Axis::X => (1, 2),
        Axis::Y => (0, 2),
        Axis::Z => (0, 1),
    }
}

/// Re-express a region as a plane on `new_axis` (keeping center/size).
pub fn plane_on_axis(region: &Region, new_axis: Axis) -> Region {
    let (center, half) = region_parts(region);
    let (ua, va) = plane_axes(new_axis);
    plane_region(
        new_axis,
        center[axis_index(new_axis)],
        [center[ua] - half[ua], center[ua] + half[ua]],
        [center[va] - half[va], center[va] + half[va]],
    )
}


/// One entity as the editor sees it (live simulation view + scenario origin).
#[derive(Clone, Debug, PartialEq)]
pub struct EditorEntity {
    pub id: u32,
    /// Kind name from the scenario (`entities[i].kind` or spawn rule kind).
    pub kind: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub velocity: [f32; 3],
    pub size: f32,
    pub speed: f32,
    /// Visual/outliner metadata from the scenario entity (`None`/empty for generated).
    pub name: Option<String>,
    pub tags: Vec<String>,
    /// True for explicit `[[entities]]` entries (editable in place); false for
    /// bulk `[[spawn]]` output (read-only; duplicate to make an explicit copy).
    pub explicit: bool,
}

impl EditorEntity {
    pub fn to_view(&self) -> ParticleView {
        ParticleView {
            id: self.id,
            position: self.position,
            velocity: self.velocity,
            size: self.size,
            speed: self.speed,
        }
    }
}

/// Audit log of edits applied to the scenario since the last save.
#[derive(Clone, Debug, PartialEq)]
pub enum EntityEdit {
    Move { id: u32, position: [f32; 3] },
    Spawn { id: u32, kind: String, position: [f32; 3] },
    Delete { id: u32, kind: String },
    Param { id: u32, name: String, value: f32 },
    Rotation { id: u32, rotation: [f32; 3] },
    /// Group edit (create/rename/ungroup/delete/duplicate) for the audit log.
    Group { change: String },
    /// Entity metadata edit (name/tags) for the audit log.
    Meta { id: u32, change: String },
    /// Spawn-rule edit (add/duplicate/remove/field change) for the audit log.
    SpawnRule { index: usize, change: String },
    /// Scenario-level setting change (seed, fixed_dt, ...).
    Setting { name: String },
}

#[derive(Clone, Debug, Default)]
pub struct EditLog {
    edits: Vec<EntityEdit>,
}

impl EditLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_dirty(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn edits(&self) -> &[EntityEdit] {
        &self.edits
    }

    pub fn clear(&mut self) {
        self.edits.clear();
    }

    pub fn record(&mut self, edit: EntityEdit) {
        // Collapse repeated drag moves of the same entity into one log entry.
        if let EntityEdit::Move { id, position } = &edit {
            if let Some(EntityEdit::Move {
                id: last_id,
                position: last_pos,
            }) = self.edits.last_mut()
            {
                if last_id == id {
                    *last_pos = *position;
                    return;
                }
            }
        }
        self.edits.push(edit);
    }
}

/// Effective kinds and their behavior names ("particle" -> "bounce").
pub fn kind_behaviors(scenario: &Scenario) -> Vec<(String, String)> {
    scenario
        .effective_kinds()
        .into_iter()
        .map(|(name, def)| (name, def.behavior.as_str().to_owned()))
        .collect()
}

/// One-line description of an edit-log entry for the bottom panel.
pub fn describe_edit(edit: &EntityEdit) -> String {
    match edit {
        EntityEdit::Move { id, position } => format!(
            "move #{id} → ({:+.2}, {:+.2}, {:+.2})",
            position[0], position[1], position[2]
        ),
        EntityEdit::Spawn { id, kind, position } => format!(
            "spawn {kind} #{id} @ ({:+.2}, {:+.2}, {:+.2})",
            position[0], position[1], position[2]
        ),
        EntityEdit::Delete { id, kind } => format!("delete {kind} #{id}"),
        EntityEdit::Param { id, name, value } => format!("param #{id}.{name} = {value:.3}"),
        EntityEdit::Rotation { id, rotation } => format!(
            "rotate #{id} → ({:.0}°, {:.0}°, {:.0}°)",
            rotation[0], rotation[1], rotation[2]
        ),
        EntityEdit::Group { change } => format!("group {change}"),
        EntityEdit::Meta { id, change } => format!("meta #{id} {change}"),
        EntityEdit::SpawnRule { index, change } => format!("spawn rule #{index}: {change}"),
        EntityEdit::Setting { name } => format!("setting: {name}"),
    }
}

/// Clamp a position into the scenario world box for an entity of `size`.
pub fn clamp_to_scenario(scenario: &Scenario, size: f32, position: [f32; 3]) -> [f32; 3] {
    let limit = (scenario.half_extent - size).max(0.0);
    [
        position[0].clamp(-limit, limit),
        position[1].clamp(-limit, limit),
        position[2].clamp(-limit, limit),
    ]
}

/// Map live particle ids to their scenario kind name.
///
/// `Scenario::build` emits explicit entities first (id == explicit index), then
/// each spawn rule's entities in rule order (deterministic RNG, independent of
/// tick). Returns `None` for ids outside that layout.
fn kind_for_id(scenario: &Scenario, explicit_count: usize, id: u32) -> Option<String> {
    let idx = id as usize;
    if idx < explicit_count {
        return Some(scenario.entities[idx].kind.clone());
    }
    let mut cursor = explicit_count;
    for rule in &scenario.spawn_rules {
        let count = rule.count as usize;
        if idx < cursor + count {
            return Some(rule.kind.clone());
        }
        cursor += count;
    }
    None
}

/// Compose editor entities from the scenario layout and the live particle view.
pub fn compose_entities(scenario: &Scenario, base: &[ParticleView]) -> Vec<EditorEntity> {
    let explicit_count = scenario.entities.len();
    base.iter()
        .map(|p| {
            let kind = kind_for_id(scenario, explicit_count, p.id).unwrap_or_else(|| "?".into());
            let explicit = (p.id as usize) < explicit_count;
            EditorEntity {
                id: p.id,
                kind,
                position: p.position,
                rotation: if explicit {
                    scenario.entities[p.id as usize].rotation
                } else {
                    [0.0; 3]
                },
                velocity: p.velocity,
                size: p.size,
                speed: p.speed,
                name: if explicit {
                    scenario.entities[p.id as usize].name.clone()
                } else {
                    None
                },
                tags: if explicit {
                    scenario.entities[p.id as usize].tags.clone()
                } else {
                    Vec::new()
                },
                explicit,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn demo_scenario() -> Scenario {
        let mut s = Scenario::default();
        s.entities.push(engine_core::EntityDef {
            kind: "particle".into(),
            position: [0.2, 0.0, 0.0],
            velocity: Some([0.5, 0.0, 0.0]),
            rotation: [0.0; 3],
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            params: BTreeMap::new(),
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        s.spawn_rules.push(engine_core::SpawnRule {
            kind: "particle".into(),
            count: 2,
            region: engine_core::Region::Box {
                min: [-0.5, -0.5, -0.5],
                max: [0.5, 0.5, 0.5],
            },
            distribution: engine_core::Distribution::Uniform,
            overrides: BTreeMap::new(),
        });
        s
    }

    #[test]
    fn compose_marks_explicit_and_spawned_entities() {
        let scenario = demo_scenario();
        let base = scenario.build().unwrap().view();
        let entities = compose_entities(&scenario, &base);
        assert_eq!(entities.len(), 3);
        assert!(entities[0].explicit);
        assert_eq!(entities[0].kind, "particle");
        assert!(!entities[1].explicit);
        assert!(!entities[2].explicit);
    }

    #[test]
    fn palette_lists_effective_kinds_with_defaults() {
        let scenario = demo_scenario();
        let palette = palette_kinds(&scenario);
        let particle = palette
            .iter()
            .find(|k| k.name == "particle")
            .expect("built-in particle kind");
        assert!((particle.default_size - 0.045).abs() < 1.0e-6);
        assert!((particle.default_speed - 0.6).abs() < 1.0e-6);
    }

    #[test]
    fn edit_log_collapses_drag_moves_and_tracks_dirty() {
        let mut log = EditLog::new();
        assert!(!log.is_dirty());
        log.record(EntityEdit::Move {
            id: 0,
            position: [0.1, 0.0, 0.0],
        });
        log.record(EntityEdit::Move {
            id: 0,
            position: [0.2, 0.0, 0.0],
        });
        assert_eq!(log.edits().len(), 1);
        assert_eq!(
            log.edits()[0],
            EntityEdit::Move {
                id: 0,
                position: [0.2, 0.0, 0.0]
            }
        );
        log.clear();
        assert!(!log.is_dirty());
    }

    #[test]
    fn kind_behaviors_lists_effective_kinds() {
        let scenario = demo_scenario();
        let behaviors = kind_behaviors(&scenario);
        assert!(behaviors.contains(&("particle".to_string(), "bounce".to_string())));
    }

    #[test]
    fn describe_edit_formats_every_variant() {
        assert!(describe_edit(&EntityEdit::Move {
            id: 2,
            position: [0.1, -0.2, 0.3]
        })
        .contains("#2"));
        assert!(describe_edit(&EntityEdit::Spawn {
            id: 3,
            kind: "particle".into(),
            position: [0.0; 3]
        })
        .contains("spawn particle #3"));
        assert!(describe_edit(&EntityEdit::Delete {
            id: 4,
            kind: "particle".into()
        })
        .contains("#4"));
        assert!(describe_edit(&EntityEdit::Param {
            id: 0,
            name: "size".into(),
            value: 0.05
        })
        .contains("size"));
        assert!(describe_edit(&EntityEdit::SpawnRule {
            index: 1,
            change: "count".into()
        })
        .contains("spawn rule #1"));
        assert!(describe_edit(&EntityEdit::Setting {
            name: "seed".into()
        })
        .contains("seed"));
    }

    #[test]
    fn clamp_respects_half_extent_and_size() {
        let scenario = demo_scenario();
        let p = clamp_to_scenario(&scenario, 0.1, [5.0, -5.0, 0.0]);
        assert_eq!(p, [0.9, -0.9, 0.0]);
    }

    #[test]
    fn spawn_rule_add_duplicate_remove_and_roundtrip() {
        let mut s = demo_scenario();
        let added = add_spawn_rule(&mut s, "particle");
        assert_eq!(s.spawn_rules.len(), 2);
        assert_eq!(s.spawn_rules[added].count, 16);
        let dup = duplicate_spawn_rule(&mut s, added).unwrap();
        assert_eq!(s.spawn_rules.len(), 3);
        assert_eq!(s.spawn_rules[dup], s.spawn_rules[added]);
        assert!(remove_spawn_rule(&mut s, dup));
        assert_eq!(s.spawn_rules.len(), 2);
        // Edit count/region/kind and verify save -> load -> build round-trip.
        s.spawn_rules[1].count = 7;
        s.spawn_rules[1].region = box_region_from_parts([0.1, 0.0, -0.1], [0.2, 0.3, 0.4]);
        s.spawn_rules[1].distribution = Distribution::Grid;
        let before = s.build().unwrap().state_hash();
        let path = std::env::temp_dir().join("engine_app_spawn_rule_roundtrip.toml");
        s.save(&path).unwrap();
        let loaded = Scenario::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, s);
        assert_eq!(loaded.build().unwrap().state_hash(), before);
    }

    #[test]
    fn region_parts_and_shape_conversions_roundtrip() {
        let boxed = box_region_from_parts([0.1, -0.2, 0.3], [0.2, 0.1, 0.05]);
        let (center, half) = region_parts(&boxed);
        assert!((center[0] - 0.1).abs() < 1.0e-6);
        assert!((half[2] - 0.05).abs() < 1.0e-6);
        let plane = plane_on_axis(&boxed, Axis::Y);
        let (pcenter, phalf) = region_parts(&plane);
        assert!((pcenter[1] + 0.2).abs() < 1.0e-6);
        assert!((phalf[0] - 0.2).abs() < 1.0e-6);
        assert!((phalf[2] - 0.05).abs() < 1.0e-6);
        assert_eq!(axis_label(Axis::X), "X");
        let u = [0.5, -0.5];
        let normalized = plane_region(Axis::Z, 0.0, u, [0.1, 0.2]);
        assert_eq!(
            normalized,
            Region::Plane {
                axis: Axis::Z,
                at: 0.0,
                u: [-0.5, 0.5],
                v: [0.1, 0.2],
            }
        );
    }
}
