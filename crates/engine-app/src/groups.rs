//! Outliner tree + group editing (pure helpers; the app applies/commits).
//!
//! Groups come from engine-core `Scenario::groups()` (`GroupDef { name,
//! entities }` where `entities` are explicit entity indices, equal to their
//! entity ids). Group transforms are previewed/committed through the same
//! `Scenario` move/param/rotation paths as entity transforms.

use std::collections::BTreeSet;

use engine_core::{Scenario, ScenarioError};
use engine_render::rotation_matrix_deg;

use crate::editor::EditorEntity;
use crate::transform::{wrap_deg, TransformAxis, TransformMode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlinerGroupNode {
    pub index: usize,
    pub name: String,
    pub members: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct OutlinerTree {
    pub groups: Vec<OutlinerGroupNode>,
    pub ungrouped: Vec<u32>,
}

/// Split explicit entities into group nodes (in scenario group order, each with
/// its valid member ids) and ungrouped entity ids below.
pub fn build_outliner_tree(scenario: &Scenario, entities: &[EditorEntity]) -> OutlinerTree {
    let explicit: Vec<u32> = entities
        .iter()
        .filter(|e| e.explicit)
        .map(|e| e.id)
        .collect();
    let explicit_set: BTreeSet<u32> = explicit.iter().copied().collect();
    let mut grouped: BTreeSet<u32> = BTreeSet::new();
    let mut groups = Vec::with_capacity(scenario.groups().len());
    for (index, g) in scenario.groups().iter().enumerate() {
        let members: Vec<u32> = g
            .entities
            .iter()
            .map(|&i| i as u32)
            .filter(|id| explicit_set.contains(id))
            .collect();
        for id in &members {
            grouped.insert(*id);
        }
        groups.push(OutlinerGroupNode {
            index,
            name: g.name.clone(),
            members,
        });
    }
    let ungrouped = explicit
        .into_iter()
        .filter(|id| !grouped.contains(id))
        .collect();
    OutlinerTree { groups, ungrouped }
}

/// Outliner row label: kind + secondary id (`crate #3`, `player #0`).
pub fn entity_label(e: &EditorEntity) -> String {
    format!("{} #{}", e.kind, e.id)
}

/// Next free default group name (`Group 1`, `Group 2`, ...).
pub fn next_group_name(scenario: &Scenario) -> String {
    let mut n = 1usize;
    loop {
        let name = format!("Group {n}");
        if !scenario.groups().iter().any(|g| g.name == name) {
            return name;
        }
        n += 1;
    }
}

pub fn clamp_member_position(scenario: &Scenario, size: f32, position: [f32; 3]) -> [f32; 3] {
    let limit = (scenario.half_extent - size).max(0.0);
    [
        position[0].clamp(-limit, limit),
        position[1].clamp(-limit, limit),
        position[2].clamp(-limit, limit),
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupMemberSnapshot {
    pub id: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub size: f32,
}

/// Modal group transform: G moves all members by the cursor delta (per-entity
/// clamp), R rotates members around the group center (X/Y/Z axis; Y default),
/// S scales sizes and spreads members around the center (clamped to kind size
/// bounds). Original snapshots restore on cancel.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupTransformSession {
    pub group: usize,
    pub mode: TransformMode,
    pub body: (),
    pub axis: Option<TransformAxis>,
    pub original: Vec<GroupMemberSnapshot>,
    pub positions: Vec<[f32; 3]>,
    pub rotations: Vec<[f32; 3]>,
    pub sizes: Vec<f32>,
    pub size_bounds: Vec<(f32, f32)>,
    pub center: [f32; 3],
    pub cursor_start: [f32; 3],
    pub move_delta: [f32; 3],
    pub rotate_dx: f32,
    pub scale_factor: f32,
    pub half_extent: f32,
}

fn snapshot_members(members: &[EditorEntity]) -> Vec<GroupMemberSnapshot> {
    members
        .iter()
        .map(|e| GroupMemberSnapshot {
            id: e.id,
            position: e.position,
            rotation: e.rotation,
            size: e.size,
        })
        .collect()
}

fn average_position(original: &[GroupMemberSnapshot]) -> [f32; 3] {
    if original.is_empty() {
        return [0.0; 3];
    }
    let n = original.len() as f32;
    let mut c = [0.0f32; 3];
    for m in original {
        for i in 0..3 {
            c[i] += m.position[i];
        }
    }
    [c[0] / n, c[1] / n, c[2] / n]
}

impl GroupTransformSession {
    fn base(
        group: usize,
        members: &[EditorEntity],
        mode: TransformMode,
        half_extent: f32,
    ) -> Self {
        let original = snapshot_members(members);
        let center = average_position(&original);
        let positions = original.iter().map(|m| m.position).collect();
        let rotations = original.iter().map(|m| m.rotation).collect();
        let sizes = original.iter().map(|m| m.size).collect();
        let size_bounds = vec![(0.005, 0.25); original.len()];
        Self {
            group,
            mode,
            body: (),
            axis: None,
            original,
            positions,
            rotations,
            sizes,
            size_bounds,
            center,
            cursor_start: [0.0; 3],
            move_delta: [0.0; 3],
            rotate_dx: 0.0,
            scale_factor: 1.0,
            half_extent,
        }
    }

    pub fn move_start(
        group: usize,
        members: &[EditorEntity],
        cursor_start: [f32; 3],
        half_extent: f32,
    ) -> Self {
        let mut s = Self::base(group, members, TransformMode::Move, half_extent);
        s.cursor_start = cursor_start;
        s
    }

    pub fn rotate_start(group: usize, members: &[EditorEntity], half_extent: f32) -> Self {
        let mut s = Self::base(group, members, TransformMode::Rotate, half_extent);
        s.axis = Some(TransformAxis::Y);
        s
    }

    pub fn scale_start(
        group: usize,
        members: &[EditorEntity],
        size_bounds: Vec<(f32, f32)>,
        half_extent: f32,
    ) -> Self {
        let mut s = Self::base(group, members, TransformMode::Scale, half_extent);
        if size_bounds.len() == s.original.len() {
            s.size_bounds = size_bounds
                .into_iter()
                .map(|(a, b)| (a.min(b), a.max(b)))
                .collect();
        }
        s
    }

    pub fn set_axis(&mut self, axis: Option<TransformAxis>) {
        self.axis = axis;
        self.recompute();
    }

    pub fn update_move(&mut self, cursor_now: [f32; 3]) {
        if self.mode != TransformMode::Move {
            return;
        }
        self.move_delta = [
            cursor_now[0] - self.cursor_start[0],
            cursor_now[1] - self.cursor_start[1],
            cursor_now[2] - self.cursor_start[2],
        ];
        self.recompute();
    }

    pub fn update_rotate(&mut self, accumulated_dx: f32) {
        if self.mode != TransformMode::Rotate {
            return;
        }
        self.rotate_dx = accumulated_dx;
        self.recompute();
    }

    pub fn update_scale_factor(&mut self, factor: f32) {
        if self.mode != TransformMode::Scale {
            return;
        }
        self.scale_factor = if factor.is_finite() && factor > 0.0 {
            factor
        } else {
            1.0
        };
        self.recompute();
    }

    fn clamp(&self, size: f32, p: [f32; 3]) -> [f32; 3] {
        let limit = (self.half_extent - size).max(0.0);
        [
            p[0].clamp(-limit, limit),
            p[1].clamp(-limit, limit),
            p[2].clamp(-limit, limit),
        ]
    }

    fn recompute(&mut self) {
        match self.mode {
            TransformMode::Move => {
                let mut d = self.move_delta;
                if let Some(axis) = self.axis {
                    for i in 0..3 {
                        if i != axis.index() {
                            d[i] = 0.0;
                        }
                    }
                }
                for i in 0..self.original.len() {
                    let p = [
                        self.original[i].position[0] + d[0],
                        self.original[i].position[1] + d[1],
                        self.original[i].position[2] + d[2],
                    ];
                    self.positions[i] = self.clamp(self.original[i].size, p);
                    self.rotations[i] = self.original[i].rotation;
                    self.sizes[i] = self.original[i].size;
                }
            }
            TransformMode::Rotate => {
                let axis = self.axis.unwrap_or(TransformAxis::Y);
                let theta = self.rotate_dx;
                let euler = match axis {
                    TransformAxis::X => [theta, 0.0, 0.0],
                    TransformAxis::Y => [0.0, theta, 0.0],
                    TransformAxis::Z => [0.0, 0.0, theta],
                };
                let r = rotation_matrix_deg(euler);
                for i in 0..self.original.len() {
                    let m = &self.original[i];
                    let off = [
                        m.position[0] - self.center[0],
                        m.position[1] - self.center[1],
                        m.position[2] - self.center[2],
                    ];
                    let rot = [
                        r[0][0] * off[0] + r[0][1] * off[1] + r[0][2] * off[2],
                        r[1][0] * off[0] + r[1][1] * off[1] + r[1][2] * off[2],
                        r[2][0] * off[0] + r[2][1] * off[1] + r[2][2] * off[2],
                    ];
                    let p = [
                        self.center[0] + rot[0],
                        self.center[1] + rot[1],
                        self.center[2] + rot[2],
                    ];
                    self.positions[i] = self.clamp(m.size, p);
                    let mut rotation = m.rotation;
                    rotation[axis.index()] = wrap_deg(m.rotation[axis.index()] + theta);
                    self.rotations[i] = rotation;
                    self.sizes[i] = m.size;
                }
            }
            TransformMode::Scale => {
                let f = self.scale_factor;
                for i in 0..self.original.len() {
                    let m = &self.original[i];
                    let (lo, hi) = self.size_bounds.get(i).copied().unwrap_or((0.005, 0.25));
                    let size = (m.size * f).clamp(lo, hi);
                    let p = [
                        self.center[0] + (m.position[0] - self.center[0]) * f,
                        self.center[1] + (m.position[1] - self.center[1]) * f,
                        self.center[2] + (m.position[2] - self.center[2]) * f,
                    ];
                    self.sizes[i] = size;
                    self.positions[i] = self.clamp(size, p);
                    self.rotations[i] = m.rotation;
                }
            }
        }
    }

    pub fn current_center(&self) -> [f32; 3] {
        if self.positions.is_empty() {
            return self.center;
        }
        let n = self.positions.len() as f32;
        let mut c = [0.0f32; 3];
        for p in &self.positions {
            for i in 0..3 {
                c[i] += p[i];
            }
        }
        [c[0] / n, c[1] / n, c[2] / n]
    }

    pub fn readout(&self) -> String {
        match self.mode {
            TransformMode::Move => {
                let c = self.current_center();
                if let Some(axis) = self.axis {
                    format!("Move group {}={:.2}", axis.label(), c[axis.index()])
                } else {
                    format!("Move group X={:.2} Z={:.2}", c[0], c[2])
                }
            }
            TransformMode::Rotate => {
                let axis = self.axis.unwrap_or(TransformAxis::Y);
                format!("Rotate group {}={:.0}°", axis.label(), wrap_deg(self.rotate_dx))
            }
            TransformMode::Scale => format!("Scale group ×{:.2}", self.scale_factor),
        }
    }

    pub fn write_into(&self, scenario: &mut Scenario) -> Result<(), ScenarioError> {
        for (i, m) in self.original.iter().enumerate() {
            let idx = m.id as usize;
            match self.mode {
                TransformMode::Move => scenario.move_entity(idx, self.positions[i])?,
                TransformMode::Rotate => {
                    if idx >= scenario.entities.len() {
                        return Err(ScenarioError::new(
                            format!("entities[{idx}]"),
                            "index out of range",
                        ));
                    }
                    scenario.entities[idx].rotation = self.rotations[i];
                }
                TransformMode::Scale => {
                    scenario.set_entity_param(idx, "size", self.sizes[i])?;
                    scenario.move_entity(idx, self.positions[i])?;
                }
            }
        }
        Ok(())
    }

    pub fn cancel_restore(&self, scenario: &mut Scenario) {
        for m in &self.original {
            if let Some(ent) = scenario.entities.get_mut(m.id as usize) {
                ent.position = m.position;
                ent.rotation = m.rotation;
                if self.mode == TransformMode::Scale {
                    ent.params.insert("size".to_string(), m.size);
                }
            }
        }
    }
}

/// Duplicate a whole group: copies every member entity (kind, rotation,
/// velocity, params/size) at `offset`, clamped to the world box, and creates a
/// new group `new_name` containing the copies. Returns `(new_group_index,
/// new_entity_ids)`.
pub fn duplicate_group(
    scenario: &mut Scenario,
    group_index: usize,
    offset: [f32; 3],
    new_name: &str,
) -> Result<(usize, Vec<u32>), ScenarioError> {
    let members = scenario
        .groups()
        .get(group_index)
        .map(|g| g.entities.clone())
        .ok_or_else(|| {
            ScenarioError::new(
                format!("groups[{group_index}]"),
                "index out of range",
            )
        })?;
    let mut new_ids = Vec::with_capacity(members.len());
    for idx in members {
        let src = scenario.entities[idx].clone();
        let size = src
            .params
            .get("size")
            .copied()
            .or_else(|| {
                scenario
                    .effective_kinds()
                    .get(&src.kind)
                    .and_then(|k| k.params.get("size"))
                    .map(|p| p.default)
            })
            .unwrap_or(0.1);
        let pos = clamp_member_position(
            scenario,
            size,
            [
                src.position[0] + offset[0],
                src.position[1] + offset[1],
                src.position[2] + offset[2],
            ],
        );
        let new_idx = scenario.add_entity(src.kind.clone(), pos)?;
        let ent = &mut scenario.entities[new_idx];
        ent.rotation = src.rotation;
        ent.velocity = src.velocity;
        ent.params = src.params;
        new_ids.push(new_idx as u32);
    }
    let gi = scenario.add_group(new_name, new_ids.iter().map(|&id| id as usize).collect())?;
    Ok((gi, new_ids))
}

/// Delete a group and all its member entities. Entity removal keeps other
/// groups' entity indices consistent (engine-core `remove_entity`).
pub fn delete_group_and_members(
    scenario: &mut Scenario,
    group_index: usize,
) -> Result<Vec<u32>, ScenarioError> {
    let group = scenario.remove_group(group_index)?;
    let mut removed = Vec::new();
    let mut indices: Vec<usize> = group.entities;
    indices.sort_unstable();
    indices.dedup();
    for idx in indices.into_iter().rev() {
        if idx < scenario.entities.len() {
            scenario.remove_entity(idx)?;
            removed.push(idx as u32);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::EditorEntity;
    use engine_core::GroupDef;

    fn ent(id: u32, kind: &str, pos: [f32; 3], size: f32) -> EditorEntity {
        EditorEntity {
            id,
            kind: kind.to_owned(),
            position: pos,
            rotation: [0.0; 3],
            velocity: [0.0; 3],
            size,
            speed: 0.0,
            name: None,
            tags: Vec::new(),
            explicit: true,
        }
    }

    fn scenario_with_entities(n: usize, half_extent: f32) -> Scenario {
        let mut s = Scenario::default();
        s.half_extent = half_extent;
        for i in 0..n {
            s.add_entity("particle", [0.1 * i as f32, 0.0, 0.0]).unwrap();
        }
        s
    }

    #[test]
    fn outliner_tree_splits_groups_and_ungrouped_with_kind_labels() {
        let mut scenario = scenario_with_entities(4, 6.0);
        scenario.add_group("Group 1", vec![0, 2]).unwrap();
        scenario.add_group("Props", vec![1]).unwrap();
        let entities = vec![
            ent(0, "player", [0.0; 3], 0.12),
            ent(1, "crate", [1.0, -1.8, 0.5], 0.3),
            ent(2, "box_big", [-2.0, -1.6, 0.0], 0.45),
            ent(3, "crate", [2.0, -1.8, 1.0], 0.3),
        ];
        let tree = build_outliner_tree(&scenario, &entities);
        assert_eq!(tree.groups.len(), 2);
        assert_eq!(tree.groups[0].name, "Group 1");
        assert_eq!(tree.groups[0].members, vec![0, 2]);
        assert_eq!(tree.groups[1].name, "Props");
        assert_eq!(tree.groups[1].members, vec![1]);
        assert_eq!(tree.ungrouped, vec![3]);
        assert_eq!(entity_label(&entities[0]), "player #0");
        assert_eq!(entity_label(&entities[1]), "crate #1");
        assert_eq!(next_group_name(&scenario), "Group 2");
        scenario.add_group("Group 2", vec![3]).unwrap();
        assert_eq!(next_group_name(&scenario), "Group 3");
        // Groups only reference explicit entity indices in range.
        assert!(scenario.add_group("Bad", vec![9]).is_err());
        assert!(scenario.add_group("Group 1", vec![3]).is_err());
    }

    #[test]
    fn group_move_moves_all_members_clamped_and_cancel_restores() {
        let mut scenario = scenario_with_entities(2, 2.0);
        scenario.entities[0].position = [0.5, 0.0, 0.5];
        scenario.entities[1].position = [1.8, 0.0, 1.8];
        let members = vec![
            ent(0, "particle", [0.5, 0.0, 0.5], 0.2),
            ent(1, "particle", [1.8, 0.0, 1.8], 0.2),
        ];
        let mut s = GroupTransformSession::move_start(0, &members, [0.0; 3], 2.0);
        s.update_move([0.4, 0.0, 0.1]);
        assert!((s.positions[0][0] - 0.9).abs() < 1e-5);
        assert!((s.positions[0][2] - 0.6).abs() < 1e-5);
        // Second member clamps to ±(2.0 - 0.2) = ±1.8.
        assert!((s.positions[1][0] - 1.8).abs() < 1e-5);
        assert!((s.positions[1][2] - 1.8).abs() < 1e-5);
        // X axis constraint zeroes the other components.
        s.set_axis(Some(TransformAxis::X));
        assert!((s.positions[0][2] - 0.5).abs() < 1e-5);
        assert!(s.readout().starts_with("Move group X="));
        s.write_into(&mut scenario).unwrap();
        assert!(scenario.build().is_ok());
        assert!((scenario.entities[0].position[0] - 0.9).abs() < 1e-5);
        s.cancel_restore(&mut scenario);
        assert_eq!(scenario.entities[0].position, [0.5, 0.0, 0.5]);
        assert_eq!(scenario.entities[1].position, [1.8, 0.0, 1.8]);
    }

    #[test]
    fn group_rotate_around_center_and_axis_writes_valid_scenario() {
        let mut scenario = scenario_with_entities(2, 4.0);
        scenario.entities[0].position = [-1.0, 0.0, 0.0];
        scenario.entities[1].position = [1.0, 0.0, 0.0];
        let members = vec![
            ent(0, "particle", [-1.0, 0.0, 0.0], 0.1),
            ent(1, "particle", [1.0, 0.0, 0.0], 0.1),
        ];
        let mut s = GroupTransformSession::rotate_start(0, &members, 4.0);
        s.update_rotate(90.0);
        assert!(s.readout().contains("Rotate group Y=90"), "{}", s.readout());
        assert!((s.positions[0][2] - 1.0).abs() < 1e-4);
        assert!((s.positions[1][2] + 1.0).abs() < 1e-4);
        assert!((s.rotations[0][1] - 90.0).abs() < 1e-4);
        s.set_axis(Some(TransformAxis::Z));
        // Around Z: [-1,0,0] -> [0,-1,0], [1,0,0] -> [0,1,0].
        assert!((s.positions[0][1] + 1.0).abs() < 1e-4);
        assert!((s.positions[1][1] - 1.0).abs() < 1e-4);
        assert!((s.rotations[0][2] - 90.0).abs() < 1e-4);
        s.write_into(&mut scenario).unwrap();
        assert!(scenario.build().is_ok());
        assert_eq!(scenario.entities[0].rotation, [0.0, 0.0, 90.0]);
        s.cancel_restore(&mut scenario);
        assert_eq!(scenario.entities[0].position, [-1.0, 0.0, 0.0]);
        assert_eq!(scenario.entities[0].rotation, [0.0; 3]);
    }

    #[test]
    fn group_scale_clamps_sizes_and_scales_positions() {
        let mut scenario = scenario_with_entities(2, 4.0);
        scenario.entities[0].position = [-0.5, 0.0, 0.0];
        scenario.entities[1].position = [0.5, 0.0, 0.0];
        let members = vec![
            ent(0, "particle", [-0.5, 0.0, 0.0], 0.2),
            ent(1, "particle", [0.5, 0.0, 0.0], 0.2),
        ];
        let mut s = GroupTransformSession::scale_start(0, &members, vec![(0.05, 0.25); 2], 4.0);
        s.update_scale_factor(2.0);
        assert_eq!(s.sizes, vec![0.25, 0.25]);
        assert!((s.positions[0][0] + 1.0).abs() < 1e-5);
        assert!((s.positions[1][0] - 1.0).abs() < 1e-5);
        s.update_scale_factor(0.1);
        assert_eq!(s.sizes, vec![0.05, 0.05]);
        assert!((s.positions[0][0] + 0.05).abs() < 1e-5);
        s.write_into(&mut scenario).unwrap();
        assert!(scenario.build().is_ok());
        assert_eq!(scenario.entities[0].position[0], -0.05);
        s.cancel_restore(&mut scenario);
        assert!((scenario.entities[0].position[0] + 0.5).abs() < 1e-5);
    }

    #[test]
    fn group_copy_paste_data_carries_kind_rotation_params_and_forms_group() {
        let mut scenario = scenario_with_entities(2, 4.0);
        scenario.entities[0].rotation = [5.0, 45.0, -15.0];
        scenario.entities[0].params.insert("size".into(), 0.08);
        scenario.add_group("Src", vec![0, 1]).unwrap();
        let members: Vec<EditorEntity> = scenario
            .groups()[0]
            .entities
            .iter()
            .map(|&i| {
                let def = &scenario.entities[i];
                ent(
                    i as u32,
                    &def.kind,
                    def.position,
                    *def.params.get("size").unwrap_or(&0.1),
                )
            })
            .map(|mut e| {
                e.rotation = scenario.entities[e.id as usize].rotation;
                e
            })
            .collect();
        let copied: Vec<crate::transform::CopiedEntity> = members
            .iter()
            .map(|e| crate::transform::CopiedEntity::copy_from(e, &scenario))
            .collect();
        let mut ids = Vec::new();
        for c in &copied {
            let pos = clamp_member_position(&scenario, c.size, [c.position[0] + 0.5, c.position[1], c.position[2]]);
            ids.push(c.paste_into(&mut scenario, pos).unwrap() as usize);
        }
        let gi = scenario.add_group("Pasted", ids.clone()).unwrap();
        assert_eq!(scenario.groups()[gi].entities, ids);
        let pasted = &scenario.entities[ids[0]];
        assert_eq!(pasted.rotation, [5.0, 45.0, -15.0]);
        assert_eq!(pasted.params.get("size"), Some(&0.08));
        assert!(scenario.build().is_ok());
    }

    #[test]
    fn group_core_helpers_create_rename_ungroup_duplicate_delete_keep_valid() {
        let mut scenario = scenario_with_entities(4, 4.0);
        scenario.entities[0].rotation = [0.0, 30.0, 0.0];
        scenario.entities[0].params.insert("size".into(), 0.07);
        scenario.add_group("Group 1", vec![0, 1]).unwrap();
        scenario.add_group("Props", vec![2, 3]).unwrap();
        // Rename + duplicate (copies kind/rotation/params, offsets, new group).
        scenario.rename_group(0, "Heroes").unwrap();
        assert_eq!(scenario.groups()[0].name, "Heroes");
        let (new_gi, new_ids) =
            duplicate_group(&mut scenario, 0, [0.3, 0.0, 0.0], "Heroes copy").unwrap();
        assert_eq!(new_ids, vec![4, 5]);
        assert_eq!(scenario.groups()[new_gi].name, "Heroes copy");
        assert_eq!(scenario.groups()[new_gi].entities, vec![4, 5]);
        assert_eq!(scenario.entities[4].kind, scenario.entities[0].kind);
        assert_eq!(scenario.entities[4].rotation, [0.0, 30.0, 0.0]);
        assert_eq!(scenario.entities[4].params.get("size"), Some(&0.07));
        assert!((scenario.entities[4].position[0] - 0.3).abs() < 1e-5);
        assert!(scenario.build().is_ok());
        // Ungroup removes the group but keeps entities.
        let before_entities = scenario.entities.len();
        scenario.remove_group(1).unwrap();
        assert_eq!(scenario.entities.len(), before_entities);
        assert_eq!(scenario.groups().len(), 2);
        // Delete a group + its members keeps other groups' indices consistent.
        let removed = delete_group_and_members(&mut scenario, 0).unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(scenario.entities.len(), before_entities - 2);
        assert!(scenario.build().is_ok());
        let remaining = scenario.groups();
        assert_eq!(remaining.len(), 1);
        for g in remaining {
            for &m in &g.entities {
                assert!(m < scenario.entities.len());
            }
        }
        // GroupDef validation via core helper: overlapping membership rejected.
        let mut s2 = scenario_with_entities(2, 4.0);
        s2.groups.push(GroupDef {
            name: "A".into(),
            entities: vec![0],
        });
        assert!(s2.add_group("B", vec![0]).is_err());
    }
}
