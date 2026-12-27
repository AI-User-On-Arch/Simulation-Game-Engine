//! Panel layout sizes for Scene Editor and Data mode.

pub const OUTLINER_DEFAULT: f32 = 220.0;
pub const OUTLINER_MIN: f32 = 180.0;
pub const OUTLINER_MAX: f32 = 460.0;

pub const CONTROLS_DEFAULT: f32 = 360.0;
pub const CONTROLS_MIN: f32 = 260.0;
pub const CONTROLS_MAX: f32 = 520.0;

pub const BOTTOM_DEFAULT: f32 = 150.0;
pub const BOTTOM_MIN: f32 = 90.0;
pub const BOTTOM_MAX: f32 = 300.0;

pub const DATA_LIBRARY_DEFAULT: f32 = 260.0;
pub const DATA_LIBRARY_MIN: f32 = 180.0;
pub const DATA_LIBRARY_MAX: f32 = 460.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutSizes {
    pub outliner_w: f32,
    pub controls_w: f32,
    pub bottom_h: f32,
    pub data_library_w: f32,
}

impl Default for LayoutSizes {
    fn default() -> Self {
        Self {
            outliner_w: OUTLINER_DEFAULT,
            controls_w: CONTROLS_DEFAULT,
            bottom_h: BOTTOM_DEFAULT,
            data_library_w: DATA_LIBRARY_DEFAULT,
        }
    }
}

impl LayoutSizes {
    /// Reset every panel size to its locked default.
    pub fn reset_to_defaults(&mut self) {
        *self = Self::default();
    }

    /// Clamp all sizes into their allowed ranges.
    pub fn clamped(&self) -> Self {
        Self {
            outliner_w: self.outliner_w.clamp(OUTLINER_MIN, OUTLINER_MAX),
            controls_w: self.controls_w.clamp(CONTROLS_MIN, CONTROLS_MAX),
            bottom_h: self.bottom_h.clamp(BOTTOM_MIN, BOTTOM_MAX),
            data_library_w: self.data_library_w.clamp(DATA_LIBRARY_MIN, DATA_LIBRARY_MAX),
        }
    }

    pub fn set_outliner_w(&mut self, width: f32) {
        self.outliner_w = width.clamp(OUTLINER_MIN, OUTLINER_MAX);
    }

    pub fn set_controls_w(&mut self, width: f32) {
        self.controls_w = width.clamp(CONTROLS_MIN, CONTROLS_MAX);
    }

    pub fn set_bottom_h(&mut self, height: f32) {
        self.bottom_h = height.clamp(BOTTOM_MIN, BOTTOM_MAX);
    }

    pub fn set_data_library_w(&mut self, width: f32) {
        self.data_library_w = width.clamp(DATA_LIBRARY_MIN, DATA_LIBRARY_MAX);
    }
}

impl RightSection {
    /// Right-panel accordion order. `GAME` appears only in Game sub-mode;
    /// `NotInDevelopment` stays the last (bottom) section.
    #[allow(dead_code)]
    pub fn order(game_mode: bool) -> Vec<RightSection> {
        let mut sections = vec![
            RightSection::View,
            RightSection::Camera,
            RightSection::Simulation,
            RightSection::Scenario,
        ];
        if game_mode {
            sections.push(RightSection::Game);
        }
        sections.push(RightSection::Settings);
        sections.extend([
            RightSection::Selection,
            RightSection::State,
            RightSection::Renderer,
            RightSection::NotInDevelopment,
        ]);
        sections
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightSection {
    View,
    Camera,
    Snapping,
    Simulation,
    Scenario,
    Settings,
    Game,
    Selection,
    State,
    Renderer,
    NotInDevelopment,
}

/// Which right-panel accordion sections are expanded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RightSections {
    pub view: bool,
    pub camera: bool,
    pub snapping: bool,
    pub simulation: bool,
    pub scenario: bool,
    pub settings: bool,
    pub game: bool,
    pub selection: bool,
    pub state: bool,
    pub renderer: bool,
    pub not_in_development: bool,
}

impl Default for RightSections {
    fn default() -> Self {
        Self {
            view: true,
            camera: false,
            snapping: true,
            simulation: true,
            scenario: true,
            settings: false,
            game: true,
            selection: true,
            state: false,
            renderer: false,
            not_in_development: false,
        }
    }
}

impl RightSections {
    pub fn reset_to_defaults(&mut self) {
        *self = Self::default();
    }

    #[allow(dead_code)]
    pub fn is_open(&self, section: RightSection) -> bool {
        match section {
            RightSection::View => self.view,
            RightSection::Camera => self.camera,
            RightSection::Snapping => self.snapping,
            RightSection::Simulation => self.simulation,
            RightSection::Scenario => self.scenario,
            RightSection::Settings => self.settings,
            RightSection::Game => self.game,
            RightSection::Selection => self.selection,
            RightSection::State => self.state,
            RightSection::Renderer => self.renderer,
            RightSection::NotInDevelopment => self.not_in_development,
        }
    }

    #[allow(dead_code)]
    pub fn toggle(&mut self, section: RightSection) {
        match section {
            RightSection::View => self.view = !self.view,
            RightSection::Camera => self.camera = !self.camera,
            RightSection::Snapping => self.snapping = !self.snapping,
            RightSection::Simulation => self.simulation = !self.simulation,
            RightSection::Scenario => self.scenario = !self.scenario,
            RightSection::Settings => self.settings = !self.settings,
            RightSection::Game => self.game = !self.game,
            RightSection::Selection => self.selection = !self.selection,
            RightSection::State => self.state = !self.state,
            RightSection::Renderer => self.renderer = !self.renderer,
            RightSection::NotInDevelopment => {
                self.not_in_development = !self.not_in_development
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_locked_layout() {
        let layout = LayoutSizes::default();
        assert_eq!(layout.outliner_w, 220.0);
        assert_eq!(layout.controls_w, 360.0);
        assert_eq!(layout.bottom_h, 150.0);
        assert_eq!(layout.data_library_w, 260.0);
        assert_eq!(layout, layout.clamped());
    }

    #[test]
    fn setters_clamp_to_ranges() {
        let mut layout = LayoutSizes::default();
        layout.set_outliner_w(10.0);
        layout.set_controls_w(9_999.0);
        layout.set_bottom_h(1.0);
        layout.set_data_library_w(10_000.0);
        assert_eq!(layout.outliner_w, OUTLINER_MIN);
        assert_eq!(layout.controls_w, CONTROLS_MAX);
        assert_eq!(layout.bottom_h, BOTTOM_MIN);
        assert_eq!(layout.data_library_w, DATA_LIBRARY_MAX);
        layout.set_outliner_w(300.0);
        layout.set_controls_w(400.0);
        layout.set_bottom_h(220.0);
        layout.set_data_library_w(300.0);
        assert_eq!(layout.outliner_w, 300.0);
        assert_eq!(layout.controls_w, 400.0);
        assert_eq!(layout.bottom_h, 220.0);
        assert_eq!(layout.data_library_w, 300.0);
    }

    #[test]
    fn reset_restores_defaults_after_changes_and_out_of_range_values() {
        let mut layout = LayoutSizes {
            outliner_w: 999.0,
            controls_w: 1.0,
            bottom_h: 5000.0,
            data_library_w: -20.0,
        };
        let clamped = layout.clamped();
        assert_eq!(clamped.outliner_w, OUTLINER_MAX);
        assert_eq!(clamped.controls_w, CONTROLS_MIN);
        assert_eq!(clamped.bottom_h, BOTTOM_MAX);
        assert_eq!(clamped.data_library_w, DATA_LIBRARY_MIN);
        layout.reset_to_defaults();
        assert_eq!(layout, LayoutSizes::default());
    }

    #[test]
    fn right_sections_defaults_toggle_and_reset() {
        let defaults = RightSections::default();
        for section in [
            RightSection::View,
            RightSection::Simulation,
            RightSection::Scenario,
            RightSection::Game,
            RightSection::Selection,
        ] {
            assert!(defaults.is_open(section), "{section:?} should default open");
        }
        for section in [
            RightSection::Camera,
            RightSection::Settings,
            RightSection::State,
            RightSection::Renderer,
            RightSection::NotInDevelopment,
        ] {
            assert!(!defaults.is_open(section), "{section:?} should default closed");
        }
        let mut sections = defaults;
        sections.toggle(RightSection::Camera);
        assert!(sections.is_open(RightSection::Camera));
        sections.toggle(RightSection::Simulation);
        assert!(!sections.is_open(RightSection::Simulation));
        sections.reset_to_defaults();
        assert_eq!(sections, defaults);
        assert!(sections.is_open(RightSection::Simulation));
        assert!(!sections.is_open(RightSection::Camera));
    }

    #[test]
    fn right_section_order_keeps_parked_last_and_game_after_scenario() {
        let sim = RightSection::order(false);
        assert!(!sim.contains(&RightSection::Game));
        assert_eq!(sim.last(), Some(&RightSection::NotInDevelopment));
        let game = RightSection::order(true);
        let pos = |s| game.iter().position(|&x| x == s).unwrap();
        assert!(pos(RightSection::Game) > pos(RightSection::Scenario));
        assert!(pos(RightSection::Game) < pos(RightSection::Settings));
        assert!(pos(RightSection::Game) < pos(RightSection::Selection));
        assert_eq!(game.last(), Some(&RightSection::NotInDevelopment));
    }

    #[test]
    fn reset_right_panel_restores_default_width_and_sections() {
        let mut layout = LayoutSizes::default();
        let mut sections = RightSections::default();
        layout.set_controls_w(480.0);
        sections.toggle(RightSection::Camera);
        sections.toggle(RightSection::Scenario);
        // Right-panel reset: default width + default collapse states.
        layout.set_controls_w(CONTROLS_DEFAULT);
        sections.reset_to_defaults();
        assert_eq!(layout, LayoutSizes::default());
        assert_eq!(sections, RightSections::default());
    }
#[test]
    fn left_panel_custom_handle_drag_persists_and_resets_both_modes() {
        use eframe::egui;
        assert_eq!(OUTLINER_DEFAULT, 220.0);
        assert_eq!(DATA_LIBRARY_DEFAULT, 260.0);
        assert!(OUTLINER_MIN >= 180.0 && OUTLINER_MAX <= 460.0);
        assert!(DATA_LIBRARY_MIN >= 180.0 && DATA_LIBRARY_MAX <= 460.0);
        // Resize handles are neutral at rest AND hover/drag (no highlight).
        assert_eq!(crate::left_resize_handle_color(true), crate::BORDER);
        assert_eq!(crate::left_resize_handle_color(false), crate::BORDER);
        assert_ne!(crate::left_resize_handle_color(true), crate::YELLOW);
        // Simulated raw-input drag on the custom foreground handle for the
        // Scene Editor OBJECTS panel and the Data left nav panel.
        for (id, start, min, max) in [
            ("probe_scene_left", OUTLINER_DEFAULT, OUTLINER_MIN, OUTLINER_MAX),
            ("probe_data_left", DATA_LIBRARY_DEFAULT, DATA_LIBRARY_MIN, DATA_LIBRARY_MAX),
        ] {
            let ctx = egui::Context::default();
            let mut width = start;
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let mut widths = Vec::new();
            for frame in 0..12 {
                let target_x = width + 120.0;
                match frame {
                    2 => raw.events.push(egui::Event::PointerMoved(egui::pos2(width, 300.0))),
                    3 => raw.events.push(egui::Event::PointerButton { pos: egui::pos2(width, 300.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }),
                    4 => raw.events.push(egui::Event::PointerMoved(egui::pos2(target_x, 300.0))),
                    5 => raw.events.push(egui::Event::PointerButton { pos: egui::pos2(target_x, 300.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }),
                    _ => {}
                }
                let cell = std::cell::Cell::new(width);
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    let r = egui::Panel::left(id)
                        .resizable(false)
                        .exact_size(width)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| { ui.label("objects"); });
                        });
                    let _ = egui::CentralPanel::default().show(ui, |ui| { ui.label("center"); });
                    if let Some(w) = crate::left_resize_handle(ui.ctx(), r.response.rect, width, min, max) {
                        cell.set(w.clamp(min, max));
                    }
                });
                out.textures_delta.clear();
                width = cell.get();
                widths.push(width);
            }
            // Dragged +120 px and persisted after release; bounded by max.
            assert!(widths[4] > start + 60.0, "{id}: drag widen {widths:?}");
            let after_release = widths[7];
            assert!((widths[11] - after_release).abs() < 0.1, "{id}: persists {widths:?}");
            assert!(after_release <= max && after_release >= min);
            // Reset restores default.
            let mut layout = LayoutSizes::default();
            layout.set_outliner_w(after_release);
            layout.set_data_library_w(after_release);
            layout.reset_to_defaults();
            let defaults = LayoutSizes::default();
            assert_eq!(layout.outliner_w, defaults.outliner_w);
            assert_eq!(layout.data_library_w, defaults.data_library_w);
        }
    }
    #[test]
    fn resize_handles_paint_no_hover_colour_and_egui_resize_line_stays_neutral() {
        use eframe::egui;
        use egui::Color32;
        fn paints(shape: &egui::epaint::Shape, color: Color32) -> bool {
            use egui::epaint::Shape;
            match shape {
                Shape::Vec(v) => v.iter().any(|s| paints(s, color)),
                Shape::Circle(c) => c.fill == color || c.stroke.color == color,
                Shape::LineSegment { stroke, .. } => stroke.color == color,
                Shape::Rect(r) => r.fill == color || r.stroke.color == color,
                _ => false,
            }
        }
        // PanelNeutralStyle: hover/active/idle separator strokes all become the
        // neutral BORDER line; content restore brings the normal TEXT back.
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let original_hover = ui.style().visuals.widgets.hovered.fg_stroke.color;
            let saved = crate::PanelNeutralStyle::neutralise(ui);
            {
                let w = &ui.style().visuals.widgets;
                assert_eq!(w.hovered.fg_stroke.color, crate::BORDER);
                assert_eq!(w.active.fg_stroke.color, crate::BORDER);
                assert_eq!(w.noninteractive.bg_stroke.color, crate::BORDER);
                assert_ne!(w.hovered.fg_stroke.color, crate::YELLOW);
            }
            let hover_line = ui.resize_line_stroke(
                egui::Id::new("probe_resize"),
                egui::HighlightState::Hovered,
                egui::Stroke::new(1.0, crate::BORDER),
            );
            assert_eq!(hover_line.color, crate::BORDER, "hover separator stays neutral");
            let drag_line = ui.resize_line_stroke(
                egui::Id::new("probe_resize"),
                egui::HighlightState::Active,
                egui::Stroke::NONE,
            );
            assert_eq!(drag_line.color, crate::BORDER, "drag separator stays neutral");
            let inner = ui.scope(|ui| {
                saved.restore(ui);
                ui.style().visuals.widgets.hovered.fg_stroke.color
            });
            assert_eq!(inner.inner, original_hover, "panel content keeps normal hover text");
            saved.restore(ui);
            assert_eq!(ui.style().visuals.widgets.hovered.fg_stroke.color, original_hover);
        });
        out.textures_delta.clear();

        // Left custom handle: hover + press + drag frames paint NO yellow, and
        // the neutral 1 px BORDER line is the same at rest and while interacting.
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let width = 220.0f32;
        let mut saw_border_after_fade = false;
        for frame in 0..=14 {
            match frame {
                4 => raw.events.push(egui::Event::PointerMoved(egui::pos2(width, 300.0))),
                6 => raw.events.push(egui::Event::PointerButton {
                    pos: egui::pos2(width, 300.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }),
                8 => raw.events.push(egui::Event::PointerMoved(egui::pos2(width + 60.0, 300.0))),
                10 => raw.events.push(egui::Event::PointerButton {
                    pos: egui::pos2(width + 60.0, 300.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }),
                _ => {}
            }
            let cell = std::cell::Cell::new(width);
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let r = egui::Panel::left("probe_neutral_handle")
                    .resizable(false)
                    .exact_size(width)
                    .show(ui, |ui| {
                        ui.label("objects");
                    });
                let _ = egui::CentralPanel::default().show(ui, |ui| {
                    ui.label("center");
                });
                if let Some(w) = crate::left_resize_handle(ui.ctx(), r.response.rect, width, 180.0, 460.0) {
                    cell.set(w);
                }
            });
            out.textures_delta.clear();
            let yellow = out
                .shapes
                .iter()
                .any(|cs| paints(&cs.shape, crate::YELLOW));
            assert!(!yellow, "frame {frame}: handle painted a yellow highlight");
            // After the Area fade-in completes, the handle line is the plain
            // neutral BORDER colour (never a hover/drag highlight colour).
            if frame == 14 && out.shapes.iter().any(|cs| paints(&cs.shape, crate::BORDER)) {
                saw_border_after_fade = true;
            }
        }
        assert!(saw_border_after_fade, "neutral handle line present at rest/hover");
        // Dragging still resizes: width changed on the drag frame.
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let mut width_now = 220.0f32;
        for frame in 0..=9 {
            match frame {
                2 => raw.events.push(egui::Event::PointerMoved(egui::pos2(width_now, 300.0))),
                3 => raw.events.push(egui::Event::PointerButton {
                    pos: egui::pos2(width_now, 300.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }),
                4 => raw.events.push(egui::Event::PointerMoved(egui::pos2(width_now + 60.0, 300.0))),
                5 => raw.events.push(egui::Event::PointerButton {
                    pos: egui::pos2(width_now + 60.0, 300.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }),
                _ => {}
            }
            let cell = std::cell::Cell::new(width_now);
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let r = egui::Panel::left("probe_neutral_handle_resize")
                    .resizable(false)
                    .exact_size(width_now)
                    .show(ui, |ui| {
                        ui.label("objects");
                    });
                let _ = egui::CentralPanel::default().show(ui, |ui| {
                    ui.label("center");
                });
                if let Some(w) = crate::left_resize_handle(ui.ctx(), r.response.rect, width_now, 180.0, 460.0) {
                    cell.set(w);
                }
            });
            out.textures_delta.clear();
            width_now = cell.get();
        }
        assert!(width_now > 220.0 + 50.0, "handle still resizes without highlight: {width_now}");
    }

}
