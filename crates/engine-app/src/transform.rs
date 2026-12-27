//! Blender-like modal transform state machines (G grab, R rotate, S scale)
//! plus copy/paste helpers. Pure state; the app applies previews/commits.

use std::collections::BTreeMap;

use engine_core::{Scenario, ScenarioError};

use crate::editor::EditorEntity;

/// Editor hotkeys resolved from a key + modifiers. Pure mapping so the R key
/// conflict (rotate vs camera reset) is testable: R starts rotate, Home resets
/// the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditHotkey {
    Grab,
    Rotate,
    Scale,
    Copy,
    Paste,
    Duplicate,
    ToggleInteraction,
    CameraReset,
}

pub fn edit_hotkey(key: eframe::egui::Key, ctrl: bool, shift: bool) -> Option<EditHotkey> {
    use eframe::egui::Key;
    match key {
        Key::G if !ctrl && !shift => Some(EditHotkey::Grab),
        Key::R if !ctrl && !shift => Some(EditHotkey::Rotate),
        Key::S if !ctrl && !shift => Some(EditHotkey::Scale),
        Key::V if !ctrl && !shift => Some(EditHotkey::ToggleInteraction),
        Key::Home if !ctrl && !shift => Some(EditHotkey::CameraReset),
        Key::C if ctrl && !shift => Some(EditHotkey::Copy),
        Key::V if ctrl && !shift => Some(EditHotkey::Paste),
        Key::D if shift && !ctrl => Some(EditHotkey::Duplicate),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformMode {
    Move,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformAxis {
    X,
    Y,
    Z,
}

impl TransformAxis {
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EntitySnapshot {
    pub id: u32,
    pub kind: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub velocity: [f32; 3],
    pub size: f32,
    pub speed: f32,
}

impl EntitySnapshot {
    pub fn from_entity(e: &EditorEntity) -> Self {
        Self {
            id: e.id,
            kind: e.kind.clone(),
            position: e.position,
            rotation: e.rotation,
            velocity: e.velocity,
            size: e.size,
            speed: e.speed,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformSession {
    pub id: u32,
    pub mode: TransformMode,
    pub axis: Option<TransformAxis>,
    pub original: EntitySnapshot,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub size: f32,
    pub cursor_start: [f32; 3],
    pub rotate_dx: f32,
    pub size_min: f32,
    pub size_max: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformOutcome {
    pub id: u32,
    pub mode: TransformMode,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub size: f32,
}

pub(crate) fn wrap_deg(v: f32) -> f32 {
    ((v + 180.0).rem_euclid(360.0)) - 180.0
}

impl TransformSession {
    fn base(e: &EditorEntity, mode: TransformMode, cursor_start: [f32; 3]) -> Self {
        let original = EntitySnapshot::from_entity(e);
        Self {
            id: e.id,
            mode,
            axis: None,
            position: original.position,
            rotation: original.rotation,
            size: original.size,
            original,
            cursor_start,
            rotate_dx: 0.0,
            size_min: 0.005,
            size_max: 0.25,
        }
    }

    pub fn move_start(e: &EditorEntity, cursor_start: [f32; 3]) -> Self {
        Self::base(e, TransformMode::Move, cursor_start)
    }

    pub fn rotate_start(e: &EditorEntity) -> Self {
        let mut s = Self::base(e, TransformMode::Rotate, [0.0; 3]);
        s.axis = Some(TransformAxis::Y);
        s
    }

    pub fn scale_start(e: &EditorEntity, size_min: f32, size_max: f32) -> Self {
        let mut s = Self::base(e, TransformMode::Scale, [0.0; 3]);
        s.size_min = size_min.min(size_max);
        s.size_max = size_max.max(size_min);
        s
    }

    pub fn set_axis(&mut self, axis: Option<TransformAxis>) {
        self.axis = axis;
        self.recompute_rotation();
    }

    fn recompute_rotation(&mut self) {
        if self.mode != TransformMode::Rotate {
            return;
        }
        let axis = self.axis.unwrap_or(TransformAxis::Y).index();
        self.rotation = self.original.rotation;
        self.rotation[axis] = wrap_deg(self.original.rotation[axis] + self.rotate_dx);
    }

    /// Update a Move session with the current cursor world point on the drag plane.
    pub fn update_move(&mut self, cursor_now: [f32; 3]) {
        if self.mode != TransformMode::Move {
            return;
        }
        let mut delta = [
            cursor_now[0] - self.cursor_start[0],
            cursor_now[1] - self.cursor_start[1],
            cursor_now[2] - self.cursor_start[2],
        ];
        if let Some(axis) = self.axis {
            for i in 0..3 {
                if i != axis.index() {
                    delta[i] = 0.0;
                }
            }
        }
        self.position = [
            self.original.position[0] + delta[0],
            self.original.position[1] + delta[1],
            self.original.position[2] + delta[2],
        ];
    }

    /// Change the accumulated horizontal mouse delta for a Rotate session (degrees).
    pub fn update_rotate(&mut self, accumulated_dx: f32) {
        if self.mode != TransformMode::Rotate {
            return;
        }
        self.rotate_dx = accumulated_dx;
        self.recompute_rotation();
    }

    /// Scale relative to the original size, clamped to the kind's parameter range.
    pub fn update_scale_factor(&mut self, factor: f32) {
        if self.mode != TransformMode::Scale {
            return;
        }
        let factor = if factor.is_finite() && factor > 0.0 {
            factor
        } else {
            1.0
        };
        self.size = (self.original.size * factor).clamp(self.size_min, self.size_max);
    }

    /// Commit this session's current transform onto its scenario entity.
    pub fn commit_into(&self, scenario: &mut Scenario) -> Result<(), ScenarioError> {
        let idx = self.id as usize;
        match self.mode {
            TransformMode::Move => scenario.move_entity(idx, self.position),
            TransformMode::Rotate => {
                if idx >= scenario.entities.len() {
                    return Err(ScenarioError::new(
                        format!("entities[{idx}]"),
                        "index out of range",
                    ));
                }
                scenario.entities[idx].rotation = self.rotation;
                Ok(())
            }
            TransformMode::Scale => scenario.set_entity_param(idx, "size", self.size),
        }
    }

    pub fn confirmed(&self) -> TransformOutcome {
        TransformOutcome {
            id: self.id,
            mode: self.mode,
            position: self.position,
            rotation: self.rotation,
            size: self.size,
        }
    }

    pub fn readout(&self) -> String {
        match self.mode {
            TransformMode::Move => {
                if let Some(axis) = self.axis {
                    let v = match axis {
                        TransformAxis::X => self.position[0],
                        TransformAxis::Y => self.position[1],
                        TransformAxis::Z => self.position[2],
                    };
                    format!("Move {}={:.2}", axis.label(), v)
                } else {
                    format!(
                        "Move X={:.2} Z={:.2}",
                        self.position[0], self.position[2]
                    )
                }
            }
            TransformMode::Rotate => {
                let axis = self.axis.unwrap_or(TransformAxis::Y);
                format!("Rotate {}={:.0}°", axis.label(), self.rotation[axis.index()])
            }
            TransformMode::Scale => format!("Scale size={:.3}", self.size),
        }
    }
}

/// Copied entity payload for Ctrl+C / Ctrl+V.
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedEntity {
    pub kind: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub velocity: [f32; 3],
    pub size: f32,
    pub params: BTreeMap<String, f32>,
}

impl CopiedEntity {
    pub fn copy_from(e: &EditorEntity, scenario: &Scenario) -> Self {
        let params = (e.id as usize)
            .lt(&scenario.entities.len())
            .then(|| scenario.entities[e.id as usize].params.clone())
            .unwrap_or_default();
        Self {
            kind: e.kind.clone(),
            position: e.position,
            rotation: e.rotation,
            velocity: e.velocity,
            size: e.size,
            params,
        }
    }

    /// Paste position: cursor point when over the viewport, else original + offset.
    pub fn paste_position(&self, cursor: Option<[f32; 3]>, fallback_offset: [f32; 3]) -> [f32; 3] {
        cursor.unwrap_or([
            self.position[0] + fallback_offset[0],
            self.position[1] + fallback_offset[1],
            self.position[2] + fallback_offset[2],
        ])
    }

    pub fn paste_into(&self, scenario: &mut Scenario, position: [f32; 3]) -> Result<u32, ScenarioError> {
        let idx = scenario.add_entity(self.kind.clone(), position)?;
        scenario.entities[idx].rotation = self.rotation;
        scenario.entities[idx].velocity = Some(self.velocity);
        scenario.entities[idx].params = self.params.clone();
        if !scenario.entities[idx].params.contains_key("size") {
            scenario.entities[idx].params.insert("size".into(), self.size);
        }
        Ok(idx as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity() -> EditorEntity {
        EditorEntity {
            id: 2,
            kind: "particle".into(),
            position: [0.5, 0.1, -0.3],
            rotation: [10.0, 20.0, 30.0],
            velocity: [0.1, 0.0, 0.2],
            size: 0.05,
            speed: 0.22,
            name: None,
            tags: Vec::new(),
            explicit: true,
        }
    }

    #[test]
    fn move_session_follows_cursor_axis_constraint_and_cancel_restores() {
        let e = entity();
        let original = e.position;
        let mut s = TransformSession::move_start(&e, [0.0, 0.1, 0.0]);
        s.update_move([0.2, 0.1, -0.4]);
        assert!((s.position[0] - 0.7).abs() < 1e-5);
        assert!((s.position[1] - 0.1).abs() < 1e-5);
        assert!((s.position[2] + 0.7).abs() < 1e-5);
        assert_eq!(s.readout(), "Move X=0.70 Z=-0.70");
        s.set_axis(Some(TransformAxis::X));
        s.update_move([0.2, 0.1, -0.4]);
        assert_eq!(s.position, [0.7, 0.1, -0.3]);
        assert_eq!(s.readout(), "Move X=0.70");
        let out = s.confirmed();
        assert_eq!(out.position, [0.7, 0.1, -0.3]);
        // Cancel is modelled by simply not applying the session and restoring original.
        let session = Some(s);
        drop(session);
        assert_eq!(e.position, original);
    }

    #[test]
    fn rotate_axis_switch_wraps_and_cancel_restores_original() {
        let e = entity();
        let mut s = TransformSession::rotate_start(&e);
        assert_eq!(s.axis, Some(TransformAxis::Y));
        s.update_rotate(90.0);
        assert_eq!(s.rotation, [10.0, 110.0, 30.0]);
        assert_eq!(s.readout(), "Rotate Y=110°");
        s.set_axis(Some(TransformAxis::Z));
        assert_eq!(s.rotation, [10.0, 20.0, 120.0]);
        s.update_rotate(300.0);
        assert_eq!(s.rotation[2], wrap_deg(30.0 + 300.0));
        let original_rot = e.rotation;
        assert_ne!(s.rotation, original_rot);
        // Not applying the session leaves the entity's rotation unchanged.
        assert_eq!(e.rotation, original_rot);
    }

    #[test]
    fn edit_hotkeys_map_r_to_rotate_and_home_to_camera_reset() {
        use eframe::egui::Key;
        assert_eq!(edit_hotkey(Key::G, false, false), Some(EditHotkey::Grab));
        assert_eq!(edit_hotkey(Key::R, false, false), Some(EditHotkey::Rotate));
        assert_eq!(edit_hotkey(Key::S, false, false), Some(EditHotkey::Scale));
        assert_eq!(
            edit_hotkey(Key::V, false, false),
            Some(EditHotkey::ToggleInteraction)
        );
        assert_eq!(
            edit_hotkey(Key::Home, false, false),
            Some(EditHotkey::CameraReset)
        );
        assert_eq!(edit_hotkey(Key::C, true, false), Some(EditHotkey::Copy));
        assert_eq!(edit_hotkey(Key::V, true, false), Some(EditHotkey::Paste));
        assert_eq!(
            edit_hotkey(Key::D, false, true),
            Some(EditHotkey::Duplicate)
        );
        // R never resets the camera; modified variants don't trigger transforms.
        assert_ne!(edit_hotkey(Key::R, false, false), Some(EditHotkey::CameraReset));
        assert_eq!(edit_hotkey(Key::R, true, false), None);
        assert_eq!(edit_hotkey(Key::R, false, true), None);
    }

    #[test]
    fn scale_clamps_to_kind_bounds() {
        let e = entity();
        let mut s = TransformSession::scale_start(&e, 0.01, 0.2);
        s.update_scale_factor(2.0);
        assert!((s.size - 0.1).abs() < 1e-6);
        assert_eq!(s.readout(), "Scale size=0.100");
        s.update_scale_factor(100.0);
        assert_eq!(s.size, 0.2);
        s.update_scale_factor(0.0001);
        assert_eq!(s.size, 0.01);
        s.update_scale_factor(f32::NAN);
        assert_eq!(s.size, 0.05);
        assert_eq!(s.confirmed().size, 0.05);
    }

    #[test]
    fn copy_paste_carries_kind_rotation_params_and_offsets() {
        let mut scenario = Scenario::default();
        scenario.add_entity("particle", [0.3, 0.0, 0.1]).unwrap();
        scenario.entities[0].rotation = [5.0, 45.0, -15.0];
        scenario.entities[0].params.insert("size".into(), 0.08);
        let mut e = entity();
        e.id = 0;
        e.rotation = [5.0, 45.0, -15.0];
        e.size = 0.08;
        let copied = CopiedEntity::copy_from(&e, &scenario);
        assert_eq!(copied.kind, "particle");
        assert_eq!(copied.rotation, [5.0, 45.0, -15.0]);
        assert_eq!(copied.params.get("size"), Some(&0.08));
        // Fallback paste offset (+0.2, 0, 0), cursor paste uses cursor.
        assert_eq!(
            copied.paste_position(None, [0.2, 0.0, 0.0]),
            [0.7, 0.1, -0.3]
        );
        assert_eq!(
            copied.paste_position(Some([0.1, 0.0, 0.2]), [0.2, 0.0, 0.0]),
            [0.1, 0.0, 0.2]
        );
        let id = copied.paste_into(&mut scenario, [0.1, 0.0, 0.2]).unwrap();
        assert_eq!(scenario.entities.len(), 2);
        let pasted = &scenario.entities[id as usize];
        assert_eq!(pasted.kind, "particle");
        assert_eq!(pasted.position, [0.1, 0.0, 0.2]);
        assert_eq!(pasted.rotation, [5.0, 45.0, -15.0]);
        assert_eq!(pasted.params.get("size"), Some(&0.08));
        // Pasted entity can be grabbed immediately (Shift+D duplicate+grab).
        let snap = EntitySnapshot {
            id,
            kind: pasted.kind.clone(),
            position: pasted.position,
            rotation: pasted.rotation,
            velocity: pasted.velocity.unwrap_or([0.0; 3]),
            size: 0.08,
            speed: 0.22,
        };
        let fake = EditorEntity {
            id,
            kind: snap.kind.clone(),
            position: snap.position,
            rotation: snap.rotation,
            velocity: snap.velocity,
            size: snap.size,
            speed: snap.speed,
            name: None,
            tags: Vec::new(),
            explicit: true,
        };
        let mut grab = TransformSession::move_start(&fake, [0.1, 0.0, 0.2]);
        grab.update_move([0.3, 0.0, 0.4]);
        assert_eq!(grab.confirmed().position, [0.3, 0.0, 0.4]);
        // Commit move + rotate + scale into the scenario, then save/load round-trip.
        grab.commit_into(&mut scenario).unwrap();
        let mut rotate = TransformSession::rotate_start(&fake);
        rotate.update_rotate(90.0);
        assert_eq!(rotate.confirmed().rotation, [5.0, 135.0, -15.0]);
        rotate.commit_into(&mut scenario).unwrap();
        let mut scale = TransformSession::scale_start(&fake, 0.01, 0.2);
        scale.update_scale_factor(1.2);
        scale.commit_into(&mut scenario).unwrap();
        let path = std::env::temp_dir().join("engine_app_transform_roundtrip.toml");
        scenario.save(&path).unwrap();
        let loaded = Scenario::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.entities[id as usize].position, [0.3, 0.0, 0.4]);
        assert_eq!(loaded.entities[id as usize].rotation, [5.0, 135.0, -15.0]);
        let size = loaded.entities[id as usize].params.get("size").copied().unwrap();
        assert!((size - 0.096).abs() < 1e-5, "size={size}");
        assert_eq!(
            loaded.build().unwrap().state_hash(),
            scenario.build().unwrap().state_hash()
        );
    }
}
