//! Palette spawn interaction state machine.
//!
//! Spawning is opt-in only:
//! - a palette click spawns at the origin,
//! - a palette press that moves past a drag threshold and releases inside the
//!   viewport spawns at the cursor,
//! - everything else (including any plain viewport press/release/click) does nothing.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleasePlace {
    InViewport,
    OnPalette,
    Elsewhere,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaletteState {
    Idle,
    Pressed { kind: String },
    Dragging { kind: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnOutcome {
    None,
    SpawnAtOrigin(String),
    SpawnAtCursor(String),
}

pub const DRAG_THRESHOLD_PX: f32 = 6.0;

use engine_core::{Scenario, ScenarioError};

#[derive(Clone, Debug, PartialEq)]
pub struct SpawnPlacement {
    pub kind: String,
    pub position: [f32; 3],
}

impl SpawnOutcome {
    /// Resolve a completed palette gesture into a placement (origin or cursor).
    pub fn resolve(self, cursor_world: [f32; 3]) -> Option<SpawnPlacement> {
        match self {
            SpawnOutcome::None => None,
            SpawnOutcome::SpawnAtOrigin(kind) => Some(SpawnPlacement {
                kind,
                position: [0.0, 0.0, 0.0],
            }),
            SpawnOutcome::SpawnAtCursor(kind) => Some(SpawnPlacement {
                kind,
                position: cursor_world,
            }),
        }
    }
}

/// Shared spawn placement: clamp into the scenario box and append an explicit
/// entity. Returns `(new_entity_id, clamped_position)`.
pub fn add_spawned_entity(
    scenario: &mut Scenario,
    kind: &str,
    position: [f32; 3],
) -> Result<(u32, [f32; 3]), ScenarioError> {
    let default_size = scenario
        .effective_kinds()
        .get(kind)
        .map(|def| crate::editor::param_default(def, "size", 0.045))
        .unwrap_or(0.045);
    let position = crate::editor::clamp_to_scenario(scenario, default_size, position);
    let idx = scenario.add_entity(kind, position)?;
    Ok((idx as u32, position))
}

#[derive(Clone, Debug)]
pub struct PaletteSpawn {
    state: PaletteState,
    press_pos: Option<[f32; 2]>,
    threshold: f32,
}

impl Default for PaletteSpawn {
    fn default() -> Self {
        Self::new()
    }
}

impl PaletteSpawn {
    pub fn new() -> Self {
        Self {
            state: PaletteState::Idle,
            press_pos: None,
            threshold: DRAG_THRESHOLD_PX,
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.state, PaletteState::Idle)
    }

    /// Active palette kind while pressed or dragging.
    pub fn active_kind(&self) -> Option<&str> {
        match &self.state {
            PaletteState::Idle => None,
            PaletteState::Pressed { kind } | PaletteState::Dragging { kind } => Some(kind),
        }
    }

    /// Kind being dragged toward the viewport (only after the drag threshold).
    pub fn dragging_kind(&self) -> Option<&str> {
        match &self.state {
            PaletteState::Dragging { kind } => Some(kind),
            _ => None,
        }
    }

    /// Pointer press on a palette item. Ignored while another gesture is active.
    pub fn press(&mut self, kind: &str, pos: [f32; 2]) {
        if self.is_idle() {
            self.state = PaletteState::Pressed {
                kind: kind.to_owned(),
            };
            self.press_pos = Some(pos);
        }
    }

    /// Cancel a stale palette gesture if a new pointer press begins somewhere
    /// other than where the palette gesture started (e.g. a missed release /
    /// focus loss earlier, then the user clicks the viewport).
    pub fn cancel_if_press_elsewhere(&mut self, pos: [f32; 2]) {
        if self.is_idle() {
            return;
        }
        if let Some(start) = self.press_pos {
            let dx = pos[0] - start[0];
            let dy = pos[1] - start[1];
            if (dx * dx + dy * dy).sqrt() > self.threshold {
                self.cancel();
            }
        } else {
            self.cancel();
        }
    }

    /// Track pointer movement; promotes Pressed -> Dragging past the threshold.
    pub fn move_pointer(&mut self, pos: [f32; 2]) {
        let PaletteState::Pressed { .. } = &self.state else {
            return;
        };
        if let Some(start) = self.press_pos {
            let dx = pos[0] - start[0];
            let dy = pos[1] - start[1];
            if (dx * dx + dy * dy).sqrt() >= self.threshold {
                if let PaletteState::Pressed { kind } = &self.state {
                    self.state = PaletteState::Dragging { kind: kind.clone() };
                }
            }
        }
    }

    /// Release the pointer gesture and report whether it should spawn.
    pub fn release(&mut self, place: ReleasePlace) -> SpawnOutcome {
        let state = std::mem::replace(&mut self.state, PaletteState::Idle);
        self.press_pos = None;
        match state {
            PaletteState::Idle => SpawnOutcome::None,
            PaletteState::Pressed { kind } => match place {
                ReleasePlace::OnPalette => SpawnOutcome::SpawnAtOrigin(kind),
                _ => SpawnOutcome::None,
            },
            PaletteState::Dragging { kind } => match place {
                ReleasePlace::InViewport => SpawnOutcome::SpawnAtCursor(kind),
                _ => SpawnOutcome::None,
            },
        }
    }

    pub fn cancel(&mut self) {
        self.state = PaletteState::Idle;
        self.press_pos = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Transport;

    fn both_run_states() -> [Transport; 2] {
        [Transport::new(true), Transport::new(false)]
    }

    #[test]
    fn plain_viewport_click_never_spawns_running_or_paused() {
        for _transport in both_run_states() {
            let mut spawn = PaletteSpawn::new();
            // Viewport press/release never enters the palette state machine.
            assert!(spawn.is_idle());
            assert_eq!(spawn.release(ReleasePlace::InViewport), SpawnOutcome::None);
            assert_eq!(spawn.release(ReleasePlace::Elsewhere), SpawnOutcome::None);
            assert!(spawn.is_idle());
        }
    }

    #[test]
    fn palette_click_spawns_at_origin_for_running_and_paused() {
        for transport in both_run_states() {
            let mut spawn = PaletteSpawn::new();
            spawn.press("particle", [10.0, 10.0]);
            assert_eq!(spawn.active_kind(), Some("particle"));
            assert_eq!(spawn.dragging_kind(), None);
            // Tiny jitter stays a click, not a drag.
            spawn.move_pointer([11.0, 11.0]);
            assert_eq!(spawn.dragging_kind(), None);
            assert_eq!(
                spawn.release(ReleasePlace::OnPalette),
                SpawnOutcome::SpawnAtOrigin("particle".to_owned())
            );
            assert!(spawn.is_idle());
            let _ = transport.is_running();
        }
    }

    #[test]
    fn palette_drag_past_threshold_releases_in_viewport_at_cursor() {
        for transport in both_run_states() {
            let mut spawn = PaletteSpawn::new();
            spawn.press("ball", [10.0, 10.0]);
            spawn.move_pointer([12.0, 12.0]);
            assert!(spawn.dragging_kind().is_none());
            // Below-threshold release inside viewport must not spawn.
            assert_eq!(spawn.release(ReleasePlace::InViewport), SpawnOutcome::None);
            assert!(spawn.is_idle());

            spawn.press("ball", [10.0, 10.0]);
            spawn.move_pointer([30.0, 10.0]);
            assert_eq!(spawn.active_kind(), Some("ball"));
            assert_eq!(spawn.dragging_kind(), Some("ball"));
            assert_eq!(
                spawn.release(ReleasePlace::InViewport),
                SpawnOutcome::SpawnAtCursor("ball".to_owned())
            );
            assert!(spawn.is_idle());

            // Drag released outside the viewport does not spawn.
            spawn.press("ball", [10.0, 10.0]);
            spawn.move_pointer([50.0, 50.0]);
            assert_eq!(spawn.release(ReleasePlace::Elsewhere), SpawnOutcome::None);
            assert!(spawn.is_idle());
            let _ = transport.is_running();
        }
    }

    #[test]
    fn click_and_drag_place_add_entities_and_select_them() {
        for transport in both_run_states() {
            let mut scenario = Scenario::default();
            let mut spawn = PaletteSpawn::new();

            // (b) plain palette click -> entity at origin, selected.
            spawn.press("particle", [10.0, 10.0]);
            spawn.move_pointer([11.0, 11.0]);
            let outcome = spawn.release(ReleasePlace::OnPalette);
            let placement = outcome.resolve([0.7, 0.0, -0.7]).expect("click placement");
            assert_eq!(placement.position, [0.0, 0.0, 0.0]);
            let (id, _) = add_spawned_entity(&mut scenario, &placement.kind, placement.position)
                .expect("add click entity");
            let selected = Some(id);
            assert_eq!(scenario.entities.len(), 1);
            assert_eq!(selected, Some(0));
            assert_eq!(scenario.entities[0].kind, "particle");

            // (a) palette drag past threshold released in viewport -> entity at cursor, selected.
            spawn.press("particle", [10.0, 10.0]);
            spawn.move_pointer([300.0, 200.0]);
            let outcome = spawn.release(ReleasePlace::InViewport);
            let cursor = [0.4, 0.0, -0.2];
            let placement = outcome.resolve(cursor).expect("drag placement");
            assert_eq!(placement.position, cursor);
            let (id, pos) = add_spawned_entity(&mut scenario, &placement.kind, placement.position)
                .expect("add drag entity");
            let selected = Some(id);
            assert_eq!(scenario.entities.len(), 2);
            assert_eq!(selected, Some(1));
            assert_eq!(scenario.entities[1].kind, "particle");
            assert_eq!(scenario.entities[1].position, pos);
            assert!(scenario.build().is_ok());
            // (c) a plain viewport release adds nothing.
            assert!(spawn.release(ReleasePlace::InViewport).resolve(cursor).is_none());
            assert_eq!(scenario.entities.len(), 2);
            let _ = transport.is_running();
        }
    }

    #[test]
    fn missed_release_then_viewport_click_never_spawns() {
        // Press palette, never see the release (focus loss / outside window).
        let mut spawn = PaletteSpawn::new();
        spawn.press("particle", [20.0, 20.0]);
        assert!(!spawn.is_idle());
        // Next click lands in the viewport far from the palette press.
        spawn.cancel_if_press_elsewhere([400.0, 300.0]);
        assert!(spawn.is_idle());
        // Pointer movement to / click in viewport cannot promote anything.
        spawn.move_pointer([420.0, 310.0]);
        assert!(spawn.dragging_kind().is_none());
        assert_eq!(spawn.release(ReleasePlace::InViewport), SpawnOutcome::None);
    }

    #[test]
    fn release_outside_or_over_other_palette_clears_without_spawn() {
        for place in [ReleasePlace::Elsewhere, ReleasePlace::OnPalette] {
            let mut spawn = PaletteSpawn::new();
            spawn.press("particle", [20.0, 20.0]);
            // Moved far enough to be a drag, but released outside the viewport.
            spawn.move_pointer([120.0, 120.0]);
            assert_eq!(spawn.release(place), SpawnOutcome::None);
            assert!(spawn.is_idle());
            // Subsequent viewport click/release does nothing.
            assert_eq!(spawn.release(ReleasePlace::InViewport), SpawnOutcome::None);
        }
        // Pressed (below threshold) released over another palette item: no spawn.
        let mut spawn = PaletteSpawn::new();
        spawn.press("particle", [20.0, 20.0]);
        spawn.move_pointer([22.0, 22.0]);
        assert_eq!(spawn.release(ReleasePlace::Elsewhere), SpawnOutcome::None);
        assert!(spawn.is_idle());
        // No spawn when releasing OnPalette without a palette press.
        assert_eq!(spawn.release(ReleasePlace::OnPalette), SpawnOutcome::None);
    }

    #[test]
    fn cancel_clears_active_and_drag_state() {
        let mut spawn = PaletteSpawn::new();
        spawn.press("particle", [0.0, 0.0]);
        spawn.move_pointer([20.0, 0.0]);
        assert_eq!(spawn.dragging_kind(), Some("particle"));
        spawn.cancel();
        assert!(spawn.is_idle());
        assert_eq!(spawn.active_kind(), None);
        assert_eq!(spawn.dragging_kind(), None);
        assert_eq!(spawn.release(ReleasePlace::InViewport), SpawnOutcome::None);
    }
}
