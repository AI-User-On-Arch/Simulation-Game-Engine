//! Scene Editor pointer interaction mode (Edit vs View).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionMode {
    /// Edit: viewport clicks select, dragging entities moves them, palette drags spawn.
    Edit,
    /// View: viewport pointer is camera-only; clicks never select/deselect, no entity drag.
    View,
}

impl Default for InteractionMode {
    /// Scene Editor user-facing default: Edit (selection/drag/marquee work
    /// immediately on open). View remains available from the top bar.
    fn default() -> Self {
        Self::Edit
    }
}

impl InteractionMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Edit => Self::View,
            Self::View => Self::Edit,
        }
    }

    #[allow(dead_code)]
    pub fn allows_selection(self) -> bool {
        self == Self::Edit
    }

    #[allow(dead_code)]
    pub fn allows_entity_drag(self) -> bool {
        self == Self::Edit
    }

    #[allow(dead_code)]
    pub fn allows_viewport_spawn(self) -> bool {
        self == Self::Edit
    }
}

/// Result of a primary-button click in the viewport.
/// `View` keeps the current selection unchanged (even on empty space).
pub fn click_selection(
    mode: InteractionMode,
    hit_entity: Option<u32>,
    current_selected: Option<u32>,
) -> Option<u32> {
    match mode {
        InteractionMode::Edit => hit_entity,
        InteractionMode::View => current_selected,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragStartAction {
    /// Begin moving this explicit entity.
    DragEntity(u32),
    /// Camera orbit/pan takes the drag (empty background or View mode).
    Camera,
    /// Drag started on a read-only entity: block camera, no entity move.
    BlockCamera,
}

/// Decide what a viewport primary-drag start does.
pub fn drag_start_action(
    mode: InteractionMode,
    hit: Option<(u32, bool)>,
) -> DragStartAction {
    match mode {
        InteractionMode::View => DragStartAction::Camera,
        InteractionMode::Edit => match hit {
            None => DragStartAction::Camera,
            Some((_, true)) => DragStartAction::DragEntity(hit.unwrap().0),
            Some(_) => DragStartAction::BlockCamera,
        },
    }
}

/// Mouse button that can drive a Scene Editor viewport camera drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragButton {
    Primary,
    Secondary,
    Middle,
}

/// Camera drag routed from a viewport mouse drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraDrag {
    Orbit,
    Pan,
    /// Left-button drag (handled as entity drag/selection or legacy
    /// drag_mode camera drag for empty 3D background).
    None,
}

/// Scene Editor camera mouse mapping (3D and 2D viewports):
/// - left-drag pans (in Edit mode a drag starting on an entity moves it first),
/// - right-drag (RMB) orbits (2D schematic pans, its view-navigation gesture),
/// - Shift+right-drag and middle-drag also pan.
/// The separate `--play` window keeps its existing left-drag orbit.
pub fn camera_drag_action(button: DragButton, shift: bool) -> CameraDrag {
    match button {
        DragButton::Secondary if shift => CameraDrag::Pan,
        DragButton::Secondary => CameraDrag::Orbit,
        DragButton::Middle => CameraDrag::Pan,
        DragButton::Primary => CameraDrag::Pan,
    }
}

/// Apply a routed camera drag to the Scene Editor camera in 3D or 2D.
/// Returns true when the camera moved. Left/RMB/middle pan in 2D; RMB
/// orbits in 3D; wheel zoom is separate.
pub fn apply_camera_drag(
    camera: &mut engine_render::Camera,
    view: engine_render::ViewMode,
    action: CameraDrag,
    delta: [f32; 2],
    viewport_height: f32,
) -> bool {
    use engine_render::ViewMode;
    match action {
        CameraDrag::Orbit => match view {
            ViewMode::View3D => {
                camera.orbit(delta);
                true
            }
            ViewMode::View2D => {
                camera.pan_2d(delta, viewport_height);
                true
            }
        },
        CameraDrag::Pan => match view {
            ViewMode::View3D => {
                camera.pan(delta, viewport_height);
                true
            }
            ViewMode::View2D => {
                camera.pan_2d(delta, viewport_height);
                true
            }
        },
        CameraDrag::None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_mouse_mapping_left_pans_right_orbits_shift_right_and_middle_pan() {
        use CameraDrag::*;
        use DragButton::*;
        assert_eq!(camera_drag_action(Primary, false), Pan);
        assert_eq!(camera_drag_action(Primary, true), Pan);
        assert_eq!(camera_drag_action(Secondary, false), Orbit);
        assert_eq!(camera_drag_action(Secondary, true), Pan);
        assert_eq!(camera_drag_action(Middle, false), Pan);
        assert_eq!(camera_drag_action(Middle, true), Pan);
    }

    #[test]
    fn left_drag_pans_in_both_view_modes_and_both_viewports_but_moves_entity_in_edit() {
        use engine_render::{Camera, ViewMode};
        // View mode: left-drag anywhere (even over an entity) is camera pan.
        for hit in [None, Some((7, true)), Some((7, false))] {
            assert_eq!(drag_start_action(InteractionMode::View, hit), DragStartAction::Camera);
        }
        // Edit mode: empty background = camera pan; explicit entity = move it;
        // read-only entity blocks the camera without moving.
        assert_eq!(drag_start_action(InteractionMode::Edit, None), DragStartAction::Camera);
        assert_eq!(
            drag_start_action(InteractionMode::Edit, Some((7, true))),
            DragStartAction::DragEntity(7)
        );
        assert_eq!(
            drag_start_action(InteractionMode::Edit, Some((7, false))),
            DragStartAction::BlockCamera
        );
        // Left-drag pan deltas for 3D and 2D viewports.
        let action = camera_drag_action(DragButton::Primary, false);
        assert_eq!(action, CameraDrag::Pan);
        for view in [ViewMode::View3D, ViewMode::View2D] {
            let mut cam = Camera::default();
            let target_before = cam.target;
            let pan2_before = cam.pan_2d;
            let yaw_before = cam.yaw;
            assert!(apply_camera_drag(&mut cam, view, action, [40.0, 20.0], 600.0));
            match view {
                ViewMode::View3D => {
                    assert_ne!(cam.target, target_before, "3D left-drag pans target");
                    assert_eq!(cam.yaw, yaw_before, "left-drag pan does not orbit");
                }
                ViewMode::View2D => {
                    assert_ne!(cam.pan_2d, pan2_before, "2D left-drag pans view");
                    assert!(cam.pan_2d[0] < pan2_before[0], "drag right pans view left");
                    assert!(cam.pan_2d[1] < pan2_before[1], "drag down pans XZ view toward -Z");
                }
            }
        }
        // RMB orbits in 3D (yaw changes, target fixed) and pans in 2D.
        let mut cam = Camera::default();
        let target_before = cam.target;
        assert!(apply_camera_drag(
            &mut cam,
            ViewMode::View3D,
            camera_drag_action(DragButton::Secondary, false),
            [30.0, 10.0],
            600.0
        ));
        assert_ne!(cam.yaw, 0.65);
        assert_eq!(cam.target, target_before);
        let mut cam2 = Camera::default();
        let pan2_before = cam2.pan_2d;
        assert!(apply_camera_drag(
            &mut cam2,
            ViewMode::View2D,
            camera_drag_action(DragButton::Secondary, false),
            [30.0, 10.0],
            600.0
        ));
        assert_ne!(cam2.pan_2d, pan2_before);
        // Middle and Shift+RMB pan in 3D too.
        for (btn, shift) in [(DragButton::Middle, false), (DragButton::Secondary, true)] {
            let mut cam = Camera::default();
            let target_before = cam.target;
            assert!(apply_camera_drag(
                &mut cam,
                ViewMode::View3D,
                camera_drag_action(btn, shift),
                [20.0, 0.0],
                600.0
            ));
            assert_ne!(cam.target, target_before);
        }
    }

    #[test]
    fn default_is_edit_and_toggle_switches_edit_and_view() {
        let mut mode = InteractionMode::default();
        assert_eq!(mode, InteractionMode::Edit, "Scene Editor opens in Edit");
        assert!(mode.allows_selection());
        assert!(mode.allows_entity_drag());
        assert!(mode.allows_viewport_spawn());
        mode = mode.toggle();
        assert_eq!(mode, InteractionMode::View);
        assert!(!mode.allows_selection());
        assert!(!mode.allows_entity_drag());
        assert!(!mode.allows_viewport_spawn());
        mode = mode.toggle();
        assert_eq!(mode, InteractionMode::Edit);
    }

    #[test]
    fn view_mode_pointer_press_and_drag_never_select_or_move() {
        // Click over an entity: selection unchanged.
        assert_eq!(
            click_selection(InteractionMode::View, Some(7), Some(3)),
            Some(3)
        );
        // Click empty space: selection not cleared.
        assert_eq!(
            click_selection(InteractionMode::View, None, Some(3)),
            Some(3)
        );
        assert_eq!(click_selection(InteractionMode::View, None, None), None);
        // Drag over an entity: camera orbit/pan, not entity drag.
        assert_eq!(
            drag_start_action(InteractionMode::View, Some((7, true))),
            DragStartAction::Camera
        );
        assert_eq!(
            drag_start_action(InteractionMode::View, Some((7, false))),
            DragStartAction::Camera
        );
        assert_eq!(
            drag_start_action(InteractionMode::View, None),
            DragStartAction::Camera
        );
    }

    #[test]
    fn edit_mode_keeps_selection_drag_and_background_camera() {
        assert_eq!(
            click_selection(InteractionMode::Edit, Some(7), Some(3)),
            Some(7)
        );
        assert_eq!(click_selection(InteractionMode::Edit, None, Some(3)), None);
        assert_eq!(
            drag_start_action(InteractionMode::Edit, Some((7, true))),
            DragStartAction::DragEntity(7)
        );
        assert_eq!(
            drag_start_action(InteractionMode::Edit, Some((7, false))),
            DragStartAction::BlockCamera
        );
        assert_eq!(
            drag_start_action(InteractionMode::Edit, None),
            DragStartAction::Camera
        );
    }
}
