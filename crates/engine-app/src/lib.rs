//! `engine-app`: windowed application shell (eframe/winit + egui + wgpu).
//!
//! Owns the platform loop, input, time stepping, and the debug UI. The core is
//! headless and knows nothing about this crate; rendering happens through
//! `engine-render`'s small interface.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use egui::Color32;
use egui::RichText;
use engine_core::scenario::{Axis, MAX_ENTITIES, MAX_SPAWN_COUNT};
use engine_core::{
    Distribution, ParamRange, Region, Scenario, SimConfig, Simulation, SpawnRule,
};
use engine_render::{
    AssetLibrary, Camera, Instance, PartInstance, PickTarget, SceneFrame, Shape, ViewMode,
    build_character_instances_state, build_prop_instances, build_prop_instances_arc,
    build_prop_instances_box_fit, build_prop_instances_fitted, build_prop_instances_ramp,
    horizontal_speed, run_animation_time,
};

pub mod auto_inputs;
pub mod input_fifo;
pub(crate) mod analysis;
mod data_ui;
mod editor;
mod game_mode;
mod groups;
mod interaction;
mod layout;
mod objects;
mod palette;
mod perf;
mod play;
mod snap;
mod play_window;
mod scene;
#[allow(dead_code)]
mod style;
mod spawn;
mod stairs;
mod transform;
mod transport;
use transform::{CopiedEntity, EditHotkey, TransformAxis, TransformMode, TransformSession};
use game_mode::{
    control_binding_rows, editor_panels_visible, effective_interaction, game_section_present,
    load_game_runtime, GameRuntime,
};
pub use game_mode::{applies_game_input, game_input_from_egui, ScenePlayMode};
pub use game_mode::{format_game_config_lines, game_hud_line, load_game_config};
pub use scene::{
    DEFAULT_GAME_SCENARIO_PATH, DEFAULT_SIMULATION_SCENARIO_PATH, default_scenario_path,
    load_initial_scene,
};

/// Choose the Scene Editor sub-mode for an explicit scenario open:
/// - `--game` always opens Game;
/// - an explicit path with a matching `<stem>.game.toml` sidecar next to it
///   opens in Game automatically (so sidecar config/HUD behave like the game);
/// - explicit paths without a sidecar (and the plain default app) stay in
///   Simulation.
pub fn resolve_open_play(explicit: Option<&str>, start_game: bool) -> ScenePlayMode {
    if start_game {
        return ScenePlayMode::Game;
    }
    if let Some(path) = explicit {
        let resolved = scene::resolve_scenario_path(path);
        if game_mode::game_sidecar_path(&resolved).is_file() {
            return ScenePlayMode::Game;
        }
    }
    ScenePlayMode::Simulation
}
use scene::{HistoryEntry, SceneShelf, SceneSlot};
pub use play::{
    RunAction, editor_run_action, normalize_exe_path, play_command, play_window_args,
    resolve_current_play_exe, resolve_play_exe, resolve_play_scenario,
    top_bar_transport_labels,
};
pub use auto_inputs::{AutoInput, AutoInputScript};
pub use input_fifo::{FifoCommand, InputFifo};
pub use play_window::{
    PLAY_WINDOW_TITLE, auto_held_keys, run_play_window, run_play_window_with_auto_inputs,
    run_play_window_with_controls, run_play_window_with_inputs,
};
use play::{GAME_TOP_BAR_LABELS, PLAY_TEMP_DIR};
/// Child stdout/stderr log path (appended on each play-window launch).
pub const PLAY_CHILD_LOG: &str = "/tmp/opencode/play-child.log";
/// Maximum undo snapshots kept per SceneSlot scene.
const UNDO_LIMIT: usize = 64;
use interaction::{
    apply_camera_drag, camera_drag_action, click_selection, drag_start_action, CameraDrag,
    DragButton, DragStartAction, InteractionMode,
};
use snap::{entity_snap_box, snap_angle_deg, snap_move, SnapBox, SnapConfig};
use objects::{
    apply_filters, apply_location_pick, available_tags, browser_entities, bucket_member_ids,
    cancel_location_pick, clear_location_pick, container_rows, entity_label_named,
    filter_outliner_ids, list_scroll_max_height, palette_scroll_max_height, pick_distance,
    rows_with_scope, BucketScope, ContainerRow, EntityMetaMap, ObjectSort,
    ObjectState, TypeFilters, CONFIGS_TITLE, DEFAULT_PICK_RADIUS, OBJECTS_TITLE,
    TYPE_BROWSER_RESULT_SEPARATOR,
};
use palette::{PaletteCatalog, PaletteEntry};
use perf::{PerfTracker, RollingStats};
use layout::{
    BOTTOM_MAX, BOTTOM_MIN, CONTROLS_DEFAULT, CONTROLS_MAX, CONTROLS_MIN, DATA_LIBRARY_MAX,
    DATA_LIBRARY_MIN, LayoutSizes, OUTLINER_MAX, OUTLINER_MIN, RightSections,
};
use groups::{
    build_outliner_tree, delete_group_and_members, duplicate_group, entity_label,
    next_group_name, GroupTransformSession,
};
use spawn::{PaletteSpawn, ReleasePlace};
use transform::edit_hotkey;
pub use data_ui::{
    DataTab, DataWorkspace, SplitChoice, assign_splits, auto_split_choice,
    build_and_save_dataset, default_export_path, parse_tags, resolve_data_dir,
};
pub use editor::{EditLog, EditorEntity, EntityEdit, PaletteKind};
pub use transport::{Transport, TransportState};
use transport::{
    arrow_step_action, reset_sim, ArrowStepAction, StepArrow, StepHistory, TransportButton,
};
use editor::{
    add_spawn_rule, axis_label, box_region_from_parts, clamp_to_scenario, compose_entities,
    default_spawn_rule, describe_edit, duplicate_spawn_rule, kind_behaviors, palette_kinds,
    param_default, plane_on_axis, plane_region, region_parts, remove_spawn_rule,
};

// Design tokens: Look B — dark warm.
pub(crate) const BG: Color32 = Color32::from_rgb(0x14, 0x11, 0x0E);
pub(crate) const PANEL: Color32 = Color32::from_rgb(0x1F, 0x1B, 0x17);
pub(crate) const RAISED: Color32 = Color32::from_rgb(0x29, 0x24, 0x1E);
pub(crate) const BORDER: Color32 = Color32::from_rgb(0x3A, 0x33, 0x2B);
pub(crate) const TEXT: Color32 = Color32::from_rgb(0xF3, 0xEE, 0xE7);
pub(crate) const MUTED: Color32 = Color32::from_rgb(0xA8, 0x9F, 0x93);
pub(crate) const YELLOW: Color32 = Color32::from_rgb(0xFF, 0xC2, 0x33);
/// Dark warm ink for text on yellow-filled (selected / accent) widgets.
pub(crate) const INK: Color32 = Color32::from_rgb(0x1C, 0x1A, 0x17);
pub(crate) const PURPLE: Color32 = Color32::from_rgb(0x92, 0x70, 0xD0);
pub(crate) const PURPLE_SOFT: Color32 = Color32::from_rgb(0xC7, 0xA8, 0xFA);
pub(crate) const AXIS_X: Color32 = Color32::from_rgb(0xEF, 0x5B, 0x5B);

/// Startup configuration for the windowed app (view mode, preselection, pause).
#[derive(Clone, Debug)]
pub struct StartupOptions {
    pub start_mode: ViewMode,
    /// Preselect this particle id at startup (e.g. for screenshots / demos).
    pub select: Option<u32>,
    pub paused: bool,
    /// Data root containing `runs/` and `datasets/` (default: current dir).
    pub data_dir: PathBuf,
    /// Start in the Data workspace instead of the Scene Editor.
    pub start_data: bool,
    /// Start the Scene Editor with all panels hidden (fullscreen viewport).
    pub start_fullscreen: bool,
    /// Start in Scene Editor Game sub-mode (`--game`).
    pub start_game: bool,
    /// Log a rolling performance summary line to stderr every ~2 s.
    pub perf_log: bool,
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            start_mode: ViewMode::View3D,
            select: None,
            // The simulation starts stopped; use Run / Space / Step to advance.
            paused: true,
            data_dir: PathBuf::from("."),
            start_data: false,
            start_fullscreen: false,
            start_game: false,
            perf_log: false,
        }
    }
}

/// Top-level workspace mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMode {
    SceneEditor,
    Data,
}

/// Tabs in the Scene Editor bottom information strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BottomTab {
    Simulation,
    Data,
    Perf,
    Status,
}

impl BottomTab {
    /// The four bottom-strip tabs in order (parked tools live in the side
    /// panels' `Not in development yet` sections, not here).
    pub const ALL: [(BottomTab, &'static str); 4] = [
        (BottomTab::Simulation, "Simulation"),
        (BottomTab::Data, "Data"),
        (BottomTab::Perf, "Performance"),
        (BottomTab::Status, "Status/Log"),
    ];
}

/// Pending viewport press (selection click vs drag threshold).
#[derive(Clone, Copy, Debug)]
struct ViewportPress {
    start: egui::Pos2,
    shift: bool,
    hit: Option<(u32, bool)>,
    /// Press started on this selection move-gizmo axis handle.
    gizmo: Option<TransformAxis>,
    started: bool,
}

const VIEWPORT_DRAG_THRESHOLD_PX: f32 = 5.0;

/// Active Shift+left-drag marquee selection rectangle (screen space).
#[derive(Clone, Copy, Debug)]
struct Marquee {
    start: egui::Pos2,
    current: egui::Pos2,
}

/// Slab ray-AABB intersection; returns nearest non-negative entry distance.
fn ray_aabb(origin: [f32; 3], dir: [f32; 3], center: [f32; 3], half: [f32; 3]) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = f32::INFINITY;
    for i in 0..3 {
        let lo = center[i] - half[i];
        let hi = center[i] + half[i];
        if dir[i].abs() < 1.0e-7 {
            if origin[i] < lo || origin[i] > hi {
                return None;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (lo - origin[i]) * inv;
            let mut t2 = (hi - origin[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some(tmin)
}

/// Focus the editor camera on a world position at its current distance/zoom:
/// 3D moves the orbit target (yaw/pitch/distance kept); 2D pan centres XZ.
fn focus_camera_on_location(camera: &mut Camera, view: ViewMode, position: [f32; 3]) {
    match view {
        ViewMode::View3D => camera.target = position,
        ViewMode::View2D => camera.pan_2d = [position[0], position[2]],
    }
}

/// Binding rule: plain left-drag starting on empty viewport background in
/// Edit mode starts a 2D space/marquee selection in both 3D/2D and both
/// Simulation/Game slots. View mode left-drag still pans; dragging an entity
/// in Edit mode still moves it.
fn marquee_drag_start(interaction: InteractionMode, hit: Option<(u32, bool)>) -> bool {
    interaction == InteractionMode::Edit && hit.is_none()
}

/// What the unsaved-changes guard is protecting.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingGuard {
    SwitchScene(ScenePlayMode),
    CloseWindow,
}

/// Right CONFIGS tab: current mode's global config vs the selected object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RightTab {
    Mode,
    Object,
}

/// Two-tab labels for the right CONFIGS panel: the mode tab is named after
/// the active Scene Editor sub-mode; `Object` is always present.
fn right_tab_labels(play: ScenePlayMode) -> [&'static str; 2] {
    match play {
        ScenePlayMode::Simulation => ["Simulation", "Object"],
        ScenePlayMode::Game => ["Game", "Object"],
    }
}

/// Mode-tab global sections (GAME only present in the Game sub-mode).
const MODE_TAB_SECTIONS: &[&str] = &[
    "VIEW",
    "CAMERA",
    "SNAPPING",
    "SIMULATION",
    "SCENARIO",
    "GAME",
    "SCENARIO SETTINGS",
    "STATE",
    "RENDERER",
    "Not in development yet",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GuardChoice {
    Save,
    Discard,
    Cancel,
}

/// Active left-drag on a selection move-gizmo axis handle (axis-locked move).
#[derive(Clone, Debug)]
struct GizmoDrag {
    axis: TransformAxis,
    /// Axis parameter under the cursor at press time.
    t_start: f32,
    /// Selection center at press time (fixed reference for axis projection).
    center: [f32; 3],
    /// Original positions of every selected/group member (explicit ids).
    original: Vec<(u32, [f32; 3])>,
    /// Group/multi-selection snapping uses the combined member AABB.
    group_snap: bool,
    undo_base: Option<HistoryEntry>,
}

/// Active primary-button drag on an entity in the viewport.
#[derive(Clone, Copy, Debug)]
struct EntityDrag {
    id: u32,
    /// Horizontal drag plane height in 3D (kept at the entity's start height).
    plane_y: f32,
    /// Offset from the cursor's world point to the entity origin at press time.
    grab_offset: [f32; 3],
}

/// Selected-entity highlight tint: bright warm cream, distinct from the speed ramp.
const SELECTED_COLOR: [f32; 4] = [1.0, 0.95, 0.72, 1.0];
/// Highlight silhouette bump: the selected entity renders at its exact
/// shape/rotation/position with a slight uniform scale so it reads as selected
/// without the old 1.8x near-white copy hiding the entity.
const HIGHLIGHT_SCALE: f32 = 1.06;

/// Launch the windowed application from a legacy `SimConfig` (converted to a
/// single uniform spawn rule scenario).
pub fn run(config: SimConfig) -> eframe::Result {
    run_with_options(config, StartupOptions::default())
}

/// Launch the windowed application from a legacy `SimConfig`, starting in the given view mode.
pub fn run_with_start_mode(config: SimConfig, start_mode: ViewMode) -> eframe::Result {
    run_with_options(
        config,
        StartupOptions {
            start_mode,
            ..Default::default()
        },
    )
}

/// Launch the windowed application with full startup options (legacy `SimConfig` entry point).
pub fn run_with_options(config: SimConfig, startup: StartupOptions) -> eframe::Result {
    let scenario = scenario_from_config(&config);
    run_scenario(scenario, None, startup)
}

/// Launch the windowed application backed by a scenario; `save_path` is where
/// Save (button / Ctrl+S) writes the edited scenario TOML.
pub fn run_scenario(
    scenario: Scenario,
    save_path: Option<PathBuf>,
    startup: StartupOptions,
) -> eframe::Result {
    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: engine_render::wgpu_configuration(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([880.0, 560.0])
            .with_title("Graphical_Simulation — scene editor"),
        ..Default::default()
    };
    eframe::run_native(
        "Graphical_Simulation",
        native_options,
        Box::new(move |cc| Ok(Box::new(SimulationApp::new(cc, scenario, save_path, startup)))),
    )
}

/// Convert a legacy `SimConfig` into an equivalent scenario (uniform box spawn).
pub fn scenario_from_config(config: &SimConfig) -> Scenario {
    let count = config.particle_count.clamp(1, MAX_ENTITIES);
    let half_extent = 1.0;
    let inner = 0.6 * half_extent;
    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert("size".to_string(), ParamRange::Range { min: 0.03, max: 0.06 });
    overrides.insert("speed".to_string(), ParamRange::Range { min: 0.25, max: 0.95 });
    let mut scenario = Scenario::default();
    scenario.seed = config.seed;
    scenario.fixed_dt = config.fixed_dt;
    scenario.half_extent = half_extent;
    scenario.spawn_rules.push(SpawnRule {
        kind: "particle".to_string(),
        count,
        region: Region::Box {
            min: [-inner, -inner, -inner],
            max: [inner, inner, inner],
        },
        distribution: Distribution::Uniform,
        overrides,
    });
    scenario
}

struct SimulationApp {
    mode: AppMode,
    interaction_mode: InteractionMode,
    scene_play: ScenePlayMode,
    game_runtime: GameRuntime,
    /// Scene Editor viewport-only mode (panels hidden).
    fullscreen: bool,
    bottom_tab: BottomTab,
    layout: LayoutSizes,
    right_sections: RightSections,
    data: DataWorkspace,
    /// Authoritative editor data: the edited scenario (saved to `save_path`).
    scenario: Scenario,
    /// Scenario as loaded / last saved (for Revert edits).
    baseline: Scenario,
    save_path: Option<PathBuf>,
    /// Save As inline popup state (path text field + open flag).
    save_as_open: bool,
    save_as_path: String,
    /// Unsaved-changes guard: pending action awaiting Save/Discard/Cancel.
    pending_guard: Option<PendingGuard>,
    /// Right CONFIGS tab (mode config vs selected object).
    right_tab: RightTab,
    /// Active Screen-space marquee selection (Shift+left-drag, Edit mode).
    marquee: Option<Marquee>,
    /// Pending viewport primary press (arm drag only past threshold).
    viewport_press: Option<ViewportPress>,
    /// Active viewport move-gizmo axis drag.
    gizmo_drag: Option<GizmoDrag>,
    /// Floating Debug window open state (Scene Editor).
    debug_open: bool,
    /// Latched swing directions for open doors (visual continuity).
    door_swing: DoorSwingMemory,
    /// True once the close guard let a window close through.
    allow_close: bool,
    /// Status line text + whether it is an error (shown in the panel).
    status: String,
    status_error: bool,
    sim: Simulation,
    transport: Transport,
    speed: f32,
    steps_last_frame: u32,
    perf: PerfTracker,
    perf_pending_sim_ms: f32,
    perf_pending_steps: u32,
    last_frame_start: Option<Instant>,
    perf_log: bool,
    last_perf_log: Instant,
    fps: f32,
    view_mode: ViewMode,
    camera: Camera,
    selected: Option<u32>,
    /// Spawn rule highlighted in the outliner (index into scenario.spawn_rules).
    viewport_hovered: bool,
    viewport_rect: Option<egui::Rect>,
    left_not_in_development_open: bool,
    /// Editable game sidecar config (`sidecar_path`, draft) shown in the GAME
    /// right-panel section; `None` when no sidecar exists.
    game_config: Option<(PathBuf, engine_game::GameConfig)>,
    game_config_dirty: bool,
    game_config_error: Option<String>,
    /// Editor GAME section controls-list toggle.
    controls_open: bool,
    /// Left OBJECTS type browser: selected bucket (scope, kind) + filters.
    selected_bucket: Option<(BucketScope, String)>,
    bucket_filters: TypeFilters,
    /// Type-browser spatial pick mode: next viewport click sets pick_point.
    location_pick_mode: bool,
    /// Left OBJECTS asset library search + collapsed categories.
    palette_query: String,
    /// Left OBJECTS list search query (shown when > 4 rows).
    outliner_query: String,
    /// Metadata text buffers for the selected entity inspector.
    sel_meta_for: Option<u32>,
    sel_name_edit: String,
    sel_tags_edit: String,
    /// Stashed scene state for the sub-mode that is not active.
    scene_shelf: SceneShelf,
    /// Child process of the separate game play window launched from Game mode.
    play_child: Option<std::process::Child>,
    /// Debug hook guards for `ENGINE_DEBUG_AUTO_GAME=1` / `ENGINE_DEBUG_AUTO_RUN=1`.
    auto_game_triggered: bool,
    auto_run_triggered: bool,
    viewport_aspect: f32,
    transform_session: Option<TransformSession>,
    transform_scale_factor: f32,
    clipboard: Option<CopiedEntity>,
    /// Selected outliner group (whole-group highlight/transforms/inspector).
    selected_group: Option<usize>,
    /// Additional Ctrl+click entity selection (used by Ctrl+G grouping).
    multi_selected: BTreeSet<u32>,
    /// Collapsed group names in the left outliner tree (default expanded).
    collapsed_groups: BTreeSet<String>,
    group_transform_session: Option<GroupTransformSession>,
    /// Copied group payload (Ctrl+C/V on a selected group).
    group_clipboard: Option<Vec<CopiedEntity>>,
    step_history: StepHistory,
    /// Per-scene undo/redo history (swapped with the active sub-mode slot).
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
    /// Snapshot captured at the start of an active modal/drag edit; pushed to
    /// undo on confirm only when the scenario actually changed.
    transform_undo_base: Option<HistoryEntry>,
    drag_undo_base: Option<HistoryEntry>,
    /// Scene Editor snapping settings (app-level, both sub-modes).
    snap: SnapConfig,
    /// Audit log of scenario edits since the last save (dirty flag).
    edits: EditLog,
    entities: Vec<EditorEntity>,
    dragging_entity: Option<EntityDrag>,
    /// True while a viewport drag started on any entity (even read-only), so
    /// the camera must not orbit/pan for that drag.
    camera_drag_suppressed: bool,
    /// Palette gesture state machine (click -> origin, drag -> cursor).
    palette_spawn: PaletteSpawn,
    /// Always-visible active palette kind (highlighted in both palette lists).
    active_palette_kind: Option<String>,
    render_state: Option<egui_wgpu::RenderState>,
    adapter_label: String,
    ui_seed: u64,
    ui_particle_count: u32,
    instances: Arc<[Instance]>,
    part_instances: Arc<[PartInstance]>,
}

impl SimulationApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        scenario: Scenario,
        save_path: Option<PathBuf>,
        startup: StartupOptions,
    ) -> Self {
        apply_style(&cc.egui_ctx);
        let adapter_label = match &cc.wgpu_render_state {
            Some(rs) => {
                let info = rs.adapter.get_info();
                format!(
                    "{:?} backend · {} · {:?}",
                    info.backend, info.name, info.device_type
                )
            }
            None => "wgpu render state unavailable".to_owned(),
        };
        let baseline = scenario.clone();
        let (scenario, sim, status, status_error) = match scenario.build() {
            Ok(sim) => {
                let status = match &save_path {
                    Some(path) => format!("loaded {}", path.display()),
                    None => "scenario ready (no file path)".to_owned(),
                };
                (scenario, sim, status, false)
            }
            Err(err) => {
                let fallback = Scenario::default();
                let sim = fallback.build().expect("empty default scenario builds");
                (
                    fallback,
                    sim,
                    format!("scenario build failed: {err}; loaded empty fallback"),
                    true,
                )
            }
        };
        let count = sim.view().len() as u32;
        let selected = startup.select.filter(|&id| id < count);
        // Startup selection opens the Object tab; debug hook can force it too.
        let mut right_tab = if selected.is_some() {
            RightTab::Object
        } else {
            RightTab::Mode
        };
        if std::env::var("ENGINE_DEBUG_RIGHT_TAB").ok().as_deref() == Some("object") {
            right_tab = RightTab::Object;
        }
        let ui_seed = scenario.seed;
        let total_count = total_entity_count(&scenario) as u32;
        let data = DataWorkspace::new(&startup.data_dir);
        let mode = if startup.start_data {
            AppMode::Data
        } else {
            AppMode::SceneEditor
        };
        let scene_play = if startup.start_game && mode == AppMode::SceneEditor {
            ScenePlayMode::Game
        } else {
            ScenePlayMode::Simulation
        };
        let mut initial_camera = frame_scenario(&scenario);
        apply_debug_camera_env(&mut initial_camera);
        let (game_runtime, game_config) = if scene_play.is_game() {
            (
                load_game_runtime(save_path.as_deref(), &scenario),
                load_game_config(save_path.as_deref()),
            )
        } else {
            (GameRuntime::Missing { sidecar: None }, None)
        };
        let mut layout = LayoutSizes::default();
        if let Ok(v) = std::env::var("ENGINE_DEBUG_OUTLINER_W") {
            if let Ok(w) = v.parse::<f32>() {
                layout.set_outliner_w(w);
            }
        }
        let mut app = Self {
            mode,
            interaction_mode: InteractionMode::default(),
            scene_play,
            game_runtime,
            fullscreen: startup.start_fullscreen && mode == AppMode::SceneEditor,
            bottom_tab: BottomTab::Simulation,
            layout,
            right_sections: RightSections::default(),
            data,
            scenario,
            baseline,
            save_path,
            save_as_open: false,
            save_as_path: String::new(),
            pending_guard: None,
            right_tab,
            marquee: None,
            viewport_press: None,
            gizmo_drag: None,
            debug_open: false,
            door_swing: DoorSwingMemory::default(),
            allow_close: false,
            status,
            status_error,
            sim,
            transport: Transport::new(startup.paused),
            speed: 1.0,
            steps_last_frame: 0,
            perf: PerfTracker::new(120),
            perf_pending_sim_ms: 0.0,
            perf_pending_steps: 0,
            last_frame_start: None,
            perf_log: startup.perf_log,
            last_perf_log: Instant::now(),
            fps: 0.0,
            view_mode: startup.start_mode,
            camera: initial_camera,
            selected,
            viewport_hovered: false,
            viewport_rect: None,
            left_not_in_development_open: false,
            game_config,
            game_config_dirty: false,
            game_config_error: None,
            controls_open: false,
            selected_bucket: None,
            bucket_filters: TypeFilters::default(),
            location_pick_mode: false,
            palette_query: String::new(),
            outliner_query: String::new(),
            sel_meta_for: None,
            sel_name_edit: String::new(),
            sel_tags_edit: String::new(),
            scene_shelf: SceneShelf::default(),
            play_child: None,
            auto_game_triggered: false,
            auto_run_triggered: false,
            viewport_aspect: 1.6,
            transform_session: None,
            transform_scale_factor: 1.0,
            clipboard: None,
            selected_group: None,
            multi_selected: BTreeSet::new(),
            collapsed_groups: BTreeSet::new(),
            group_transform_session: None,
            group_clipboard: None,
            step_history: StepHistory::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            transform_undo_base: None,
            drag_undo_base: None,
            snap: SnapConfig::default(),
            edits: EditLog::new(),
            entities: Vec::new(),
            dragging_entity: None,
            camera_drag_suppressed: false,
            palette_spawn: PaletteSpawn::new(),
            active_palette_kind: None,
            render_state: cc.wgpu_render_state.clone(),
            adapter_label,
            ui_seed,
            ui_particle_count: total_count,
            instances: Arc::from(Vec::new()),
            part_instances: Arc::from(Vec::new()),
        };
        cc.egui_ctx.data_mut(|d| d.remove_by_type::<egui::PanelState>());
        app.rebuild_frame_data();
        // Debug-only startup hooks for screenshots/tests (no effect by default).
        if let Ok(kind) = std::env::var("ENGINE_DEBUG_BUCKET") {
            if !kind.is_empty() {
                app.selected_bucket = Some((BucketScope::Ungrouped, kind));
            }
        }
        if let Ok(q) = std::env::var("ENGINE_DEBUG_PALETTE_QUERY") {
            app.palette_query = q;
        }
        app
    }

    fn rebuild_frame_data(&mut self) {
        let base = self.sim.view();
        self.entities = compose_entities(&self.scenario, &base);
        let player = player_visual_position(&self.entities);
        apply_door_visuals_with(
            &self.sim,
            &self.scenario,
            &mut self.entities,
            player,
            &mut self.door_swing,
        );
        if let Some(selected) = self.selected {
            if !self.entities.iter().any(|e| e.id == selected) {
                self.selected = None;
            }
        }
        let highlighted = self.highlighted_entity_ids();
        let (instances, parts) = build_entity_visuals(
            engine_render::assets(),
            &self.scenario,
            &self.entities,
            &highlighted,
            self.sim.tick(),
            self.sim.config().fixed_dt,
        );
        self.instances = Arc::from(instances);
        self.part_instances = Arc::from(parts);
    }

    fn nearest_entity(&self, id: u32) -> Option<&EditorEntity> {
        self.entities.iter().find(|e| e.id == id)
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.status_error = error;
    }

    fn is_dirty(&self) -> bool {
        self.scenario != self.baseline
    }

    // --- Undo / redo history (snapshot-based, per SceneSlot) ---------------

    fn history_entry(&self) -> HistoryEntry {
        HistoryEntry {
            scenario: self.scenario.clone(),
            edits: self.edits.clone(),
        }
    }

    /// Push a pre-edit snapshot to the undo stack and clear redo (a new edit
    /// invalidates any undone future).
    fn push_undo(&mut self, entry: HistoryEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn apply_history_entry(&mut self, entry: HistoryEntry) {
        self.transform_session = None;
        self.group_transform_session = None;
        self.transform_undo_base = None;
        self.drag_undo_base = None;
        self.dragging_entity = None;
        self.camera_drag_suppressed = false;
        self.palette_spawn.cancel();
        self.transform_scale_factor = 1.0;
        self.gizmo_drag = None;
        self.door_swing.clear();
        self.scenario = entry.scenario;
        self.edits = entry.edits;
        self.selected = None;
        self.selected_group = None;
        self.multi_selected.clear();
        self.ui_seed = self.scenario.seed;
        self.ui_particle_count = total_entity_count(&self.scenario) as u32;
        self.rebuild_sim_from_scenario();
    }

    /// Ctrl+Z: restore the previous scenario snapshot (ignored mid-transform;
    /// cancel with Esc/right-click first).
    fn undo_edit(&mut self) -> bool {
        if self.transform_active() {
            self.set_status("undo: finish or cancel the active transform first", false);
            return false;
        }
        let Some(entry) = self.undo_stack.pop() else {
            self.set_status("undo: nothing to undo", false);
            return false;
        };
        let current = self.history_entry();
        self.redo_stack.push(current);
        self.apply_history_entry(entry);
        self.set_status(
            format!("undo ({} undo · {} redo)", self.undo_stack.len(), self.redo_stack.len()),
            false,
        );
        true
    }

    /// Ctrl+Y (or Ctrl+Shift+Z): re-apply the last undone snapshot.
    fn redo_edit(&mut self) -> bool {
        if self.transform_active() {
            self.set_status("redo: finish or cancel the active transform first", false);
            return false;
        }
        let Some(entry) = self.redo_stack.pop() else {
            self.set_status("redo: nothing to redo", false);
            return false;
        };
        let current = self.history_entry();
        self.undo_stack.push(current);
        self.apply_history_entry(entry);
        self.set_status(
            format!("redo ({} undo · {} redo)", self.undo_stack.len(), self.redo_stack.len()),
            false,
        );
        true
    }

    // --- Snapping helpers (object AABB / grid / angle) ----------------------

    fn entity_current_size(&self, id: u32) -> f32 {
        if let Some(e) = self.entities.iter().find(|e| e.id == id) {
            return e.size;
        }
        let kinds = self.scenario.effective_kinds();
        self.scenario
            .entities
            .get(id as usize)
            .map(|ed| {
                ed.params
                    .get("size")
                    .copied()
                    .or_else(|| {
                        kinds
                            .get(&ed.kind)
                            .and_then(|k| k.params.get("size"))
                            .map(|p| p.default)
                    })
                    .unwrap_or(0.045)
            })
            .unwrap_or(0.045)
    }

    /// Snap boxes for every explicit entity except `exclude` (self/group).
    fn snap_candidates_for(&self, exclude: &[u32]) -> Vec<SnapBox> {
        let mut out = Vec::new();
        for i in 0..self.scenario.entities.len() {
            let id = i as u32;
            if exclude.contains(&id) {
                continue;
            }
            let pos = self
                .entities
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.position)
                .unwrap_or(self.scenario.entities[i].position);
            out.push(entity_snap_box(
                &self.scenario,
                id,
                pos,
                self.entity_current_size(id),
            ));
        }
        out
    }

    fn snap_entity_position(
        &self,
        id: u32,
        proposed: [f32; 3],
        axis_lock: Option<usize>,
    ) -> snap::SnapOutcome {
        if !self.snap.movement_active() {
            return snap::SnapOutcome {
                center: proposed,
                delta: [0.0; 3],
                snapped_axes: [false; 3],
                via_object: [false; 3],
            };
        }
        let moving = entity_snap_box(
            &self.scenario,
            id,
            proposed,
            self.entity_current_size(id),
        );
        let others = self.snap_candidates_for(&[id]);
        snap_move(&self.snap, moving.half, moving.center, &others, axis_lock)
    }

    /// Snap a group move: combined AABB of members at `positions` against the
    /// non-member entities; returns the translation delta to add to the move.
    fn snap_group_delta(&self, members: &[(u32, [f32; 3])]) -> [f32; 3] {
        if !self.snap.movement_active() || members.is_empty() {
            return [0.0; 3];
        }
        let mut ids = Vec::with_capacity(members.len());
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for &(id, pos) in members {
            ids.push(id);
            let b = entity_snap_box(&self.scenario, id, pos, self.entity_current_size(id));
            for i in 0..3 {
                lo[i] = lo[i].min(b.center[i] - b.half[i]);
                hi[i] = hi[i].max(b.center[i] + b.half[i]);
            }
        }
        let mut center = [0.0f32; 3];
        let mut half = [0.0f32; 3];
        for i in 0..3 {
            center[i] = (lo[i] + hi[i]) * 0.5;
            half[i] = ((hi[i] - lo[i]) * 0.5).max(0.0);
        }
        let others = self.snap_candidates_for(&ids);
        snap_move(&self.snap, half, center, &others, None).delta
    }

    /// Rebuild the live simulation from the authoritative scenario so edits and
    /// sim state stay consistent. Returns false and sets the status on error.
    fn world_from_pointer(
        &self,
        pos: egui::Pos2,
        plane_y: f32,
        plane_z: f32,
    ) -> Option<[f32; 3]> {
        let rect = self.viewport_rect?;
        if !rect.contains(pos) {
            return None;
        }
        let uv = Self::cursor_uv(rect, pos);
        match self.view_mode {
            ViewMode::View3D => self
                .camera
                .hit_horizontal_plane(self.viewport_aspect, uv, plane_y),
            ViewMode::View2D => {
                let mut p = self
                    .camera
                    .cursor_to_world_2d(self.viewport_aspect, uv, 0.0);
                p[2] = plane_z;
                Some(p)
            }
        }
    }

    fn selected_explicit_entity(&self) -> Option<EditorEntity> {
        self.selected
            .and_then(|id| self.nearest_entity(id))
            .filter(|e| e.explicit)
            .cloned()
    }

    fn start_move_selected(&mut self, cursor: Option<[f32; 3]>) {
        if self.transform_active() {
            return;
        }
        let Some(e) = self.selected_explicit_entity() else {
            return;
        };
        let cursor = cursor.unwrap_or(e.position);
        self.transform_undo_base = Some(self.history_entry());
        self.transform_session = Some(TransformSession::move_start(&e, cursor));
        self.transform_scale_factor = 1.0;
        self.palette_spawn.cancel();
    }

    fn start_rotate_selected(&mut self) {
        if self.transform_active() {
            return;
        }
        let Some(e) = self.selected_explicit_entity() else {
            return;
        };
        self.transform_undo_base = Some(self.history_entry());
        self.transform_session = Some(TransformSession::rotate_start(&e));
        self.set_status("R rotate · X/Y/Z axis · LMB/Enter confirm · Esc cancel", false);
    }

    fn start_scale_selected(&mut self) {
        if self.transform_active() {
            return;
        }
        let Some(e) = self.selected_explicit_entity() else {
            return;
        };
        let (min, max) = self
            .scenario
            .effective_kinds()
            .get(&e.kind)
            .and_then(|k| k.params.get("size"))
            .map(|p| (p.min, p.max))
            .unwrap_or((0.005, 0.25));
        self.transform_undo_base = Some(self.history_entry());
        self.transform_session = Some(TransformSession::scale_start(&e, min, max));
        self.transform_scale_factor = 1.0;
        self.set_status("S scale · wheel/drag · LMB/Enter confirm · Esc cancel", false);
    }

    fn apply_transform_preview(&mut self) {
        let Some(s) = self.transform_session.as_ref() else {
            return;
        };
        let idx = s.id as usize;
        if idx >= self.scenario.entities.len() {
            return;
        }
        let id = s.id;
        let mode = s.mode;
        let size_orig = s.original.size;
        let raw_pos = s.position;
        let axis_lock = s.axis.map(|a| a.index());
        let mut rotation = s.rotation;
        let new_size = s.size;
        match mode {
            TransformMode::Move => {
                let snapped = self.snap_entity_position(id, raw_pos, axis_lock);
                let pos = clamp_to_scenario(&self.scenario, size_orig, [
                    raw_pos[0] + snapped.delta[0],
                    raw_pos[1] + snapped.delta[1],
                    raw_pos[2] + snapped.delta[2],
                ]);
                let _ = self.scenario.move_entity(idx, pos);
                if let Some(s) = self.transform_session.as_mut() {
                    s.position = pos;
                }
                if snapped.snapped_axes.iter().any(|&b| b) {
                    self.set_status(
                        format!("snap x={:.2} y={:.2} z={:.2}", pos[0], pos[1], pos[2]),
                        false,
                    );
                }
            }
            TransformMode::Rotate => {
                if self.snap.angle_active() {
                    let ax = axis_lock.unwrap_or(1);
                    rotation[ax] = snap_angle_deg(rotation[ax], &self.snap);
                }
                self.scenario.entities[idx].rotation = rotation;
                if let Some(s) = self.transform_session.as_mut() {
                    s.rotation = rotation;
                }
            }
            TransformMode::Scale => {
                self.scenario.entities[idx]
                    .params
                    .insert("size".to_string(), new_size);
            }
        }
        self.rebuild_sim_from_scenario();
    }

    fn finish_transform(&mut self, confirm: bool) {
        let Some(s) = self.transform_session.take() else {
            return;
        };
        let base = self.transform_undo_base.take();
        if !confirm {
            self.transform_undo_base = None;
        }
        let idx = s.id as usize;
        if confirm {
            if let Err(err) = s.commit_into(&mut self.scenario) {
                if let Some(ent) = self.scenario.entities.get_mut(idx) {
                    ent.position = s.original.position;
                    ent.rotation = s.original.rotation;
                    if s.mode == TransformMode::Scale {
                        ent.params.insert("size".to_string(), s.original.size);
                    }
                }
                self.transform_undo_base = None;
                self.rebuild_sim_from_scenario();
                self.set_status(format!("transform rejected: {err}"), true);
                self.transform_scale_factor = 1.0;
                return;
            }
            if let Some(base) = base {
                if self.scenario != base.scenario {
                    self.push_undo(base);
                }
            }
            let outcome = s.confirmed();
            let readout = s.readout();
            match outcome.mode {
                TransformMode::Move => {
                    if let Some(ent) = self.scenario.entities.get(outcome.id as usize) {
                        let position = ent.position;
                        self.edits.record(EntityEdit::Move {
                            id: outcome.id,
                            position,
                        });
                    }
                }
                TransformMode::Rotate => {
                    self.edits.record(EntityEdit::Rotation {
                        id: outcome.id,
                        rotation: outcome.rotation,
                    });
                }
                TransformMode::Scale => {
                    self.edits.record(EntityEdit::Param {
                        id: outcome.id,
                        name: "size".to_owned(),
                        value: outcome.size,
                    });
                }
            }
            self.set_status(readout, false);
        } else {
            if let Some(ent) = self.scenario.entities.get_mut(idx) {
                ent.position = s.original.position;
                ent.rotation = s.original.rotation;
                if s.mode == TransformMode::Scale {
                    ent.params.insert("size".to_string(), s.original.size);
                }
            }
            self.rebuild_sim_from_scenario();
            self.set_status("cancelled", false);
        }
        self.transform_scale_factor = 1.0;
    }

    // --- Selection, group editing and group transforms ---------------------

    fn transform_active(&self) -> bool {
        self.transform_session.is_some() || self.group_transform_session.is_some()
    }

    fn active_transform_readout(&self) -> Option<String> {
        self.transform_session
            .as_ref()
            .map(|s| s.readout())
            .or_else(|| self.group_transform_session.as_ref().map(|s| s.readout()))
    }

    fn finish_active_transform(&mut self, confirm: bool) {
        if self.transform_session.is_some() {
            self.finish_transform(confirm);
        } else {
            self.finish_group_transform(confirm);
        }
    }

    fn apply_active_transform_preview(&mut self) {
        if self.transform_session.is_some() {
            self.apply_transform_preview();
        } else {
            self.apply_group_preview();
        }
    }

    /// Entity ids highlighted in the viewport/outliner: selected entity, Ctrl
    /// multi-selection, and all members of the selected group.
    fn highlighted_entity_ids(&self) -> BTreeSet<u32> {
        let mut set = BTreeSet::new();
        if let Some(id) = self.selected {
            set.insert(id);
        }
        set.extend(self.multi_selected.iter().copied());
        if let Some(gi) = self.selected_group {
            if let Some(g) = self.scenario.groups().get(gi) {
                for &idx in &g.entities {
                    set.insert(idx as u32);
                }
            }
        }
        set
    }

    /// Select a single entity (clears group and multi selection).
    fn select_single_entity(&mut self, id: Option<u32>) {
        let changed = self.selected != id || self.selected_group.is_some();
        self.selected = id;
        self.selected_group = None;
        self.multi_selected.clear();
        // Auto-open Object config only when the selection actually changes; a
        // manual mode-tab choice stays when interacting with the same object.
        if id.is_some() && changed {
            self.right_tab = RightTab::Object;
        }
    }

    /// Entity ids whose projected position lies inside the screen-space
    /// marquee rectangle (3D or 2D projection, current viewport rect/aspect).
    fn marquee_hit_ids(&self, rect: egui::Rect, aspect: f32, marquee: egui::Rect) -> Vec<u32> {
        self.entities
            .iter()
            .filter_map(|e| {
                let uv = self
                    .camera
                    .project(self.view_mode, aspect, e.position)?;
                let screen = rect.left_top()
                    + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height());
                marquee.contains(screen).then_some(e.id)
            })
            .collect()
    }

    /// Apply marquee hits with existing multi-select semantics: one hit = single
    /// selection; several = primary + multi_selected; none = clear selection.
    fn apply_marquee_selection(&mut self, hits: &[u32]) {
        self.selected_group = None;
        self.multi_selected.clear();
        match hits.len() {
            0 => {
                self.selected = None;
            }
            1 => {
                self.selected = Some(hits[0]);
                self.right_tab = RightTab::Object;
            }
            _ => {
                self.selected = Some(hits[0]);
                self.multi_selected = hits[1..].iter().copied().collect();
                self.right_tab = RightTab::Object;
            }
        }
        self.set_status(
            format!("marquee selected {} entity(ies)", hits.len()),
            false,
        );
    }

    /// Live entity-drag move: snap the proposed position (object/grid) then
    /// clamp/commit through the edit path; returns true when the entity moved.
    fn apply_drag_to(&mut self, id: u32, raw_pos: [f32; 3]) -> bool {
        let snapped = self.snap_entity_position(id, raw_pos, None);
        let new_pos = [
            raw_pos[0] + snapped.delta[0],
            raw_pos[1] + snapped.delta[1],
            raw_pos[2] + snapped.delta[2],
        ];
        if snapped.snapped_axes.iter().any(|&b| b) {
            self.set_status(
                format!(
                    "snap x={:.2} y={:.2} z={:.2}",
                    new_pos[0], new_pos[1], new_pos[2]
                ),
                false,
            );
        }
        if self
            .nearest_entity(id)
            .is_some_and(|e| e.position != new_pos)
        {
            self.move_explicit_entity(id, new_pos)
        } else {
            false
        }
    }

    /// Move-gizmo targets: selection center, original explicit positions, and
    /// whether snapping should use the combined group/multi AABB.
    fn gizmo_targets(&self) -> Option<([f32; 3], Vec<(u32, [f32; 3])>, bool)> {
        if let Some(gi) = self
            .selected_group
            .filter(|&i| i < self.scenario.groups().len())
        {
            let members = self.selected_group_members();
            if members.is_empty() {
                return None;
            }
            let n = members.len() as f32;
            let mut center = [0.0f32; 3];
            for e in &members {
                for i in 0..3 {
                    center[i] += e.position[i] / n;
                }
            }
            let original = members.iter().map(|e| (e.id, e.position)).collect();
            return Some((center, original, true));
        }
        if !self.multi_selected.is_empty() {
            let mut original = Vec::new();
            for id in self.selection_entities() {
                let e = self.nearest_entity(id)?;
                if !e.explicit {
                    return None;
                }
                original.push((e.id, e.position));
            }
            if original.is_empty() {
                return None;
            }
            let n = original.len() as f32;
            let mut center = [0.0f32; 3];
            for (_, p) in &original {
                for i in 0..3 {
                    center[i] += p[i] / n;
                }
            }
            return Some((center, original, true));
        }
        let e = self.selected_explicit_entity()?;
        Some((e.position, vec![(e.id, e.position)], false))
    }

    fn gizmo_center(&self) -> Option<[f32; 3]> {
        self.gizmo_targets().map(|(center, _, _)| center)
    }

    fn gizmo_hit_at(&self, rect: egui::Rect, aspect: f32, pos: egui::Pos2) -> Option<TransformAxis> {
        let center = self.gizmo_center()?;
        let handles = move_gizmo_handles(&self.camera, self.view_mode, aspect, rect, center);
        move_gizmo_hit(&handles, pos)
    }

    fn begin_gizmo_drag(
        &mut self,
        axis: TransformAxis,
        press: egui::Pos2,
        rect: egui::Rect,
        aspect: f32,
    ) -> bool {
        let Some((center, original, group_snap)) = self.gizmo_targets() else {
            return false;
        };
        let uv = Self::cursor_uv(rect, press);
        let Some(t_start) =
            gizmo_axis_param(&self.camera, self.view_mode, aspect, center, axis, uv)
        else {
            return false;
        };
        if self.transport.is_running() {
            self.transport.pause();
        }
        self.palette_spawn.cancel();
        self.gizmo_drag = Some(GizmoDrag {
            axis,
            t_start,
            center,
            original,
            group_snap,
            undo_base: Some(self.history_entry()),
        });
        self.camera_drag_suppressed = true;
        true
    }

    /// Update the active gizmo drag for a viewport cursor: moves every selected
    /// entity along the dragged axis with snapping and per-entity world clamping.
    fn update_gizmo_drag(&mut self, cursor_uv: [f32; 2], aspect: f32) -> bool {
        let Some(drag) = self.gizmo_drag.clone() else {
            return false;
        };
        let Some(t_now) = gizmo_axis_param(
            &self.camera,
            self.view_mode,
            aspect,
            drag.center,
            drag.axis,
            cursor_uv,
        ) else {
            return false;
        };
        let axis_idx = drag.axis.index();
        let raw_delta = t_now - drag.t_start;
        let mut proposed: Vec<(u32, [f32; 3])> = drag
            .original
            .iter()
            .map(|(id, p)| {
                let mut q = *p;
                q[axis_idx] += raw_delta;
                (*id, q)
            })
            .collect();
        let mut snapped = false;
        if self.snap.movement_active() {
            let snap_delta = if drag.group_snap {
                self.snap_group_delta(&proposed)[axis_idx]
            } else {
                let (id, p) = proposed[0];
                self.snap_entity_position(id, p, None).delta[axis_idx]
            };
            if snap_delta.abs() > 1e-6 {
                snapped = true;
                for (_, q) in proposed.iter_mut() {
                    q[axis_idx] += snap_delta;
                }
            }
        }
        let mut changed = false;
        for (i, (id, _orig)) in drag.original.iter().enumerate() {
            let size = self.nearest_entity(*id).map(|e| e.size).unwrap_or(0.0);
            let clamped = clamp_to_scenario(&self.scenario, size, proposed[i].1);
            if let Some(ent) = self.scenario.entities.get_mut(*id as usize) {
                if ent.position != clamped {
                    ent.position = clamped;
                    changed = true;
                }
            }
        }
        if changed {
            self.rebuild_sim_from_scenario();
        }
        let n = drag.original.len().max(1) as f32;
        let mut center_now = [0.0f32; 3];
        for (id, _) in &drag.original {
            if let Some(ent) = self.scenario.entities.get(*id as usize) {
                center_now[axis_idx] += ent.position[axis_idx] / n;
            }
        }
        if changed || snapped {
            self.set_status(
                format!(
                    "Move {}{} {:.2}",
                    drag.axis.label(),
                    if snapped { " (snap)" } else { "" },
                    center_now[axis_idx]
                ),
                false,
            );
        }
        changed
    }

    fn finish_gizmo_drag(&mut self, confirm: bool) {
        let Some(drag) = self.gizmo_drag.take() else {
            return;
        };
        if confirm {
            if let Some(base) = drag.undo_base {
                if self.scenario != base.scenario {
                    for (id, orig) in &drag.original {
                        if let Some(ent) = self.scenario.entities.get(*id as usize) {
                            if ent.position != *orig {
                                let position = ent.position;
                                self.edits.record(EntityEdit::Move { id: *id, position });
                            }
                        }
                    }
                    self.push_undo(base);
                    self.set_status(
                        format!(
                            "moved {} entity(ies) along {}",
                            drag.original.len(),
                            drag.axis.label()
                        ),
                        false,
                    );
                }
            }
        } else {
            for (id, orig) in &drag.original {
                if let Some(ent) = self.scenario.entities.get_mut(*id as usize) {
                    ent.position = *orig;
                }
            }
            self.rebuild_sim_from_scenario();
            self.set_status("gizmo move cancelled", false);
        }
        self.camera_drag_suppressed = false;
    }

    fn cancel_gizmo_drag(&mut self) {
        self.finish_gizmo_drag(false);
        self.viewport_press = None;
        self.camera_drag_suppressed = false;
    }

    fn toggle_debug(&mut self) {
        self.debug_open = !self.debug_open;
    }

    /// F3 toggles the floating Debug window in the Scene Editor (ignored while typing).
    fn debug_toggle_key(&mut self, typing: bool, f3_pressed: bool) {
        if !typing && f3_pressed && self.mode == AppMode::SceneEditor {
            self.toggle_debug();
        }
    }

    /// Debug Fit world: frame the whole world box in 3D and reset the 2D fit.
    fn debug_fit_world(&mut self) {
        self.camera = fit_world_camera(&self.scenario);
        self.set_status("camera → fit world", false);
    }

    /// Debug Top-down 2D: switch to the 2D XZ floor plan and frame the world.
    fn debug_top_down_2d(&mut self) {
        self.view_mode = ViewMode::View2D;
        self.camera.frame_2d_world(self.scenario.half_extent);
        self.set_status("view → top-down 2D", false);
    }

    /// Debug window Locations list: (name, world position).
    fn debug_locations(&self) -> Vec<(String, [f32; 3])> {
        self.scenario
            .locations
            .iter()
            .map(|l| (l.name.clone(), l.position))
            .collect()
    }

    /// Debug Go: focus the editor camera on a location at the current distance.
    fn debug_go_location(&mut self, index: usize) -> bool {
        let Some(pos) = self.scenario.locations.get(index).map(|l| l.position) else {
            return false;
        };
        focus_camera_on_location(&mut self.camera, self.view_mode, pos);
        self.set_status(
            format!(
                "camera → {} ({:.1}, {:.1})",
                self.scenario.locations[index].name, pos[0], pos[2]
            ),
            false,
        );
        true
    }

    /// Debug window Info rows (label, value), live from app/scenario/sim state.
    fn debug_info_lines(&self) -> Vec<(&'static str, String)> {
        let path = self
            .save_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(in memory)".to_owned());
        let issues = self.scenario.validate();
        let validation = if issues.is_empty() {
            "ok".to_owned()
        } else {
            format!("{} issue(s)", issues.len())
        };
        let selected = if let Some(gi) = self
            .selected_group
            .filter(|&i| i < self.scenario.groups().len())
        {
            format!("group {}", self.scenario.groups()[gi].name)
        } else if let Some(id) = self.selected {
            match self.nearest_entity(id) {
                Some(e) => format!("{} #{}", e.kind, e.id),
                None => format!("#{id}"),
            }
        } else {
            "none".to_owned()
        };
        vec![
            ("file", path),
            ("state", if self.is_dirty() { "dirty" } else { "clean" }.to_owned()),
            (
                "entities",
                format!(
                    "{} ({} explicit + {} spawned)",
                    total_entity_count(&self.scenario),
                    self.scenario.entities.len(),
                    total_entity_count(&self.scenario) - self.scenario.entities.len()
                ),
            ),
            ("locations", self.scenario.locations.len().to_string()),
            ("validation", validation),
            ("tick / time", format!("{} / {:.2} s", self.sim.tick(), self.sim.time())),
            ("state hash", format!("{:016x}", self.sim.state_hash())),
            ("selected", selected),
        ]
    }

    fn debug_window_ui(&mut self, ctx: &egui::Context) {
        if !self.debug_open || self.mode != AppMode::SceneEditor {
            return;
        }
        let mut open = self.debug_open;
        let locations = self.debug_locations();
        let info = self.debug_info_lines();
        let mut go = None;
        egui::Window::new("Debug")
            .open(&mut open)
            .default_pos([320.0, 80.0])
            .default_size([300.0, 460.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.label(RichText::new("LOCATIONS").size(10.5).strong().color(crate::PURPLE));
                if locations.is_empty() {
                    ui.label(RichText::new("no locations in scenario").size(11.0).color(MUTED));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("debug_locations_scroll")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for (i, (name, pos)) in locations.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.small_button("Go").clicked() {
                                        go = Some(i);
                                    }
                                    ui.label(
                                        RichText::new(format!("{name}  ({:.1}, {:.1})", pos[0], pos[2]))
                                            .size(11.5)
                                            .color(TEXT),
                                    );
                                });
                            }
                        });
                }
                ui.separator();
                ui.label(RichText::new("INFO").size(10.5).strong().color(crate::PURPLE));
                egui::Grid::new("debug_info_grid")
                    .num_columns(2)
                    .spacing([10.0, 3.0])
                    .show(ui, |ui| {
                        for (k, v) in &info {
                            ui.label(RichText::new(*k).size(10.5).color(MUTED));
                            ui.label(RichText::new(v).size(10.5).monospace().color(TEXT));
                            ui.end_row();
                        }
                    });
                ui.separator();
                ui.label(RichText::new("CAMERA").size(10.5).strong().color(crate::PURPLE));
                ui.horizontal(|ui| {
                    if ui.button("Fit world").on_hover_text("frame the whole world box").clicked() {
                        self.debug_fit_world();
                    }
                    if ui.button("Top-down 2D").on_hover_text("top-down XZ floor plan").clicked() {
                        self.debug_top_down_2d();
                    }
                });
            });
        if !open {
            self.debug_open = false;
        }
        if let Some(i) = go {
            self.debug_go_location(i);
        }
    }

    /// Header text for the Object tab: selected entity/group or no selection.
    fn object_tab_header(&self) -> String {
        if let Some(gi) = self
            .selected_group
            .filter(|&i| i < self.scenario.groups().len())
        {
            return format!("Group: {}", self.scenario.groups()[gi].name);
        }
        if let Some(id) = self.selected {
            if let Some(e) = self.nearest_entity(id) {
                let name = self
                    .scenario
                    .entities
                    .get(id as usize)
                    .and_then(|d| d.name.clone());
                return match name.filter(|n| !n.trim().is_empty()) {
                    Some(n) => format!("Object: {} #{} · {}", e.kind, e.id, n),
                    None => format!("Object: {} #{}", e.kind, e.id),
                };
            }
        }
        "No object selected".to_owned()
    }

    /// Accurate pointer pick: ray-vs-AABB (nearest hit along cursor ray) in
    /// 3D, XZ box hit in 2D; tight half extents from the entity's real
    /// collider/visual box (no oversized sphere radius).
    fn pick_entity_at(&self, aspect: f32, uv: [f32; 2], _pos: egui::Pos2) -> Option<(u32, bool)> {
        self.pick_entity_at_pixels(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)),
            aspect,
            uv,
        )
    }

    /// Accurate pointer pick with screen-space silhouette fallback:
    /// 1) exact ray-vs-tight-world-AABB (3D) or XZ-AABB (2D), nearest hit;
    /// 2) if the ray misses, project the entity bounds to its screen AABB and
    ///    accept cursors inside/touching it (slop) or within 14 px, nearest
    ///    depth, so the whole visible silhouette is clickable.
    fn pick_entity_at_pixels(
        &self,
        rect: egui::Rect,
        aspect: f32,
        uv: [f32; 2],
    ) -> Option<(u32, bool)> {
        let boxes: Vec<(u32, bool, SnapBox)> = self
            .entities
            .iter()
            .map(|e| (e.id, e.explicit, entity_snap_box(&self.scenario, e.id, e.position, e.size)))
            .collect();
        let uproj = |world: [f32; 3]| -> Option<egui::Pos2> {
            let p = self.camera.project(self.view_mode, aspect, world)?;
            Some(rect.min + egui::vec2(p[0] * rect.width(), p[1] * rect.height()))
        };
        let cursor = rect.min + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height());
        let ray = if self.view_mode == ViewMode::View3D {
            self.camera.ray_3d(aspect, uv)
        } else {
            None
        };
        let cursor2 = if self.view_mode == ViewMode::View2D {
            let w = self.camera.cursor_to_world_2d(aspect, uv, 0.0);
            Some((w[0], w[2]))
        } else {
            None
        };
        let eye = self.camera.eye_position();
        let mut best_ray: Option<(u32, f32, bool)> = None;
        // Screen-space silhouette candidates: (id, miss_px, depth, explicit).
        let mut best_inside: Option<(u32, f32, bool)> = None;
        let mut best_screen: Option<(u32, f32, f32, bool)> = None;
        for (id, ex, b) in &boxes {
            let mut depth = f32::INFINITY;
            if let Some((o, d)) = ray {
                if let Some(t) = ray_aabb(o, d, b.center, b.half) {
                    if best_ray.is_none_or(|(_, bt, _)| t < bt) {
                        best_ray = Some((*id, t, *ex));
                    }
                    depth = t;
                }
            }
            if let Some((cx, cz)) = cursor2 {
                let dx = (cx - b.center[0]).abs();
                let dz = (cz - b.center[2]).abs();
                if dx <= b.half[0].max(0.02) && dz <= b.half[2].max(0.02) {
                    let d = dx * dx + dz * dz;
                    if best_ray.is_none_or(|(_, bt, _)| d < bt) {
                        best_ray = Some((*id, d, *ex));
                    }
                }
            }
            // Projected screen AABB of the world bounds (8 corners).
            let (mut lo, mut hi) = (
                egui::pos2(f32::INFINITY, f32::INFINITY),
                egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY),
            );
            let mut all_visible = true;
            for k in 0..8 {
                let world = [
                    b.center[0] + if k & 1 == 0 { -b.half[0] } else { b.half[0] },
                    b.center[1] + if k & 2 == 0 { -b.half[1] } else { b.half[1] },
                    b.center[2] + if k & 4 == 0 { -b.half[2] } else { b.half[2] },
                ];
                if let Some(p) = uproj(world) {
                    lo.x = lo.x.min(p.x);
                    lo.y = lo.y.min(p.y);
                    hi.x = hi.x.max(p.x);
                    hi.y = hi.y.max(p.y);
                } else {
                    all_visible = false;
                }
            }
            if all_visible && lo.x.is_finite() {
                let srect = egui::Rect::from_min_max(lo, hi).expand(2.0);
                let miss = if srect.contains(cursor) {
                    0.0
                } else {
                    let dx = (srect.min.x - cursor.x).max(cursor.x - srect.max.x).max(0.0);
                    let dy = (srect.min.y - cursor.y).max(cursor.y - srect.max.y).max(0.0);
                    (dx * dx + dy * dy).sqrt()
                };
                // Depth for silhouette ranking: camera-eye distance to the box
                // center (nearer rendered object wins when silhouettes overlap).
                let rank_depth = if self.view_mode == ViewMode::View3D {
                    let c = [
                        b.center[0] - eye[0],
                        b.center[1] - eye[1],
                        b.center[2] - eye[2],
                    ];
                    (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()
                } else {
                    uproj(b.center).map(|c| c.distance(cursor)).unwrap_or(1.0e6)
                };
                if miss <= 2.0 {
                    if best_inside.is_none_or(|(_, bd, _)| rank_depth < bd) {
                        best_inside = Some((*id, rank_depth, *ex));
                    }
                }
                if miss <= 14.0 {
                    if !depth.is_finite() {
                        depth = if let Some(c) = uproj(b.center) {
                            c.distance(cursor) * 0.01
                        } else {
                            rank_depth
                        };
                    }
                    let better = match best_screen {
                        None => true,
                        Some((_, bm, bd, _)) => {
                            miss < bm - 1.0e-4
                                || ((miss - bm).abs() <= 1.0e-4 && depth < bd)
                        }
                    };
                    if better {
                        best_screen = Some((*id, miss, depth, *ex));
                    }
                }
            }
        }
        // 1) Cursor inside a projected silhouette: front-most visible object
        // wins (even if a ray missed its box and hit something behind).
        if let Some((id, _, ex)) = best_inside {
            return Some((id, ex));
        }
        // 2) Precise ray/AABB hit.
        if let Some((id, _, ex)) = best_ray {
            return Some((id, ex));
        }
        // 3) Near-miss screen slop (14 px).
        best_screen.map(|(id, _, _, ex)| (id, ex))
    }

    fn select_group(&mut self, index: usize) {
        let changed = self.selected_group != Some(index) || self.selected.is_some();
        self.selected = None;
        self.multi_selected.clear();
        self.selected_group = Some(index);
        if changed {
            self.right_tab = RightTab::Object;
        }
    }

    fn toggle_multi_entity(&mut self, id: u32) {
        self.selected_group = None;
        if self.selected == Some(id) {
            self.selected = None;
        }
        if !self.multi_selected.remove(&id) {
            self.multi_selected.insert(id);
        }
        self.dragging_entity = None;
    }

    fn selection_entities(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.selected.into_iter().collect();
        for id in &self.multi_selected {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids
    }

    fn selected_group_members(&self) -> Vec<EditorEntity> {
        let Some(gi) = self.selected_group else {
            return Vec::new();
        };
        let Some(g) = self.scenario.groups().get(gi) else {
            return Vec::new();
        };
        g.entities
            .iter()
            .filter_map(|&i| self.nearest_entity(i as u32).cloned())
            .filter(|e| e.explicit)
            .collect()
    }

    fn selected_group_center(&self) -> Option<[f32; 3]> {
        let members = self.selected_group_members();
        if members.is_empty() {
            return None;
        }
        let n = members.len() as f32;
        let mut c = [0.0f32; 3];
        for e in &members {
            for i in 0..3 {
                c[i] += e.position[i] / n;
            }
        }
        Some(c)
    }

    /// Clone -> mutate -> validate via `Scenario::build` -> commit + log.
    fn commit_scenario_try(
        &mut self,
        change: EntityEdit,
        mutate: impl FnOnce(&mut Scenario) -> Result<(), engine_core::ScenarioError>,
    ) -> bool {
        let mut next = self.scenario.clone();
        let before = self.history_entry();
        if let Err(err) = mutate(&mut next) {
            self.set_status(format!("edit rejected: {err}"), true);
            return false;
        }
        match next.build() {
            Ok(sim) => {
                self.push_undo(before);
                self.scenario = next;
                self.sim = sim;
                self.transport.clear_accumulator();
                self.edits.record(change);
                self.rebuild_frame_data();
                true
            }
            Err(err) => {
                self.set_status(format!("edit rejected: {err}"), true);
                false
            }
        }
    }

    /// Ctrl+G: group the selected entities (Ctrl+click multi-selection or a
    /// single selected entity) into a new default-named group.
    fn create_group_from_selection(&mut self) {
        if let Some(gi) = self.selected_group {
            if let Some(name) = self.scenario.groups().get(gi).map(|g| g.name.clone()) {
                self.set_status(format!("group {name} already selected"), false);
            }
            return;
        }
        let ids = self.selection_entities();
        let mut members: Vec<usize> = ids
            .iter()
            .copied()
            .filter(|&id| (id as usize) < self.scenario.entities.len())
            .map(|id| id as usize)
            .collect();
        members.sort_unstable();
        members.dedup();
        if members.is_empty() {
            self.set_status("group: select one or more explicit entities first", true);
            return;
        }
        let name = next_group_name(&self.scenario);
        let count = members.len();
        let mut created = None;
        if self.commit_scenario_try(
            EntityEdit::Group {
                change: format!("create {name} ({count})"),
            },
            |s| {
                let idx = s.add_group(name.clone(), members.clone())?;
                created = Some(idx);
                Ok(())
            },
        ) {
            self.selected = None;
            self.multi_selected.clear();
            self.selected_group = created;
            self.set_status(format!("grouped {count} entities into {name}"), false);
        }
    }

    fn rename_selected_group(&mut self, new_name: String) {
        let Some(gi) = self.selected_group else {
            return;
        };
        let Some(old) = self.scenario.groups().get(gi).map(|g| g.name.clone()) else {
            return;
        };
        if new_name == old {
            return;
        }
        if !self.commit_scenario_try(
            EntityEdit::Group {
                change: format!("rename {old} → {new_name}"),
            },
            |s| s.rename_group(gi, new_name.clone()),
        ) {
            return;
        }
        if self.collapsed_groups.remove(&old) {
            self.collapsed_groups.insert(new_name.clone());
        }
        self.set_status(format!("renamed group to {new_name}"), false);
    }

    fn ungroup_selected(&mut self) {
        let Some(gi) = self.selected_group else {
            return;
        };
        let Some(name) = self.scenario.groups().get(gi).map(|g| g.name.clone()) else {
            return;
        };
        if self.commit_scenario_try(
            EntityEdit::Group {
                change: format!("ungroup {name}"),
            },
            |s| s.remove_group(gi).map(|_| ()),
        ) {
            self.selected_group = None;
            self.multi_selected.clear();
            self.set_status(format!("ungrouped {name}"), false);
        }
    }

    /// Delete on a selected group: remove the group and its member entities.
    fn delete_selected_group(&mut self) {
        let Some(gi) = self.selected_group else {
            return;
        };
        let Some(name) = self.scenario.groups().get(gi).map(|g| g.name.clone()) else {
            return;
        };
        if self.commit_scenario_try(
            EntityEdit::Group {
                change: format!("delete {name} (+ entities)"),
            },
            |s| delete_group_and_members(s, gi).map(|_| ()),
        ) {
            self.selected_group = None;
            self.selected = None;
            self.multi_selected.clear();
            self.set_status(format!("deleted group {name} and its entities"), false);
        }
    }

    fn duplicate_selected_group(&mut self, offset: [f32; 3], grab: bool) {
        let Some(gi) = self.selected_group else {
            return;
        };
        let name = next_group_name(&self.scenario);
        let mut created = None;
        if self.commit_scenario_try(
            EntityEdit::Group {
                change: format!("duplicate {name}"),
            },
            |s| {
                let (ngi, _ids) = duplicate_group(s, gi, offset, &name)?;
                created = Some(ngi);
                Ok(())
            },
        ) {
            self.selected = None;
            self.multi_selected.clear();
            self.selected_group = created;
            if grab {
                self.start_group_move(None);
            }
            self.set_status(format!("duplicated group as {name}"), false);
        }
    }

    fn group_size_bounds(&self, e: &EditorEntity) -> (f32, f32) {
        self.scenario
            .effective_kinds()
            .get(&e.kind)
            .and_then(|k| k.params.get("size"))
            .map(|p| (p.min, p.max))
            .unwrap_or((0.005, 0.25))
    }

    fn start_group_move(&mut self, cursor: Option<[f32; 3]>) {
        if self.transform_active() {
            return;
        }
        let Some(gi) = self.selected_group else {
            return;
        };
        let members = self.selected_group_members();
        if members.is_empty() {
            return;
        }
        let n = members.len() as f32;
        let center = members.iter().fold([0.0f32; 3], |mut a, e| {
            for i in 0..3 {
                a[i] += e.position[i] / n;
            }
            a
        });
        let cursor = cursor.unwrap_or(center);
        self.transform_undo_base = Some(self.history_entry());
        self.group_transform_session = Some(GroupTransformSession::move_start(
            gi,
            &members,
            cursor,
            self.scenario.half_extent,
        ));
        self.transform_scale_factor = 1.0;
        self.palette_spawn.cancel();
        self.set_status("G move group · X/Y/Z axis · LMB/Enter confirm · Esc cancel", false);
    }

    fn start_group_rotate(&mut self) {
        if self.transform_active() {
            return;
        }
        let Some(gi) = self.selected_group else {
            return;
        };
        let members = self.selected_group_members();
        if members.is_empty() {
            return;
        }
        self.transform_undo_base = Some(self.history_entry());
        self.group_transform_session = Some(GroupTransformSession::rotate_start(
            gi,
            &members,
            self.scenario.half_extent,
        ));
        self.set_status("R rotate group · X/Y/Z axis · LMB/Enter confirm · Esc cancel", false);
    }

    fn start_group_scale(&mut self) {
        if self.transform_active() {
            return;
        }
        let Some(gi) = self.selected_group else {
            return;
        };
        let members = self.selected_group_members();
        if members.is_empty() {
            return;
        }
        let bounds: Vec<(f32, f32)> = members
            .iter()
            .map(|e| self.group_size_bounds(e))
            .collect();
        self.transform_undo_base = Some(self.history_entry());
        self.group_transform_session = Some(GroupTransformSession::scale_start(
            gi,
            &members,
            bounds,
            self.scenario.half_extent,
        ));
        self.transform_scale_factor = 1.0;
        self.set_status("S scale group · wheel/drag · LMB/Enter confirm · Esc cancel", false);
    }

    fn apply_group_preview(&mut self) {
        let Some(mut session) = self.group_transform_session.clone() else {
            return;
        };
        if let Err(err) = session.write_into(&mut self.scenario) {
            self.set_status(format!("group transform rejected: {err}"), true);
            return;
        }
        if session.mode == TransformMode::Move && self.snap.movement_active() {
            let members: Vec<(u32, [f32; 3])> = session
                .original
                .iter()
                .enumerate()
                .map(|(i, m)| (m.id, session.positions[i]))
                .collect();
            let delta = self.snap_group_delta(&members);
            if delta.iter().any(|d| d.abs() > 1.0e-6) {
                for i in 0..3 {
                    session.move_delta[i] += delta[i];
                }
                let ax = session.axis;
                session.set_axis(ax);
                if let Err(err) = session.write_into(&mut self.scenario) {
                    self.set_status(format!("group transform rejected: {err}"), true);
                    return;
                }
                let c = session.current_center();
                self.group_transform_session = Some(session);
                self.set_status(
                    format!("snap group x={:.2} y={:.2} z={:.2}", c[0], c[1], c[2]),
                    false,
                );
            }
        }
        self.rebuild_sim_from_scenario();
    }

    fn finish_group_transform(&mut self, confirm: bool) {
        let Some(s) = self.group_transform_session.take() else {
            return;
        };
        let base = self.transform_undo_base.take();
        if confirm {
            if let Err(err) = s.write_into(&mut self.scenario) {
                s.cancel_restore(&mut self.scenario);
                self.transform_undo_base = None;
                self.rebuild_sim_from_scenario();
                self.set_status(format!("group transform rejected: {err}"), true);
                self.transform_scale_factor = 1.0;
                return;
            }
            if let Some(base) = base {
                if self.scenario != base.scenario {
                    self.push_undo(base);
                }
            }
            let readout = s.readout();
            for (i, m) in s.original.iter().enumerate() {
                match s.mode {
                    TransformMode::Move => {
                        if let Some(ent) = self.scenario.entities.get(m.id as usize) {
                            let position = ent.position;
                            self.edits.record(EntityEdit::Move {
                                id: m.id,
                                position,
                            });
                        }
                    }
                    TransformMode::Rotate => {
                        self.edits.record(EntityEdit::Rotation {
                            id: m.id,
                            rotation: s.rotations[i],
                        });
                    }
                    TransformMode::Scale => {
                        self.edits.record(EntityEdit::Param {
                            id: m.id,
                            name: "size".to_owned(),
                            value: s.sizes[i],
                        });
                    }
                }
            }
            self.rebuild_sim_from_scenario();
            self.set_status(readout, false);
        } else {
            s.cancel_restore(&mut self.scenario);
            self.rebuild_sim_from_scenario();
            self.set_status("cancelled", false);
        }
        self.transform_scale_factor = 1.0;
    }

    fn copy_selected_entity(&mut self) {
        if let Some(gi) = self.selected_group {
            let copies: Vec<CopiedEntity> = self
                .selected_group_members()
                .iter()
                .map(|e| CopiedEntity::copy_from(e, &self.scenario))
                .collect();
            if copies.is_empty() {
                return;
            }
            let count = copies.len();
            let name = self
                .scenario
                .groups()
                .get(gi)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            self.group_clipboard = Some(copies);
            self.clipboard = None;
            self.set_status(format!("copied group {name} ({count})"), false);
            return;
        }
        let Some(e) = self.selected.and_then(|id| self.nearest_entity(id)).cloned() else {
            return;
        };
        self.clipboard = Some(CopiedEntity::copy_from(&e, &self.scenario));
        self.group_clipboard = None;
        self.set_status(format!("copied entity #{}", e.id), false);
    }

    fn paste_clipboard(&mut self, cursor: Option<[f32; 3]>) {
        if let Some(copies) = self.group_clipboard.clone() {
            if !copies.is_empty() {
                let n = copies.len() as f32;
                let mut center = [0.0f32; 3];
                for c in &copies {
                    for i in 0..3 {
                        center[i] += c.position[i] / n;
                    }
                }
                let target = cursor.unwrap_or([
                    center[0] + 0.2,
                    center[1],
                    center[2],
                ]);
                let delta = [
                    target[0] - center[0],
                    target[1] - center[1],
                    target[2] - center[2],
                ];
                let name = next_group_name(&self.scenario);
                let mut created = None;
                let apply = self.commit_scenario_try(
                    EntityEdit::Group {
                        change: format!("paste {name} ({})", copies.len()),
                    },
                    |s| {
                        let mut ids = Vec::with_capacity(copies.len());
                        for c in &copies {
                            let raw = [
                                c.position[0] + delta[0],
                                c.position[1] + delta[1],
                                c.position[2] + delta[2],
                            ];
                            let pos = groups::clamp_member_position(s, c.size, raw);
                            let id = c.paste_into(s, pos)?;
                            ids.push(id as usize);
                        }
                        let gi = s.add_group(name.clone(), ids)?;
                        created = Some(gi);
                        Ok(())
                    },
                );
                if apply {
                    self.selected = None;
                    self.multi_selected.clear();
                    self.selected_group = created;
                    self.set_status(format!("pasted group as {name}"), false);
                }
                return;
            }
        }
        let Some(copied) = self.clipboard.clone() else {
            return;
        };
        let pos = clamp_to_scenario(
            &self.scenario,
            copied.size,
            copied.paste_position(cursor, [0.2, 0.0, 0.0]),
        );
        let before = self.history_entry();
        match copied.paste_into(&mut self.scenario, pos) {
            Ok(id) => {
                self.push_undo(before);
                self.edits.record(EntityEdit::Spawn {
                    id,
                    kind: copied.kind.clone(),
                    position: pos,
                });
                self.select_single_entity(Some(id));
                self.active_palette_kind = Some(copied.kind.clone());
                if self.rebuild_sim_from_scenario() {
                    self.set_status(format!("pasted entity #{id}"), false);
                }
            }
            Err(err) => self.set_status(format!("paste failed: {err}"), true),
        }
    }

    fn duplicate_and_grab(&mut self) {
        if self.selected_group.is_some() {
            self.duplicate_selected_group([0.0; 3], true);
            return;
        }
        if self.selected_explicit_entity().is_none() {
            return;
        }
        self.duplicate_selected();
        self.start_move_selected(None);
    }

    /// Modal transform mouse/confirm handling (called while a session is active).
    fn transform_modal_ui(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        aspect: f32,
    ) {
        if let Some(snapshot) = self.group_transform_session.clone() {
            let pointer_pos = ui.input(|i| i.pointer.latest_pos());
            match snapshot.mode {
                TransformMode::Move => {
                    if let Some(pos) = pointer_pos {
                        if let Some(world) = self.world_from_pointer(
                            pos,
                            snapshot.cursor_start[1],
                            snapshot.cursor_start[2],
                        ) {
                            if let Some(s) = self.group_transform_session.as_mut() {
                                s.update_move(world);
                            }
                            self.apply_group_preview();
                        }
                    }
                }
                TransformMode::Rotate => {
                    let delta_x = ui.input(|i| i.pointer.delta().x);
                    let total = snapshot.rotate_dx + delta_x * 0.5;
                    let snapped = if self.snap.angle_active() {
                        snap_angle_deg(total, &self.snap)
                    } else {
                        total
                    };
                    if let Some(s) = self.group_transform_session.as_mut() {
                        s.update_rotate(snapped);
                    }
                    self.apply_group_preview();
                }
                TransformMode::Scale => {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    let drag_y = ui.input(|i| i.pointer.delta().y);
                    if scroll != 0.0 || drag_y != 0.0 {
                        self.transform_scale_factor *= (-scroll * 0.002 - drag_y * 0.01).exp();
                        let factor = self.transform_scale_factor;
                        if let Some(s) = self.group_transform_session.as_mut() {
                            s.update_scale_factor(factor);
                        }
                        self.apply_group_preview();
                    }
                }
            }
            if response.clicked_by(egui::PointerButton::Primary) {
                self.finish_group_transform(true);
            } else if response.clicked_by(egui::PointerButton::Secondary) {
                self.finish_group_transform(false);
            }
            let _ = aspect;
            return;
        }
        let Some(snapshot) = self.transform_session.clone() else {
            return;
        };
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        match snapshot.mode {
            TransformMode::Move => {
                if let Some(pos) = pointer_pos {
                    if let Some(world) = self.world_from_pointer(
                        pos,
                        snapshot.original.position[1],
                        snapshot.original.position[2],
                    ) {
                        if let Some(s) = self.transform_session.as_mut() {
                            s.update_move(world);
                        }
                        self.apply_transform_preview();
                    }
                }
            }
            TransformMode::Rotate => {
                let delta_x = ui.input(|i| i.pointer.delta().x);
                let total = snapshot.rotate_dx + delta_x * 0.5;
                if let Some(s) = self.transform_session.as_mut() {
                    s.update_rotate(total);
                }
                self.apply_transform_preview();
            }
            TransformMode::Scale => {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                let drag_y = ui.input(|i| i.pointer.delta().y);
                if scroll != 0.0 || drag_y != 0.0 {
                    self.transform_scale_factor *= (-scroll * 0.002 - drag_y * 0.01).exp();
                    let factor = self.transform_scale_factor;
                    if let Some(s) = self.transform_session.as_mut() {
                        s.update_scale_factor(factor);
                    }
                    self.apply_transform_preview();
                }
            }
        }
        if response.clicked_by(egui::PointerButton::Primary) {
            self.finish_transform(true);
        } else if response.clicked_by(egui::PointerButton::Secondary) {
            self.finish_transform(false);
        }
        let _ = aspect;
    }

    fn rebuild_sim_from_scenario(&mut self) -> bool {
        match self.scenario.build() {
            Ok(sim) => {
                self.sim = sim;
                self.transport.clear_accumulator();
                self.step_history.clear();
                self.reset_game_session();
                self.door_swing.clear();
                self.rebuild_frame_data();
                true
            }
            Err(err) => {
                self.set_status(format!("scenario build failed: {err}"), true);
                false
            }
        }
    }

    fn transport_run(&mut self) {
        if editor_run_action(self.scene_play) == RunAction::LaunchPlayWindow {
            self.launch_game_window();
            return;
        }
        self.transport.run();
    }

    fn stop_play_child(&mut self) {
        if let Some(mut child) = self.play_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Silently reap a finished play-window child so a stale handle is never
    /// treated as running; returns its exit status when it just finished.
    fn reap_play_child(&mut self) -> Option<std::process::ExitStatus> {
        if let Some(child) = self.play_child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                self.play_child = None;
                eprintln!("[play] child exited: {status}");
                return Some(status);
            }
        }
        None
    }

    /// Game sub-mode `▶ Run`: spawn this binary's clean play window with the
    /// current game scene (saved path, or a temp scenario+sidecar pair when the
    /// editor has unsaved scenario/game-config edits).
    fn launch_game_window(&mut self) {
        // Run while a child is still tracked respawns cleanly: the old play
        // window is closed and a fresh one is launched for the current scene.
        self.stop_play_child();
        let dirty = self.is_dirty() || self.game_config_dirty;
        let config = self.game_config.as_ref().map(|(_, c)| c);
        let path = match resolve_play_scenario(
            &self.scenario,
            self.save_path.as_deref(),
            config,
            dirty,
            std::path::Path::new(PLAY_TEMP_DIR),
        ) {
            Ok(path) => path,
            Err(err) => {
                self.set_status(format!("play window failed: {err}"), true);
                return;
            }
        };
        let exe = match play::resolve_current_play_exe() {
            Ok(exe) => exe,
            Err(err) => {
                self.set_status(format!("play window failed: {err}"), true);
                return;
            }
        };
        let mut cmd = play_command(&exe, &path);
        // Capture child output so launch/runtime errors are diagnosable and
        // report the pid in the editor status line.
        let log_path = std::path::Path::new(PLAY_CHILD_LOG);
        let _ = std::fs::create_dir_all(log_path.parent().unwrap_or(std::path::Path::new("/tmp/opencode")));
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .ok();
        if let Some(file) = log_file {
            if let Ok(err_copy) = file.try_clone() {
                cmd.stdout(std::process::Stdio::from(file));
                cmd.stderr(std::process::Stdio::from(err_copy));
            }
        }
        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id();
                eprintln!(
                    "[play] launched exe={} scenario={} pid={}",
                    exe.display(),
                    path.display(),
                    pid
                );
                self.play_child = Some(child);
                self.set_status(
                    format!("game window launched · pid {pid} · {}", path.display()),
                    false,
                );
            }
            Err(err) => {
                eprintln!("[play] spawn failed exe={} err={err}", exe.display());
                self.set_status(format!("play window launch failed: {err}"), true);
            }
        }
    }

    fn transport_pause(&mut self) {
        if self.scene_play.is_game() {
            return;
        }
        self.transport.pause();
    }

    fn snapshot_scene_slot(&self) -> SceneSlot {
        SceneSlot {
            scenario: self.scenario.clone(),
            save_path: self.save_path.clone(),
            baseline: self.baseline.clone(),
            sim: self.sim.clone(),
            transport: self.transport.clone(),
            edits: self.edits.clone(),
            undo_stack: self.undo_stack.clone(),
            redo_stack: self.redo_stack.clone(),
            selected: self.selected,
            step_history: self.step_history.clone(),
            game_runtime: self.game_runtime.clone(),
            game_config: self.game_config.clone(),
            game_config_dirty: self.game_config_dirty,
            game_config_error: self.game_config_error.clone(),
        }
    }

    fn install_scene_slot(&mut self, slot: SceneSlot) {
        self.scenario = slot.scenario;
        self.save_path = slot.save_path;
        self.baseline = slot.baseline;
        self.sim = slot.sim;
        self.transport = slot.transport;
        self.edits = slot.edits;
        self.undo_stack = slot.undo_stack;
        self.redo_stack = slot.redo_stack;
        self.transform_undo_base = None;
        self.drag_undo_base = None;
        self.right_tab = RightTab::Mode;
        self.marquee = None;
        self.viewport_press = None;
        self.selected = slot.selected;
        self.selected_group = None;
        self.multi_selected.clear();
        self.group_transform_session = None;
        self.selected_bucket = None;
        self.location_pick_mode = false;
        self.sel_meta_for = None;
        self.step_history = slot.step_history;
        self.game_runtime = slot.game_runtime;
        self.game_config = slot.game_config;
        self.game_config_dirty = slot.game_config_dirty;
        self.game_config_error = slot.game_config_error;
        self.ui_seed = self.scenario.seed;
        self.ui_particle_count = total_entity_count(&self.scenario) as u32;
        self.camera = frame_scenario(&self.scenario);
        self.dragging_entity = None;
        self.camera_drag_suppressed = false;
        self.palette_spawn.cancel();
        self.transform_session = None;
        self.transform_scale_factor = 1.0;
        self.gizmo_drag = None;
        self.debug_open = false;
        self.door_swing.clear();
        self.rebuild_frame_data();
    }

    /// Request a Scene Editor sub-mode switch; dirty scenes prompt first.
    fn request_scene_play(&mut self, target: ScenePlayMode) {
        if target == self.scene_play {
            return;
        }
        if self.is_dirty() {
            self.pending_guard = Some(PendingGuard::SwitchScene(target));
        } else {
            self.scene_play = target;
        }
    }

    /// Window close request: true = proceed, false = keep open with prompt.
    fn on_close_requested(&mut self) -> bool {
        if self.allow_close {
            return true;
        }
        if self.is_dirty() {
            self.pending_guard = Some(PendingGuard::CloseWindow);
            false
        } else {
            self.allow_close = true;
            true
        }
    }

    fn confirm_guard(&mut self, choice: GuardChoice, ctx: Option<&egui::Context>) {
        let Some(pending) = self.pending_guard.clone() else {
            return;
        };
        match choice {
            GuardChoice::Cancel => {
                self.pending_guard = None;
                self.set_status("cancelled · unsaved changes kept", false);
                return;
            }
            GuardChoice::Save => {
                self.save_scenario();
                if self.is_dirty() {
                    // Save failed (no path / error): keep the prompt open.
                    self.pending_guard = Some(pending);
                    return;
                }
            }
            GuardChoice::Discard => {}
        }
        self.pending_guard = None;
        match pending {
            PendingGuard::SwitchScene(target) => {
                if self.scene_play != target {
                    let previous = self.scene_play;
                    self.scene_play = target;
                    self.switch_scene_play(previous);
                }
            }
            PendingGuard::CloseWindow => {
                self.allow_close = true;
                if let Some(ctx) = ctx {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn unsaved_guard_ui(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_guard.clone() else {
            return;
        };
        let what = match pending {
            PendingGuard::SwitchScene(ScenePlayMode::Simulation) => "Switch to Simulation",
            PendingGuard::SwitchScene(ScenePlayMode::Game) => "Switch to Game",
            PendingGuard::CloseWindow => "Close window",
        };
        let mut action = None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("{what} · unsaved changes")).strong().color(TEXT));
                ui.label(
                    RichText::new("Save changes before continuing?")
                        .size(11.5)
                        .color(MUTED),
                );
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        action = Some(GuardChoice::Save);
                    }
                    if ui.button("Discard").clicked() {
                        action = Some(GuardChoice::Discard);
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(GuardChoice::Cancel);
                    }
                });
            });
        if let Some(choice) = action {
            self.confirm_guard(choice, Some(ctx));
        }
    }

    /// Switch between Simulation and Game scenes: stash the leaving sub-mode's
    /// live state (including unsaved edits) and restore/load the target's own
    /// scene (Simulation default assets_playground, Game default game_demo+sidecar).
    fn switch_scene_play(&mut self, previous: ScenePlayMode) {
        if self.transform_active() {
            self.finish_active_transform(false);
        }
        let leaving = self.snapshot_scene_slot();
        self.scene_shelf.stash(previous, leaving);
        let incoming = self.scene_shelf.take_or_fresh(self.scene_play);
        self.install_scene_slot(incoming);
        let label = if self.scene_play.is_game() {
            "Game"
        } else {
            "Simulation"
        };
        self.set_status(format!("switched to {label} scene"), false);
    }

    fn reset_game_session(&mut self) {
        if let GameRuntime::Loaded(session) = &mut self.game_runtime {
            session.reset();
        }
    }

    /// Rebuild the game session from the edited config draft; invalid edits
    /// keep the previous session and show the validation error inline.
    fn apply_game_config_draft(&mut self) {
        let Some(config) = self.game_config.as_ref().map(|(_, c)| c.clone()) else {
            return;
        };
        match engine_game::GameSession::new(config, &self.scenario) {
            Ok(session) => {
                self.game_runtime = GameRuntime::Loaded(session);
                self.game_config_error = None;
                self.game_config_dirty = true;
                self.transport.clear_accumulator();
                self.set_status("game config applied", false);
            }
            Err(err) => {
                self.game_config_error = Some(err.to_string());
            }
        }
    }

    fn save_game_config(&mut self) {
        let Some((path, config)) = self.game_config.as_ref() else {
            return;
        };
        match config.to_toml_string() {
            Ok(text) => match std::fs::write(path, text) {
                Ok(()) => {
                    self.game_config_dirty = false;
                    let msg = format!("game config saved: {}", path.display());
                    self.set_status(msg, false);
                }
                Err(err) => self.set_status(format!("game config save failed: {err}"), true),
            },
            Err(err) => self.set_status(format!("game config serialize failed: {err}"), true),
        }
    }

    /// `GAME` right-panel section: sidecar controls (keys/impulses/plane) and
    /// objective (center/radius/max_steps), editable with live validation.
    fn game_section_ui(&mut self, ui: &mut egui::Ui) {
        let (hud, loaded) = game_hud_line(
            &self.game_runtime,
            self.sim.tick(),
            self.transport.is_running(),
            self.transport.state() == TransportState::Paused,
        );
        let hud_rt = RichText::new(hud).size(12.0).monospace();
        ui.label(if loaded {
            hud_rt.color(TEXT)
        } else if matches!(self.game_runtime, GameRuntime::Error(_)) {
            style::error_text(hud_rt)
        } else {
            hud_rt.color(MUTED)
        });
        if ui
            .selectable_label(self.controls_open, "Controls")
            .on_hover_text("show controls from game config")
            .clicked()
        {
            self.controls_open = !self.controls_open;
        }
        if self.controls_open {
            let cfg = match &self.game_runtime {
                GameRuntime::Loaded(session) => Some(session.controls().clone()),
                _ => None,
            };
            if let Some(cfg) = cfg {
                egui::Grid::new("editor_controls_grid")
                    .num_columns(2)
                    .spacing([12.0, 3.0])
                    .show(ui, |ui| {
                        for (label, key) in control_binding_rows(&cfg) {
                            stat_row(ui, &label, key);
                        }
                    });
            }
        }

        let mut changed = false;
        let mut save_clicked = false;
        let mut reload_clicked = false;
        if let Some((path, config)) = self.game_config.as_mut() {
            ui.label(
                RichText::new(format!("file: {}", path.display()))
                    .size(11.0)
                    .color(MUTED),
            );
            for (label, value) in format_game_config_lines(config)
                .into_iter()
                .take(1)
            {
                ui.label(
                    RichText::new(format!("{label}: {value}"))
                        .size(11.0)
                        .color(MUTED),
                );
            }
            let keys = &mut config.controls.keys;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("keys").size(11.0).color(MUTED));
                for (label, field) in [
                    ("L", &mut keys.left),
                    ("R", &mut keys.right),
                    ("F", &mut keys.forward),
                    ("B", &mut keys.back),
                    ("J", &mut keys.jump),
                ] {
                    ui.label(RichText::new(label).size(10.5).color(MUTED));
                    if ui
                        .add(egui::TextEdit::singleline(field).desired_width(42.0))
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("impulses").size(11.0).color(MUTED));
                if ui
                    .add(
                        egui::DragValue::new(&mut config.controls.move_impulse)
                            .speed(0.05)
                            .prefix("move "),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut config.controls.jump_impulse)
                            .speed(0.05)
                            .prefix("jump "),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("plane").size(11.0).color(MUTED));
                for plane in [engine_game::MovePlane::Xz, engine_game::MovePlane::Xy] {
                    let label = plane.as_str().to_uppercase();
                    if ui
                        .selectable_value(&mut config.controls.move_plane, plane, label)
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
            match config.objective.as_mut() {
                Some(obj) => {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("objective {}", obj.kind.as_str()))
                                .size(11.0)
                                .color(MUTED),
                        );
                        if ui
                            .add(
                                egui::DragValue::new(&mut obj.radius)
                                    .speed(0.01)
                                    .range(0.01..=100.0)
                                    .prefix("r "),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        let mut limited = obj.has_max_steps();
                        if ui.checkbox(&mut limited, "max_steps").changed() {
                            obj.max_steps = if limited {
                                120
                            } else {
                                engine_game::NO_MAX_STEPS
                            };
                            changed = true;
                        }
                        if limited {
                            if ui
                                .add(
                                    egui::DragValue::new(&mut obj.max_steps)
                                        .speed(1.0)
                                        .range(1..=1_000_000),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        } else {
                            ui.label(RichText::new("no limit").size(11.0).color(MUTED));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("center").size(11.0).color(MUTED));
                        for (i, c) in obj.center.iter_mut().enumerate() {
                            if ui
                                .add(
                                    egui::DragValue::new(c)
                                        .speed(0.01)
                                        .prefix(["x ", "y ", "z "][i]),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("objective: none").size(11.0).color(MUTED));
                }
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.game_config_dirty, egui::Button::new("Save"))
                    .on_hover_text("write game config to sidecar")
                    .clicked()
                {
                    save_clicked = true;
                }
                if ui
                    .button("Reload")
                    .on_hover_text("discard edits and reload sidecar")
                    .clicked()
                {
                    reload_clicked = true;
                }
            });
        }
        if reload_clicked {
            self.game_config = load_game_config(self.save_path.as_deref());
            self.game_config_dirty = false;
            self.game_config_error = None;
            changed = true;
        }
        if changed {
            self.apply_game_config_draft();
        }
        if save_clicked {
            self.save_game_config();
        }
        if let Some(err) = &self.game_config_error {
            ui.label(
                RichText::new(format!("config error: {err}"))
                    .size(11.0)
                    .color(Color32::from_rgb(0xEF, 0x5B, 0x5B)),
            );
        }
    }

    fn transport_stop(&mut self) {
        if self.scene_play.is_game() {
            self.stop_play_child();
            self.step_history.clear();
            self.reset_game_session();
            let _ = reset_sim(&self.scenario, &mut self.sim);
            self.rebuild_frame_data();
            self.set_status("game window stopped", false);
            return;
        }
        self.step_history.clear();
        self.reset_game_session();
        match self.transport.stop_and_reset(&mut self.sim, &self.scenario) {
            Ok(()) => {
                self.rebuild_frame_data();
                self.set_status("stopped", false);
            }
            Err(err) => self.set_status(format!("scenario build failed: {err}"), true),
        }
    }

    fn transport_step(&mut self) {
        // Game sub-mode has no inline transport: gameplay runs in the play
        // window; Simulation keeps the in-editor Step.
        if self.scene_play.is_game() || !self.transport.can_step() {
            return;
        }
        let state = self.sim.capture_state();
        let started = Instant::now();
        if self.transport.step(&mut self.sim) {
            self.step_history.push_state(state);
            self.rebuild_frame_data();
            self.perf_pending_sim_ms += started.elapsed().as_secs_f32() * 1000.0;
            self.perf_pending_steps = self.perf_pending_steps.saturating_add(1);
        }
    }

    /// Restore the previous fixed step from the captured-state history.
    fn transport_step_back(&mut self) {
        if self.transport.state() != TransportState::Paused {
            return;
        }
        if self.step_history.is_empty() {
            self.set_status("step back: no history", true);
            return;
        }
        let Some(state) = self.step_history.pop_state() else {
            return;
        };
        let tick = state.tick();
        self.sim.restore_state(&state);
        self.transport.clear_accumulator();
        self.rebuild_frame_data();
        self.set_status(format!("step back → tick {tick}"), false);
    }

    fn transport_reset(&mut self) {
        self.step_history.clear();
        self.reset_game_session();
        match reset_sim(&self.scenario, &mut self.sim) {
            Ok(()) => {
                self.transport.clear_accumulator();
                self.rebuild_frame_data();
                self.set_status("simulation reset from scenario", false);
            }
            Err(err) => self.set_status(format!("scenario build failed: {err}"), true),
        }
    }

    /// Shared palette buttons: click spawns at origin, drag past threshold into
    /// the viewport spawns at cursor. Active kind is highlighted (yellow + INK).
    fn palette_items_ui(&mut self, ui: &mut egui::Ui, button_height: f32) {
        use crate::MUTED;
        use egui::RichText;
        let catalog = palette::build_default_catalog(&self.scenario);
        let kinds: std::collections::BTreeMap<String, crate::editor::PaletteKind> =
            palette_kinds(&self.scenario)
                .into_iter()
                .map(|k| (k.name.clone(), k))
                .collect();
        let mut open_path: Option<PathBuf> = None;
        let pointer = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| [p.x, p.y]);
        // In scene: kinds present in this scenario, with search; spawn/drag only.
        let in_scene = palette::in_scene_entries(&self.scenario, &catalog);
        ui.label(
            RichText::new(format!("IN SCENE ({})", in_scene.len()))
                .size(10.5)
                .strong()
                .color(crate::PURPLE),
        );
        // > 4 in-scene kinds: search + cap at 4 visible rows (scrollable);
        // <= 4 kinds: just the rows, no search/scroll chrome.
        let in_scene_cap = palette_scroll_max_height(in_scene.len());
        if in_scene_cap.is_some() {
            ui.add(
                egui::TextEdit::singleline(&mut self.palette_query)
                    .hint_text("search in scene")
                    .desired_width(f32::INFINITY),
            );
        }
        let filtered = palette::filter_in_scene(&in_scene, &self.palette_query);
        if filtered.is_empty() {
            ui.label(RichText::new("no matches").size(10.5).color(MUTED));
        }
        let mut draw_scene_entries = |ui: &mut egui::Ui, open_path: &mut Option<PathBuf>| {
            for entry in &filtered {
                self.palette_entry_row(
                    ui,
                    entry,
                    kinds.get(&entry.kind),
                    pointer,
                    button_height,
                    &catalog,
                    open_path,
                    palette::IN_SCENE_SHOWS_PATH_BUTTON,
                );
            }
        };
        if let Some(h) = in_scene_cap {
            egui::ScrollArea::vertical()
                .id_salt("palette_in_scene_scroll")
                .max_height(h)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| draw_scene_entries(ui, &mut open_path));
        } else {
            draw_scene_entries(ui, &mut open_path);
        }
        if palette::PALETTE_SECTION_DIVIDER {
            ui.add_space(4.0);
            ui.separator();
        }
        // Assets path: the manifest can hold hundreds of assets, so do NOT list
        // them as add buttons here; one large folder button opens the assets
        // directory (spawn controls above only cover kinds in this scene).
        let rest = palette::not_in_scene_entries(&self.scenario, &catalog);
        // Count manifest assets (41), not palette kinds: the folder holds the
        // asset files regardless of how many kinds a scenario binds.
        let asset_count = catalog.asset_dirs.len();
        ui.label(
            RichText::new(format!("ASSETS PATH ({asset_count})"))
                .size(10.5)
                .strong()
                .color(crate::PURPLE),
        );
        ui.label(
            RichText::new(format!(
                "{} palette kinds not in this scene · browse files in the folder",
                rest.len()
            ))
            .size(9.0)
            .color(MUTED),
        );
        ui.add_space(2.0);
        if palette_assets_folder_button(ui, asset_count).clicked() {
            open_path = Some(catalog.assets_root.clone());
        }
        if let Some(path) = open_path {
            self.open_palette_path(path);
        }
    }

    fn palette_entry_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &PaletteEntry,
        kind: Option<&crate::editor::PaletteKind>,
        pointer: Option<[f32; 2]>,
        button_height: f32,
        catalog: &PaletteCatalog,
        open_path: &mut Option<PathBuf>,
        allow_path: bool,
    ) {
        use egui::RichText;
        let Some(kind) = kind else { return };
        let active = self.active_palette_kind.as_deref() == Some(kind.name.as_str())
            || self.palette_spawn.active_kind() == Some(kind.name.as_str());
        let label = if active {
            format!("● {}", kind.name)
        } else {
            format!("+ {}", kind.name)
        };
        let text = RichText::new(label).strong().color(TEXT);
        let row = ui.horizontal(|ui| {
            let open_w = 24.0;
            let main_w = if allow_path {
                (ui.available_width() - open_w - 4.0).max(40.0)
            } else {
                ui.available_width().max(40.0)
            };
            let mut button = egui::Button::new(text)
                .sense(egui::Sense::click_and_drag())
                .min_size(egui::vec2(main_w, button_height));
            if active {
                button = button
                    .fill(style::ACTIVE_FILL)
                    .stroke(egui::Stroke::new(1.0, YELLOW));
            }
            let resp = ui.add(button).on_hover_text(format!(
                "{} · shape {} · default size {:.3}, speed {:.2}",
                kind.blurb, entry.shape, kind.default_size, kind.default_speed
            ));
            if resp.is_pointer_button_down_on() {
                if self
                    .palette_spawn
                    .active_kind()
                    .is_some_and(|active| active != kind.name)
                {
                    self.palette_spawn.cancel();
                }
                if self.palette_spawn.is_idle() {
                    if let Some(pos) = pointer {
                        self.active_palette_kind = Some(kind.name.clone());
                        self.palette_spawn.press(&kind.name, pos);
                    }
                }
            }
            if resp.clicked() {
                if self
                    .palette_spawn
                    .active_kind()
                    .is_some_and(|active| active != kind.name)
                {
                    self.palette_spawn.cancel();
                }
                if self.palette_spawn.is_idle() {
                    self.palette_spawn
                        .press(&kind.name, pointer.unwrap_or([0.0, 0.0]));
                }
                let outcome = self.palette_spawn.release(ReleasePlace::OnPalette);
                self.palette_spawn.cancel();
                if let Some(placement) = outcome.resolve([0.0, 0.0, 0.0]) {
                    self.active_palette_kind = Some(placement.kind.clone());
                    self.spawn_entity(&placement.kind, placement.position);
                }
            }
            if allow_path
                && ui
                    .add(egui::Button::new("↗").min_size(egui::vec2(open_w, button_height)))
                    .on_hover_text("open asset folder")
                    .clicked()
            {
                *open_path = Some(palette::entry_open_path(entry, catalog));
            }
        });
        let _ = row;
        if let Some(asset) = &entry.asset {
            ui.label(
                RichText::new(format!("  {asset}"))
                    .size(9.5)
                    .color(MUTED),
            );
        }
    }

    fn open_palette_path(&mut self, path: PathBuf) {
        let cmd = palette::open_path_command(&path);
        let label = cmd.args.first().cloned().unwrap_or_default();
        match cmd
            .to_command()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => self.set_status(format!("opened {label}"), false),
            Err(err) => self.set_status(format!("open failed: {err}"), true),
        }
    }

    fn first_kind_name(&self) -> String {
        self.scenario
            .effective_kinds()
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| "particle".to_owned())
    }

    /// Spawn a new explicit scenario entity at `position` and select it.
    fn spawn_entity(&mut self, kind: &str, position: [f32; 3]) {
        let before = self.history_entry();
        match crate::spawn::add_spawned_entity(&mut self.scenario, kind, position) {
            Ok((id, position)) => {
                self.push_undo(before);
                self.edits.record(EntityEdit::Spawn {
                    id,
                    kind: kind.to_owned(),
                    position,
                });
                self.select_single_entity(Some(id));
                if self.rebuild_sim_from_scenario() {
                    self.set_status(
                        format!("spawned {kind} #{id} at [{:.2}, {:.2}, {:.2}]", position[0], position[1], position[2]),
                        false,
                    );
                }
            }
            Err(err) => self.set_status(format!("spawn failed: {err}"), true),
        }
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(e) = self.nearest_entity(id).cloned() else {
            return;
        };
        if !e.explicit {
            self.set_status(
                format!(
                    "entity #{id} is read-only (spawn rule); Duplicate copies it to an explicit entity"
                ),
                true,
            );
            return;
        }
        let before = self.history_entry();
        match self.scenario.remove_entity(id as usize) {
            Ok(removed) => {
                self.push_undo(before);
                self.edits.record(EntityEdit::Delete {
                    id,
                    kind: removed.kind,
                });
                self.selected = None;
                self.selected_group = None;
                self.multi_selected.clear();
                self.dragging_entity = None;
                if self.rebuild_sim_from_scenario() {
                    self.set_status(format!("deleted explicit entity #{id}"), false);
                }
            }
            Err(err) => self.set_status(format!("delete failed: {err}"), true),
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(e) = self.selected.and_then(|id| self.nearest_entity(id)).cloned() else {
            return;
        };
        let position = clamp_to_scenario(
            &self.scenario,
            e.size,
            [
                e.position[0] + 0.12,
                e.position[1],
                e.position[2] + 0.12,
            ],
        );
        let before = self.history_entry();
        match self.scenario.add_entity(e.kind.clone(), position) {
            Ok(idx) => {
                self.push_undo(before);
                // Copy the live velocity/size so the duplicate looks like the original.
                self.scenario.entities[idx].velocity = Some(e.velocity);
                let kind_def = self.scenario.effective_kinds().get(&e.kind).cloned();
                if let Some(def) = kind_def {
                    if def.params.contains_key("size") {
                        let _ = self.scenario.set_entity_param(idx, "size", e.size);
                    }
                    if def.params.contains_key("speed") {
                        let _ = self.scenario.set_entity_param(idx, "speed", e.speed);
                    }
                }
                let id = idx as u32;
                self.scenario.entities[idx].rotation = e.rotation;
                self.edits.record(EntityEdit::Spawn {
                    id,
                    kind: e.kind.clone(),
                    position,
                });
                self.select_single_entity(Some(id));
                self.active_palette_kind = Some(e.kind.clone());
                if self.rebuild_sim_from_scenario() {
                    self.set_status(format!("duplicated entity #{} → explicit #{id}", e.id), false);
                }
            }
            Err(err) => self.set_status(format!("duplicate failed: {err}"), true),
        }
    }

    /// Move an explicit entity in the scenario and rebuild the live sim.
    fn move_explicit_entity(&mut self, id: u32, position: [f32; 3]) -> bool {
        let Some(e) = self.nearest_entity(id).cloned() else {
            return false;
        };
        if !e.explicit {
            return false;
        }
        let position = clamp_to_scenario(&self.scenario, e.size, position);
        match self.scenario.move_entity(id as usize, position) {
            Ok(()) => {
                self.edits.record(EntityEdit::Move { id, position });
                self.rebuild_sim_from_scenario()
            }
            Err(err) => {
                self.set_status(format!("move failed: {err}"), true);
                false
            }
        }
    }

    /// Edit one scenario kind parameter on an explicit entity and rebuild.
    fn apply_entity_param(&mut self, id: u32, name: &str, value: f32) {
        let before = self.history_entry();
        match self.scenario.set_entity_param(id as usize, name, value) {
            Ok(()) => {
                self.push_undo(before);
                self.edits.record(EntityEdit::Param {
                    id,
                    name: name.to_owned(),
                    value,
                });
                if self.rebuild_sim_from_scenario() {
                    self.set_status(format!("entity #{id} {name} = {value:.3}"), false);
                }
            }
            Err(err) => self.set_status(format!("param edit failed: {err}"), true),
        }
    }

    /// Clone -> validate/build -> commit a scenario mutation. Invalid edits are
    /// discarded and the error is shown in the status line (never panics).
    fn commit_scenario(
        &mut self,
        change: EntityEdit,
        mutate: impl FnOnce(&mut Scenario),
    ) -> bool {
        let mut next = self.scenario.clone();
        let before = self.history_entry();
        mutate(&mut next);
        match next.build() {
            Ok(sim) => {
                self.push_undo(before);
                self.scenario = next;
                self.sim = sim;
                self.transport.clear_accumulator();
                self.edits.record(change);
                self.rebuild_frame_data();
                true
            }
            Err(err) => {
                self.set_status(format!("edit rejected: {err}"), true);
                false
            }
        }
    }

    fn edit_spawn_rule(&mut self, index: usize, label: &str, mutate: impl FnOnce(&mut SpawnRule)) {
        if index >= self.scenario.spawn_rules.len() {
            return;
        }
        if self.commit_scenario(
            EntityEdit::SpawnRule {
                index,
                change: label.to_owned(),
            },
            |s| mutate(&mut s.spawn_rules[index]),
        ) {
            self.ui_particle_count = total_entity_count(&self.scenario) as u32;
            self.set_status(format!("spawn rule #{index} {label}"), false);
        }
    }

    fn add_rule(&mut self) {
        let index = self.scenario.spawn_rules.len();
        let kind = self.first_kind_name();
        if self.commit_scenario(
            EntityEdit::SpawnRule {
                index,
                change: "add".to_owned(),
            },
            |s| {
                add_spawn_rule(s, &kind);
            },
        ) {
            self.ui_particle_count = total_entity_count(&self.scenario) as u32;
            self.set_status(format!("added spawn rule #{index} ({kind} ×16)"), false);
        }
    }

    fn duplicate_rule(&mut self, index: usize) {
        let new_index = self.scenario.spawn_rules.len();
        if self.scenario.spawn_rules.get(index).is_none() {
            return;
        }
        if self.commit_scenario(
            EntityEdit::SpawnRule {
                index: new_index,
                change: "duplicate".to_owned(),
            },
            |s| {
                duplicate_spawn_rule(s, index);
            },
        ) {
            self.ui_particle_count = total_entity_count(&self.scenario) as u32;
            self.set_status(format!("duplicated spawn rule #{index} → #{new_index}"), false);
        }
    }

    fn remove_rule(&mut self, index: usize) {
        if self.scenario.spawn_rules.get(index).is_none() {
            return;
        }
        if self.commit_scenario(
            EntityEdit::SpawnRule {
                index,
                change: "remove".to_owned(),
            },
            |s| {
                remove_spawn_rule(s, index);
            },
        ) {
            self.ui_particle_count = total_entity_count(&self.scenario) as u32;
            self.selected = None;
            self.set_status(format!("removed spawn rule #{index}"), false);
        }
    }

    fn save_scenario(&mut self) {
        let Some(path) = self.save_path.clone() else {
            self.set_status(
                "no scenario file path (loaded from memory); cannot save",
                true,
            );
            return;
        };
        match self.scenario.save(&path) {
            Ok(()) => {
                self.baseline = self.scenario.clone();
                self.edits.clear();
                self.set_status(
                    format!(
                        "saved {} ({} entities, seed {})",
                        path.display(),
                        total_entity_count(&self.scenario),
                        self.scenario.seed
                    ),
                    false,
                );
            }
            Err(err) => self.set_status(format!("save failed: {err}"), true),
        }
    }

    /// Save As: validate a `.toml` path, write the full scenario there, and
    /// make it the loaded path for subsequent Save/Revert. Keeps undo history
    /// (like Save); clears the dirty baseline and edit log on success.
    pub(crate) fn save_scenario_as(&mut self, raw_path: &str) -> bool {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            self.set_status("save as: path is empty", true);
            return false;
        }
        let path = PathBuf::from(trimmed);
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
        if !ext_ok {
            self.set_status(format!("save as: path must end with .toml ({trimmed})"), true);
            return false;
        }
        if path.is_dir() {
            self.set_status(format!("save as: path is a directory ({trimmed})"), true);
            return false;
        }
        match self.scenario.save(&path) {
            Ok(()) => {
                self.save_path = Some(path.clone());
                self.save_as_open = false;
                self.save_as_path = path.display().to_string();
                self.baseline = self.scenario.clone();
                self.edits.clear();
                self.set_status(
                    format!(
                        "saved as {} ({} entities, seed {})",
                        path.display(),
                        total_entity_count(&self.scenario),
                        self.scenario.seed
                    ),
                    false,
                );
                true
            }
            Err(err) => {
                self.set_status(format!("save as failed: {err}"), true);
                false
            }
        }
    }

    fn revert_edits(&mut self) {
        self.scenario = self.baseline.clone();
        self.edits.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.transform_undo_base = None;
        self.drag_undo_base = None;
        self.gizmo_drag = None;
        self.selected = None;
        self.dragging_entity = None;
        self.ui_seed = self.scenario.seed;
        self.ui_particle_count = total_entity_count(&self.scenario) as u32;
        if self.rebuild_sim_from_scenario() {
            self.set_status("reverted to last loaded/saved scenario", false);
        }
    }

    fn apply_seed_and_count(&mut self) {
        let target = (self.ui_particle_count as usize).clamp(1, MAX_ENTITIES as usize);
        let old = self.scenario.clone();
        let before = self.history_entry();
        self.scenario.seed = self.ui_seed;
        let explicit = self.scenario.entities.len();
        let spawned_target = target.saturating_sub(explicit);
        if spawned_target == 0 {
            self.scenario.spawn_rules.clear();
        } else if self.scenario.spawn_rules.is_empty() {
            let kind = self.first_kind_name();
            let rule = default_spawn_rule(&kind, spawned_target as u32, &self.scenario);
            self.scenario.spawn_rules.push(rule);
        } else {
            let current: usize = self.scenario.spawn_rules.iter().map(|r| r.count as usize).sum();
            let mut remaining = spawned_target as i64 - current as i64;
            while remaining != 0 {
                let Some(last) = self.scenario.spawn_rules.last() else {
                    let kind = self.first_kind_name();
                    let rule = default_spawn_rule(&kind, remaining as u32, &self.scenario);
                    self.scenario.spawn_rules.push(rule);
                    break;
                };
                let new_count = last.count as i64 + remaining;
                if new_count >= 1 && new_count <= MAX_ENTITIES as i64 {
                    self.scenario.spawn_rules.last_mut().unwrap().count = new_count as u32;
                    remaining = 0;
                } else if new_count > 0 {
                    let add = MAX_ENTITIES as i64 - last.count as i64;
                    self.scenario.spawn_rules.last_mut().unwrap().count = MAX_ENTITIES;
                    remaining -= add;
                } else {
                    remaining = new_count;
                    self.scenario.spawn_rules.pop();
                }
            }
        }
        if let Err(err) = self.scenario.build() {
            self.scenario = old;
            self.set_status(format!("seed/count rejected: {err}"), true);
            return;
        }
        self.selected = None;
        self.dragging_entity = None;
        self.push_undo(before);
        if self.rebuild_sim_from_scenario() {
            self.set_status(
                format!(
                    "applied seed {} · {} entities",
                    self.scenario.seed,
                    total_entity_count(&self.scenario)
                ),
                false,
            );
        }
    }

    /// One viewport pointer frame: reliable select-on-press, drag threshold,
    /// marquee, camera drag/wheel and click (real egui Response event path).
    fn viewport_pointer_frame(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        response: &egui::Response,
        aspect: f32,
        eff_interaction: InteractionMode,
    ) {
        // Reliable selection + drag threshold: a primary press in Edit mode
        // picks/selects the entity under the cursor immediately (never acting
        // on the previously selected entity); a drag is armed only after the
        // pointer moves past VIEWPORT_DRAG_THRESHOLD_PX.
        if ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ui.input(|i| i.pointer.press_origin()) {
                if rect.contains(pos) {
                    let entity_hit = if eff_interaction == InteractionMode::Edit {
                        let uv = Self::cursor_uv(rect, pos);
                        self.pick_entity_at_pixels(rect, aspect, uv)
                    } else {
                        None
                    };
                    // Gizmo handles win over the currently selected entity/group
                    // (so clicking/dragging a handle never changes selection),
                    // but a press on a different entity selects that entity.
                    let gizmo_hit = if eff_interaction == InteractionMode::Edit {
                        match entity_hit {
                            Some((id, _)) if !self.highlighted_entity_ids().contains(&id) => None,
                            _ => self.gizmo_hit_at(rect, aspect, pos),
                        }
                    } else {
                        None
                    };
                    let hit = if gizmo_hit.is_none() { entity_hit } else { None };
                    if eff_interaction == InteractionMode::Edit {
                        if gizmo_hit.is_some() {
                            // Gizmo handle press never changes selection.
                            self.camera_drag_suppressed = true;
                        } else if let Some((id, _)) = hit {
                            self.select_single_entity(Some(id));
                            self.camera_drag_suppressed = true;
                        } else {
                            self.camera_drag_suppressed = false;
                        }
                    }
                    let shift_now = ui.input(|i| i.modifiers.shift);
                    self.viewport_press = Some(ViewportPress {
                        start: pos,
                        shift: shift_now,
                        hit,
                        gizmo: gizmo_hit,
                        started: false,
                    });
                }
            }
        }
        let mut arm: Option<(egui::Pos2, bool, Option<(u32, bool)>, Option<TransformAxis>)> = None;
        if let (Some(p), Some(cur)) = (
            self.viewport_press.as_mut(),
            ui.input(|i| i.pointer.latest_pos()),
        ) {
            if !p.started && cur.distance(p.start) >= VIEWPORT_DRAG_THRESHOLD_PX {
                p.started = true;
                arm = Some((p.start, p.shift, p.hit, p.gizmo));
            }
        }
        if let Some((start, shift_down, hit, gizmo_axis)) = arm {
            if eff_interaction == InteractionMode::Edit {
                if let Some(axis) = gizmo_axis {
                    if self.begin_gizmo_drag(axis, start, rect, aspect) {
                        self.camera_drag_suppressed = true;
                    }
                } else if marquee_drag_start(eff_interaction, hit) {
                    let _ = shift_down;
                    self.marquee = Some(Marquee {
                        start,
                        current: start,
                    });
                    self.camera_drag_suppressed = true;
                } else if let Some((id, explicit)) = hit {
                    if let Some(entity) = self.entities.iter().find(|e| e.id == id).cloned() {
                        self.camera_drag_suppressed = true;
                        if explicit {
                            self.select_single_entity(Some(id));
                            self.drag_undo_base = Some(self.history_entry());
                            let uv = Self::cursor_uv(rect, start);
                            let world = self
                                .drag_point(aspect, uv, entity.position[1])
                                .unwrap_or(entity.position);
                            self.dragging_entity = Some(EntityDrag {
                                id: entity.id,
                                plane_y: entity.position[1],
                                grab_offset: [
                                    entity.position[0] - world[0],
                                    entity.position[1] - world[1],
                                    entity.position[2] - world[2],
                                ],
                            });
                            if self.transport.is_running() {
                                self.transport.pause();
                            }
                        } else {
                            self.set_status(
                                format!("entity #{id} is read-only (spawn rule)"),
                                true,
                            );
                        }
                    }
                }
            }
        }

        let entity_dragging = self.dragging_entity.is_some()
            || self.gizmo_drag.is_some()
            || self.camera_drag_suppressed
            || self.marquee.is_some();
        let shift = ui.input(|i| i.modifiers.shift);
        let delta = response.drag_delta();
        if !entity_dragging && !self.transform_active() && self.palette_spawn.is_idle() {
            // Scene Editor camera drags work in both 3D and 2D: right-drag
            // orbits (2D: pans the schematic, its view gesture), Shift+right
            // and middle-drag pan; left-drag is reserved for entity edit
            // selection/drag (legacy empty-background 3D drag follows the
            // Orbit/Pan toggle below). Secondary drag is never a context menu:
            // the viewport has no context-menu handler and primary clicks are
            // handled separately, so RMB never selects/opens menus.
            let rmb = response.dragged_by(egui::PointerButton::Secondary);
            let mmb = response.dragged_by(egui::PointerButton::Middle);
            let primary = response.dragged_by(egui::PointerButton::Primary);
            let button = if rmb {
                Some(DragButton::Secondary)
            } else if mmb {
                Some(DragButton::Middle)
            } else if primary {
                Some(DragButton::Primary)
            } else {
                None
            };
            if let Some(button) = button {
                apply_camera_drag(
                    &mut self.camera,
                    self.view_mode,
                    camera_drag_action(button, shift),
                    [delta.x, delta.y],
                    rect.height(),
                );
            }
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    match self.view_mode {
                        ViewMode::View3D => self.camera.zoom(scroll),
                        ViewMode::View2D => self.camera.zoom_2d(scroll),
                    }
                }
            }
        }

        if let Some(m) = self.marquee.as_mut() {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                m.current = p;
            }
        }
        // Active entity drag: project the cursor onto the drag plane
        // (horizontal plane through the entity in 3D, XY plane in 2D) and
        // record the new position in the edit log.
        if let Some(drag) = self.dragging_entity {
            if response.dragged_by(egui::PointerButton::Primary) {
                let pos = ui
                    .input(|i| i.pointer.latest_pos())
                    .or_else(|| response.interact_pointer_pos());
                if let Some(pos) = pos {
                    let uv = Self::cursor_uv(rect, pos);
                    if let Some(world) = self.drag_point(aspect, uv, drag.plane_y) {
                        let new_pos = [
                            world[0] + drag.grab_offset[0],
                            world[1] + drag.grab_offset[1],
                            world[2] + drag.grab_offset[2],
                        ];
                        self.apply_drag_to(drag.id, new_pos);
                    }
                }
            }
        }
        if self.gizmo_drag.is_some()
            && ui.input(|i| i.pointer.primary_down())
            && response.dragged_by(egui::PointerButton::Primary)
        {
            let pos = ui
                .input(|i| i.pointer.latest_pos())
                .or_else(|| response.interact_pointer_pos());
            if let Some(pos) = pos {
                let uv = Self::cursor_uv(rect, pos);
                self.update_gizmo_drag(uv, aspect);
            }
        }
        let mut suppress_click = false;
        if response.drag_stopped_by(egui::PointerButton::Primary)
            || !ui.input(|i| i.pointer.primary_down())
        {
            if let Some(m) = self.marquee.take() {
                let sel_rect = egui::Rect::from_two_pos(m.start, m.current);
                let hits = self.marquee_hit_ids(rect, aspect, sel_rect);
                self.apply_marquee_selection(&hits);
            }
            let had_gizmo_press = self.viewport_press.and_then(|p| p.gizmo).is_some();
            if self.gizmo_drag.is_some() {
                self.finish_gizmo_drag(true);
            }
            if had_gizmo_press {
                // Clicking a gizmo handle (or a tiny drag under threshold)
                // never deselects or changes the selection.
                suppress_click = true;
            }
            self.dragging_entity = None;
            self.viewport_press = None;
            self.camera_drag_suppressed = false;
            if let Some(base) = self.drag_undo_base.take() {
                if self.scenario != base.scenario {
                    self.push_undo(base);
                }
            }
        }

        if response.clicked() && !suppress_click {
            if let Some(pos) = response.interact_pointer_pos() {
                let hit = if eff_interaction == InteractionMode::Edit {
                    let uv = Self::cursor_uv(rect, pos);
                    self.pick_entity_at_pixels(rect, aspect, uv).map(|(id, _)| id)
                } else {
                    None
                };
                let picked = click_selection(eff_interaction, hit, self.selected);
                self.select_single_entity(picked);
            }
        }

    }

    /// Map a screen position inside `rect` to a normalised viewport cursor.
    fn cursor_uv(rect: egui::Rect, pos: egui::Pos2) -> [f32; 2] {
        [
            ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
            ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
        ]
    }

    /// World point under the cursor on the spawn plane: horizontal ground plane
    /// (y = 0) in 3D, XY plane (z = 0) in 2D.
    fn spawn_point(&self, rect: egui::Rect, aspect: f32, pos: egui::Pos2) -> Option<[f32; 3]> {
        let uv = Self::cursor_uv(rect, pos);
        match self.view_mode {
            ViewMode::View3D => self.camera.hit_horizontal_plane(aspect, uv, 0.0),
            ViewMode::View2D => Some(self.camera.cursor_to_world_2d(aspect, uv, 0.0)),
        }
    }

    /// World point under the cursor on an entity's drag plane.
    fn drag_point(&self, aspect: f32, uv: [f32; 2], plane_y: f32) -> Option<[f32; 3]> {
        match self.view_mode {
            ViewMode::View3D => self.camera.hit_horizontal_plane(aspect, uv, plane_y),
            ViewMode::View2D => {
                Some(self.camera.cursor_to_world_2d(aspect, uv, plane_y))
            }
        }
    }

    fn reset_camera(&mut self) {
        self.camera = frame_scenario(&self.scenario);
    }

    /// Scenario-level settings: seed, fixed_dt, and entity totals.
    fn scenario_settings_ui(&mut self, ui: &mut egui::Ui) {
        let mut seed = self.scenario.seed;
        let seed_resp = ui.add(egui::DragValue::new(&mut seed).prefix("seed "));
        if seed_resp.changed() && seed != self.scenario.seed {
            let old = self.scenario.seed;
            if !self.commit_scenario(
                EntityEdit::Setting {
                    name: "seed".to_owned(),
                },
                |s| s.seed = seed,
            ) {
                let _ = old;
            } else {
                self.ui_seed = self.scenario.seed;
                self.set_status(format!("seed = {seed}"), false);
            }
        }
        let mut fixed_dt = self.scenario.fixed_dt;
        let dt_resp = ui.add(
            egui::DragValue::new(&mut fixed_dt)
                .range(0.0001..=1.0)
                .speed(0.001)
                .max_decimals(4)
                .prefix("fixed_dt "),
        );
        if dt_resp.changed() && (fixed_dt - self.scenario.fixed_dt).abs() > 1.0e-9 {
            if self.commit_scenario(
                EntityEdit::Setting {
                    name: "fixed_dt".to_owned(),
                },
                |s| s.fixed_dt = fixed_dt,
            ) {
                self.set_status(format!("fixed_dt = {fixed_dt:.4} s"), false);
            } else {
                self.set_status(
                    format!(
                        "fixed_dt rejected (must be in (0, 1]); kept {:.4} s",
                        self.scenario.fixed_dt
                    ),
                    true,
                );
            }
        }
        let mut half_extent = self.scenario.half_extent;
        let half_resp = ui.add(
            egui::DragValue::new(&mut half_extent)
                .range(0.001..=engine_core::scenario::MAX_HALF_EXTENT)
                .speed(0.05)
                .max_decimals(3)
                .prefix("half_extent "),
        );
        if half_resp.changed() && (half_extent - self.scenario.half_extent).abs() > 1.0e-6 {
            if self.commit_scenario(
                EntityEdit::Setting {
                    name: "half_extent".to_owned(),
                },
                |s| s.half_extent = half_extent,
            ) {
                self.set_status(format!("half_extent = {half_extent:.3}"), false);
            }
        }
        let explicit = self.scenario.entities.len();
        let total = total_entity_count(&self.scenario);
        ui.label(
            RichText::new(format!(
                "entities: {total} = {explicit} explicit + {} spawned",
                total - explicit
            ))
            .size(11.5)
            .color(TEXT),
        );
        ui.label(
            RichText::new(format!(
                "kinds: {}",
                self.scenario
                    .effective_kinds()
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
            .size(11.0)
            .color(MUTED),
        );
    }

    /// Parked tools section (right panel, last accordion).
    fn not_in_development_ui(&mut self, ui: &mut egui::Ui) {
        self.spawn_rules_ui(ui);
    }

    /// Bulk spawn-rule editor: one card per `[[spawn]]` rule.
    fn spawn_rules_ui(&mut self, ui: &mut egui::Ui) {
        if ui.button("+ Add spawn rule").clicked() {
            self.add_rule();
        }
        let kinds: Vec<String> = self.scenario.effective_kinds().keys().cloned().collect();
        let rule_count = self.scenario.spawn_rules.len();
        if rule_count == 0 {
            ui.label(RichText::new("none").size(11.5).color(MUTED));
        }
        let mut pending_remove: Option<usize> = None;
        let mut pending_duplicate: Option<usize> = None;
        for i in 0..rule_count {
            let rule = self.scenario.spawn_rules[i].clone();
            let rule_card = egui::Frame::new()
                .fill(RAISED)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .inner_margin(egui::Margin::same(8))
                .corner_radius(8.0);
            rule_card.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("rule #{i} · {}", rule.kind))
                            .size(12.0)
                            .strong()
                            .color(TEXT),
                    );
                    if ui.small_button("Dup").clicked() {
                        pending_duplicate = Some(i);
                    }
                    if ui.small_button("Remove").clicked() {
                        pending_remove = Some(i);
                    }
                });

                // Kind
                let mut kind_sel = rule.kind.clone();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("kind").size(11.0).color(MUTED));
                    egui::ComboBox::from_id_salt(format!("rule_kind_{i}"))
                        .selected_text(kind_sel.clone())
                        .show_ui(ui, |ui| {
                            for k in &kinds {
                                ui.selectable_value(&mut kind_sel, k.clone(), k);
                            }
                        });
                });
                if kind_sel != rule.kind {
                    let kind_sel = kind_sel.clone();
                    self.edit_spawn_rule(i, "kind", |r| r.kind = kind_sel);
                }

                // Count
                let mut count = rule.count;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("count").size(11.0).color(MUTED));
                    let resp = ui.add(
                        egui::DragValue::new(&mut count).range(1..=MAX_SPAWN_COUNT),
                    );
                    if resp.changed() && count != rule.count {
                        self.edit_spawn_rule(i, "count", |r| r.count = count);
                    }
                });

                // Distribution
                let mut distribution = rule.distribution;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("distribution").size(11.0).color(MUTED));
                    egui::ComboBox::from_id_salt(format!("rule_dist_{i}"))
                        .selected_text(match distribution {
                            Distribution::Uniform => "uniform",
                            Distribution::Grid => "grid",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut distribution,
                                Distribution::Uniform,
                                "uniform",
                            );
                            ui.selectable_value(&mut distribution, Distribution::Grid, "grid");
                        });
                });
                if distribution != rule.distribution {
                    self.edit_spawn_rule(i, "distribution", |r| {
                        r.distribution = distribution
                    });
                }

                // Region shape + center/half-extents or plane fields
                let is_box = matches!(rule.region, Region::Box { .. });
                let mut shape_box = is_box;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("region").size(11.0).color(MUTED));
                    ui.selectable_value(&mut shape_box, true, "box");
                    ui.selectable_value(&mut shape_box, false, "plane");
                });
                if shape_box != is_box {
                    let new_region = if shape_box {
                        let (center, half) = region_parts(&rule.region);
                        box_region_from_parts(center, half)
                    } else {
                        plane_on_axis(&rule.region, Axis::Y)
                    };
                    self.edit_spawn_rule(i, "region shape", |r| r.region = new_region);
                } else {
                    let (center, half) = region_parts(&rule.region);
                    match &rule.region {
                        Region::Box { .. } => {
                            let mut c = center;
                            let mut h = half;
                            let max_half = self.scenario.half_extent.max(0.001);
                            let mut changed = false;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("center").size(11.0).color(MUTED));
                                for (axis, value) in c.iter_mut().enumerate() {
                                    let resp = ui.add(
                                        egui::DragValue::new(value)
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix(["x ", "y ", "z "][axis]),
                                    );
                                    changed |= resp.changed();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("half").size(11.0).color(MUTED));
                                for (axis, value) in h.iter_mut().enumerate() {
                                    let resp = ui.add(
                                        egui::DragValue::new(value)
                                            .range(0.0..=max_half)
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix(["hx ", "hy ", "hz "][axis]),
                                    );
                                    changed |= resp.changed();
                                }
                            });
                            if changed {
                                let region = box_region_from_parts(c, h);
                                self.edit_spawn_rule(i, "region", |r| r.region = region);
                            }
                        }
                        Region::Plane { axis, at, u, v } => {
                            let mut axis_sel = *axis;
                            let mut at_value = *at;
                            let mut u_span = *u;
                            let mut v_span = *v;
                            let mut changed = false;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("axis").size(11.0).color(MUTED));
                                egui::ComboBox::from_id_salt(format!("rule_axis_{i}"))
                                    .selected_text(axis_label(axis_sel))
                                    .show_ui(ui, |ui| {
                                        for candidate in [Axis::X, Axis::Y, Axis::Z] {
                                            ui.selectable_value(
                                                &mut axis_sel,
                                                candidate,
                                                axis_label(candidate),
                                            );
                                        }
                                    });
                                let resp = ui.add(
                                    egui::DragValue::new(&mut at_value)
                                        .speed(0.01)
                                        .max_decimals(3)
                                        .prefix("at "),
                                );
                                changed |= resp.changed();
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("u").size(11.0).color(MUTED));
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut u_span[0])
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix("lo "),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut u_span[1])
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix("hi "),
                                    )
                                    .changed();
                                ui.label(RichText::new("v").size(11.0).color(MUTED));
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut v_span[0])
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix("lo "),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut v_span[1])
                                            .speed(0.01)
                                            .max_decimals(3)
                                            .prefix("hi "),
                                    )
                                    .changed();
                            });
                            if axis_sel != *axis {
                                let region = plane_on_axis(&rule.region, axis_sel);
                                self.edit_spawn_rule(i, "axis", |r| r.region = region);
                            } else if changed {
                                let region = plane_region(axis_sel, at_value, u_span, v_span);
                                self.edit_spawn_rule(i, "region", |r| r.region = region);
                            }
                        }
                    }
                }

                // Parameter overrides (default / fixed / range)
                if let Some(def) = self.scenario.effective_kinds().get(&rule.kind).cloned() {
                    let names: Vec<String> = def.params.keys().cloned().collect();
                    for pname in names {
                        let pdef = &def.params[&pname];
                        let current = rule.overrides.get(&pname).cloned();
                        let mut mode = match &current {
                            None => 0usize,
                            Some(ParamRange::Fixed(_)) => 1,
                            Some(ParamRange::Range { .. }) => 2,
                        };
                        let (mut lo, mut hi) = match &current {
                            Some(ParamRange::Fixed(v)) => (*v, *v),
                            Some(ParamRange::Range { min, max }) => (*min, *max),
                            None => (pdef.default, pdef.default),
                        };
                        let mut changed = false;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{pname}"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                            egui::ComboBox::from_id_salt(format!("rule_ovr_{i}_{pname}"))
                                .selected_text(["default", "fixed", "range"][mode])
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut mode, 0, "default");
                                    ui.selectable_value(&mut mode, 1, "fixed");
                                    ui.selectable_value(&mut mode, 2, "range");
                                });
                            match mode {
                                0 => {}
                                1 => {
                                    changed |= ui
                                        .add(
                                            egui::DragValue::new(&mut lo)
                                                .range(pdef.min..=pdef.max)
                                                .speed(0.005)
                                                .max_decimals(3),
                                        )
                                        .changed();
                                }
                                _ => {
                                    changed |= ui
                                        .add(
                                            egui::DragValue::new(&mut lo)
                                                .range(pdef.min..=pdef.max)
                                                .speed(0.005)
                                                .max_decimals(3)
                                                .prefix("min "),
                                        )
                                        .changed();
                                    changed |= ui
                                        .add(
                                            egui::DragValue::new(&mut hi)
                                                .range(pdef.min..=pdef.max)
                                                .speed(0.005)
                                                .max_decimals(3)
                                                .prefix("max "),
                                        )
                                        .changed();
                                }
                            }
                        });
                        let mode_changed = match (&current, mode) {
                            (None, 0) => false,
                            (Some(ParamRange::Fixed(_)), 1) => false,
                            (Some(ParamRange::Range { .. }), 2) => false,
                            _ => true,
                        };
                        if changed || mode_changed {
                            let new_override = match mode {
                                0 => None,
                                1 => Some(ParamRange::Fixed(lo)),
                                _ => Some(ParamRange::Range { min: lo, max: hi }),
                            };
                            let pname = pname.clone();
                            self.edit_spawn_rule(i, &format!("override {pname}"), |r| {
                                match new_override {
                                    Some(value) => {
                                        r.overrides.insert(pname.clone(), value);
                                    }
                                    None => {
                                        r.overrides.remove(&pname);
                                    }
                                }
                            });
                        }
                    }
                }
            });
        }
        if let Some(i) = pending_duplicate {
            self.duplicate_rule(i);
        }
        if let Some(i) = pending_remove {
            self.remove_rule(i);
        }
    }

    /// Left outliner panel for Scene Editor: explicit entities, palette, spawn rules.
    fn entity_meta_map(&self) -> EntityMetaMap {
        let mut map = EntityMetaMap::new();
        for e in &self.entities {
            if e.explicit {
                let name = self
                    .scenario
                    .entities
                    .get(e.id as usize)
                    .and_then(|d| d.name.clone())
                    .unwrap_or_default();
                let tags = self
                    .scenario
                    .entities
                    .get(e.id as usize)
                    .map(|d| d.tags.clone())
                    .unwrap_or_default();
                map.insert(e.id, (name, tags));
            }
        }
        map
    }

    fn set_entity_name_ui(&mut self, id: u32, raw: String) {
        let trimmed = raw.trim().to_string();
        let name = if trimmed.is_empty() { None } else { Some(trimmed.clone()) };
        if self.commit_scenario_try(
            EntityEdit::Meta {
                id,
                change: format!("name = {}", name.as_deref().unwrap_or("(none)")),
            },
            |s| s.set_entity_name(id as usize, name.as_deref()),
        ) {
            self.set_status(format!("name set on #{id}"), false);
        }
    }

    fn set_entity_tags_ui(&mut self, id: u32, tags: Vec<String>) {
        let label = tags.join(", ");
        if self.commit_scenario_try(
            EntityEdit::Meta {
                id,
                change: format!("tags = [{label}]"),
            },
            |s| s.set_entity_tags(id as usize, tags.clone()),
        ) {
            self.set_status(format!("tags set on #{id}"), false);
        }
    }

    fn scene_outliner_ui(&mut self, ui: &mut egui::Ui) {
        use egui::RichText;

        ui.label(
            RichText::new(OBJECTS_TITLE)
                .size(16.0)
                .strong()
                .color(PURPLE_SOFT),
        );
        ui.label(
            RichText::new(format!(
                "{} explicit · {} total",
                self.scenario.entities.len(),
                total_entity_count(&self.scenario)
            ))
            .size(11.0)
            .color(MUTED),
        );
        ui.add_space(4.0);
        ui.separator();
        if let Some((scope, kind)) = self.selected_bucket.clone() {
            self.type_browser_ui(ui, scope, &kind);
        } else {
            self.objects_tree_ui(ui);
        }
        ui.add_space(4.0);
        ui.separator();
        section_label(ui, "ADD / PALETTE", PURPLE);
        self.palette_items_ui(ui, 24.0);
        let mut parked_open = self.left_not_in_development_open;
        if section_toggle(ui, "Not in development yet", &mut parked_open, PURPLE_SOFT) {
            ui.label(RichText::new("parked tools").size(11.0).color(MUTED));
        }
        self.left_not_in_development_open = parked_open;
    }

    fn objects_tree_ui(&mut self, ui: &mut egui::Ui) {
        use egui::RichText;
        let tree = build_outliner_tree(&self.scenario, &self.entities);
        let meta = self.entity_meta_map();
        let query = self.outliner_query.clone();
        let mut pick_entity: Option<u32> = None;
        let mut toggle_multi: Option<u32> = None;
        let mut pick_group: Option<usize> = None;
        let mut toggle_collapse: Option<String> = None;
        let mut open_bucket: Option<(BucketScope, String)> = None;
        // Filter group / ungrouped ids by the search query first (buckets are
        // built afterwards so group+bucket behaviour stays workable).
        let filtered_groups: Vec<(usize, String, usize, Vec<ContainerRow>)> = tree
            .groups
            .iter()
            .filter_map(|node| {
                let ids = filter_outliner_ids(&node.members, &self.entities, &meta, &query);
                if !query.trim().is_empty() && ids.is_empty() {
                    return None;
                }
                let rows = rows_with_scope(
                    container_rows(&ids, &self.entities),
                    BucketScope::Group(node.index),
                );
                Some((node.index, node.name.clone(), ids.len(), rows))
            })
            .collect();
        let mut ids = tree.ungrouped.clone();
        ids.extend(self.entities.iter().filter(|e| !e.explicit).map(|e| e.id));
        let ungrouped_ids = filter_outliner_ids(&ids, &self.entities, &meta, &query);
        let ungrouped_rows = container_rows(&ungrouped_ids, &self.entities);
        // Visible row count for the 4-row cap: group headers + expanded member
        // rows + ungrouped rows (what the list actually draws).
        let total_rows: usize = filtered_groups
            .iter()
            .map(|(_, name, _, rows)| {
                1 + if self.collapsed_groups.contains(name) { 0 } else { rows.len() }
            })
            .sum::<usize>()
            + ungrouped_rows.len();
        // > 4 rows: show search + cap the list at 4 visible rows (scrollable).
        // <= 4 rows: just the rows, no search/scroll chrome.
        let capped = list_scroll_max_height(total_rows);
        if capped.is_some() {
            ui.add(
                egui::TextEdit::singleline(&mut self.outliner_query)
                    .hint_text("search objects (name / kind / #id / tag)")
                    .desired_width(f32::INFINITY),
            );
        }
        let no_groups = filtered_groups.is_empty();
        let heading = if tree.groups.is_empty() { "OBJECTS" } else { "UNGROUPED" };
        // No groups (the common case): keep the heading outside the scroll
        // area so the 4-row cap shows exactly 4 object rows.
        if no_groups {
            section_label(ui, heading, PURPLE);
            if ungrouped_rows.is_empty() {
                ui.label(
                    RichText::new(if query.trim().is_empty() { "none" } else { "no matches" })
                        .size(11.0)
                        .color(MUTED),
                );
            }
        }
        let mut draw_list = |ui: &mut egui::Ui| {
            if !filtered_groups.is_empty() {
                section_label(ui, "GROUPS", PURPLE);
                for (idx, name, member_count, rows) in &filtered_groups {
                    let collapsed = self.collapsed_groups.contains(name);
                    ui.horizontal(|ui| {
                        let arrow = if collapsed { "▸" } else { "▾" };
                        if ui
                            .add(egui::Button::new(RichText::new(arrow).size(11.0)).frame(false))
                            .on_hover_text("collapse/expand group")
                            .clicked()
                        {
                            toggle_collapse = Some(name.clone());
                        }
                        let label = format!("{name} ({member_count})");
                        let selected = self.selected_group == Some(*idx);
                        if ui
                            .selectable_label(
                                selected,
                                RichText::new(label).size(12.0).strong().monospace(),
                            )
                            .clicked()
                        {
                            pick_group = Some(*idx);
                        }
                    });
                    if !collapsed {
                        for row in rows {
                            let row_label_text = row.bucket_label();
                            match row {
                                ContainerRow::Bucket { kind, scope, .. } => {
                                    let text = row_label_text;
                                    ui.horizontal(|ui| {
                                        ui.add_space(16.0);
                                        if ui
                                            .selectable_label(
                                                false,
                                                RichText::new(format!("▸ {text}"))
                                                    .size(11.5)
                                                    .color(PURPLE_SOFT),
                                            )
                                            .on_hover_text("browse type")
                                            .clicked()
                                        {
                                            open_bucket = Some((scope.clone(), kind.clone()));
                                        }
                                    });
                                }
                                ContainerRow::Entity(id) => {
                                    if let Some(e) = self.entities.iter().find(|e| e.id == *id) {
                                        ui.horizontal(|ui| {
                                            ui.add_space(16.0);
                                            let sel = self.selected == Some(e.id)
                                                || self.multi_selected.contains(&e.id);
                                            let name = meta.get(&e.id).map(|m| m.0.as_str());
                                            if ui
                                                .selectable_label(
                                                    sel,
                                                    RichText::new(entity_label_named(e, name))
                                                        .size(11.5)
                                                        .monospace(),
                                                )
                                                .clicked()
                                            {
                                                if ui.input(|i| i.modifiers.ctrl) {
                                                    toggle_multi = Some(e.id);
                                                } else {
                                                    pick_entity = Some(e.id);
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                ui.add_space(2.0);
            }
            if !no_groups {
                section_label(ui, heading, PURPLE);
                if ungrouped_rows.is_empty() {
                    ui.label(
                        RichText::new(if query.trim().is_empty() { "none" } else { "no matches" })
                            .size(11.0)
                            .color(MUTED),
                    );
                }
            }
            for row in &ungrouped_rows {
                let row_label_text = row.bucket_label();
                match row {
                    ContainerRow::Bucket { kind, scope, .. } => {
                        let text = row_label_text;
                        let active = self
                            .selected_bucket
                            .as_ref()
                            .is_some_and(|(_, k)| *k == *kind);
                        if ui
                            .selectable_label(
                                active,
                                RichText::new(format!("▸ {text}"))
                                    .size(12.0)
                                    .monospace()
                                    .color(PURPLE_SOFT),
                            )
                            .on_hover_text("browse type")
                            .clicked()
                        {
                            open_bucket = Some((scope.clone(), kind.clone()));
                        }
                    }
                    ContainerRow::Entity(id) => {
                        if let Some(e) = self.entities.iter().find(|e| e.id == *id) {
                            let sel = self.selected == Some(e.id)
                                || self.multi_selected.contains(&e.id);
                            let name = meta.get(&e.id).map(|m| m.0.as_str());
                            if ui
                                .selectable_label(
                                    sel,
                                    RichText::new(entity_label_named(e, name))
                                        .size(12.0)
                                        .monospace(),
                                )
                                .on_hover_text(format!(
                                    "pos ({:+.2}, {:+.2}, {:+.2}) · size {:.3} · speed {:.2}",
                                    e.position[0], e.position[1], e.position[2], e.size, e.speed
                                ))
                                .clicked()
                            {
                                if ui.input(|i| i.modifiers.ctrl) {
                                    toggle_multi = Some(e.id);
                                } else {
                                    pick_entity = Some(e.id);
                                }
                            }
                        }
                    }
                }
            }
        };
        let mut scroll = egui::ScrollArea::vertical().id_salt("outliner_entities");
        if let Some(h) = capped {
            // With groups the GROUPS/UNGROUPED labels scroll too, so add a
            // heading allowance; without groups the heading is outside and the
            // cap is exactly 4 object rows.
            let max_h = if no_groups { h } else { h + 26.0 };
            scroll = scroll
                .max_height(max_h)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        }
        if !(no_groups && ungrouped_rows.is_empty()) {
            scroll.show(ui, |ui| draw_list(ui));
        }
        if let Some(name) = toggle_collapse {
            if !self.collapsed_groups.remove(&name) {
                self.collapsed_groups.insert(name);
            }
        }
        if let Some(index) = pick_group {
            self.select_group(index);
            self.dragging_entity = None;
        }
        if let Some(id) = pick_entity {
            self.select_single_entity(Some(id));
            self.dragging_entity = None;
        }
        if let Some(id) = toggle_multi {
            self.toggle_multi_entity(id);
        }
        if let Some((scope, kind)) = open_bucket {
            self.selected_bucket = Some((scope, kind));
            self.selected = None;
            self.selected_group = None;
            self.multi_selected.clear();
            self.bucket_filters = TypeFilters::default();
        }
        ui.add_space(4.0);
        let can_act = self.selected.is_some() || self.selected_group.is_some();
        let can_ungroup = self.selected_group.is_some();
        match outliner_actions_ui(ui, can_act, can_ungroup) {
            Some(OutlinerAction::Duplicate) => {
                if self.selected_group.is_some() {
                    self.duplicate_selected_group([0.2, 0.0, 0.0], false);
                } else {
                    self.duplicate_selected();
                }
            }
            Some(OutlinerAction::Delete) => {
                if self.selected_group.is_some() {
                    self.delete_selected_group();
                } else {
                    self.delete_selected();
                }
            }
            Some(OutlinerAction::Ungroup) => self.ungroup_selected(),
            None => {}
        }
    }

    fn type_browser_ui(&mut self, ui: &mut egui::Ui, scope: BucketScope, kind: &str) {
        use egui::RichText;
        let ids = bucket_member_ids(scope, kind, &self.scenario, &self.entities);
        let meta = self.entity_meta_map();
        let carried = match &self.game_runtime {
            GameRuntime::Loaded(session) => Some(session.carried_entity()).flatten(),
            _ => None,
        };
        let items = browser_entities(&self.entities, &ids, Some(&self.sim), carried, &meta);
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("×").on_hover_text("back to tree").clicked() {
                back = true;
            }
            ui.label(RichText::new(format!("{kind} · type")).size(13.0).strong().color(PURPLE_SOFT));
        });
        if back {
            self.selected_bucket = None;
            return;
        }
        // Search + filters.
        ui.add(
            egui::TextEdit::singleline(&mut self.bucket_filters.search)
                .hint_text("search id / name / tags")
                .desired_width(f32::INFINITY),
        );
        let tags = available_tags(&items);
        if !tags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("tags").size(10.5).color(MUTED));
                for t in tags {
                    let mut on = self.bucket_filters.tags.contains(&t);
                    if ui.selectable_label(on, RichText::new(&t).size(10.5)).clicked() {
                        on = !on;
                        if on {
                            self.bucket_filters.tags.insert(t);
                        } else {
                            self.bucket_filters.tags.remove(&t);
                        }
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("states").size(10.5).color(MUTED));
            for st in ObjectState::ALL {
                let mut on = self.bucket_filters.states.contains(&st);
                if ui.selectable_label(on, RichText::new(st.label()).size(10.5)).clicked() {
                    on = !on;
                    if on {
                        self.bucket_filters.states.insert(st);
                    } else {
                        self.bucket_filters.states.remove(&st);
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let pick_label = if self.location_pick_mode { "Picking… (Esc)" } else { "Pick location" };
            if ui.selectable_label(self.location_pick_mode, pick_label).clicked() {
                self.location_pick_mode = !self.location_pick_mode;
                if self.location_pick_mode {
                    self.set_status("pick location: click ground in viewport · Esc cancel", false);
                }
            }
            ui.label(RichText::new("radius").size(10.5).color(MUTED));
            ui.add(
                egui::DragValue::new(&mut self.bucket_filters.pick_radius)
                    .speed(0.05)
                    .range(0.0..=100.0)
                    .prefix("r "),
            );
            let player = self.entities.iter().find(|e| e.kind == "player").map(|e| e.position);
            if let Some(p) = player {
                if ui.small_button("Near player").clicked() {
                    apply_location_pick(&mut self.bucket_filters, p);
                    if self.bucket_filters.pick_radius <= 0.0 {
                        self.bucket_filters.pick_radius = DEFAULT_PICK_RADIUS;
                    }
                    self.bucket_filters.sort = ObjectSort::Distance;
                }
            }
        });
        if let Some(pt) = self.bucket_filters.pick_point {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button(format!(
                        "● [{:.2}, {:.2}, {:.2}] · r {:.2} ×",
                        pt[0], pt[1], pt[2], self.bucket_filters.pick_radius
                    ))
                    .on_hover_text("clear picked location")
                    .clicked()
                {
                    clear_location_pick(&mut self.bucket_filters);
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("size").size(10.5).color(MUTED));
            ui.add(egui::DragValue::new(&mut self.bucket_filters.size_min).speed(0.01).range(0.0..=100.0).prefix("≥ "));
            ui.add(egui::DragValue::new(&mut self.bucket_filters.size_max).speed(0.01).range(0.0..=100.0).prefix("≤ "));
            ui.label(RichText::new("sort").size(10.5).color(MUTED));
            ui.selectable_value(&mut self.bucket_filters.sort, ObjectSort::Id, "id");
            ui.selectable_value(&mut self.bucket_filters.sort, ObjectSort::Distance, "distance");
            if self.bucket_filters.sort == ObjectSort::Distance {
                if let Some(p) = self.entities.iter().find(|e| e.kind == "player").map(|e| e.position) {
                    if self.bucket_filters.pick_point.is_none() {
                        self.bucket_filters.sort_point = p;
                    }
                }
            }
            if ui.small_button("Clear").on_hover_text("clear filters").clicked() {
                let search = std::mem::take(&mut self.bucket_filters.search);
                self.bucket_filters = TypeFilters::default();
                self.bucket_filters.search = search;
                self.location_pick_mode = false;
            }
        });
        // Divider between filter controls and result list.
        if TYPE_BROWSER_RESULT_SEPARATOR {
            ui.separator();
        }
        let matches = apply_filters(&items, &self.bucket_filters);
        ui.label(
            RichText::new(format!("{} of {} match", matches.len(), items.len()))
                .size(10.5)
                .color(MUTED),
        );
        egui::ScrollArea::vertical()
            .id_salt("type_browser_rows")
            .max_height(180.0)
            .show(ui, |ui| {
                for id in &matches {
                    let Some(e) = self.entities.iter().find(|e| e.id == *id) else { continue };
                    let item = items.iter().find(|it| it.id == *id);
                    let name = meta.get(id).map(|m| m.0.as_str());
                    let mut label = entity_label_named(e, name);
                    if let Some(it) = item {
                        if let Some(dist) = pick_distance(it, &self.bucket_filters) {
                            label.push_str(&format!("  d={dist:.2}"));
                        }
                    }
                    if let Some(it) = item {
                        if !it.explicit {
                            label.push_str(" (generated · read-only)");
                        }
                    }
                    let selected = self.selected == Some(*id);
                    if ui
                        .selectable_label(selected, RichText::new(label).size(11.5).monospace())
                        .on_hover_text(format!(
                            "pos ({:+.2}, {:+.2}, {:+.2}) · size {:.3} · {}",
                            e.position[0],
                            e.position[1],
                            e.position[2],
                            e.size,
                            item.map(|i| i.state.label()).unwrap_or("")
                        ))
                        .clicked()
                    {
                        self.select_single_entity(Some(*id));
                        self.dragging_entity = None;
                    }
                    if let Some(it) = item {
                        if !it.tags.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(12.0);
                                for t in &it.tags {
                                    ui.label(
                                        RichText::new(t)
                                            .size(9.5)
                                            .color(PURPLE_SOFT)
                                            .background_color(RAISED),
                                    );
                                }
                            });
                        }
                    }
                }
            });
    }

    /// Bottom information strip for Scene Editor: Simulation | Data | Status/Log tabs.
    fn scene_bottom_ui(&mut self, ui: &mut egui::Ui) {
        use egui::RichText;

        ui.horizontal(|ui| {
            for (tab, label) in BottomTab::ALL {
                ui.selectable_value(&mut self.bottom_tab, tab, label);
            }
            ui.separator();
            let dirty = self.is_dirty();
            ui.label(
                RichText::new(format!(
                    "{} · {} entity(ies)",
                    if dirty { "dirty" } else { "clean" },
                    total_entity_count(&self.scenario)
                ))
                .size(10.5)
                .color(if dirty { style::ORANGE } else { MUTED }),
            );
            if self.scene_play.is_game() {
                ui.separator();
                let (hud, loaded) = game_hud_line(
                    &self.game_runtime,
                    self.sim.tick(),
                    self.transport.is_running(),
                    self.transport.state() == TransportState::Paused,
                );
                let rt = RichText::new(format!("game · {hud}")).size(10.5).monospace();
                ui.label(if loaded {
                    rt.color(TEXT)
                } else if matches!(self.game_runtime, GameRuntime::Error(_)) {
                    style::error_text(rt)
                } else {
                    rt.color(MUTED)
                });
            }
        });
        ui.separator();

        match self.bottom_tab {
            BottomTab::Simulation => {
                let stats = self.sim.stats();
                let explicit = self.scenario.entities.len();
                let total = total_entity_count(&self.scenario);
                let min_speed = self
                    .entities
                    .iter()
                    .map(|e| e.speed)
                    .fold(f32::INFINITY, f32::min);
                let speed = if self.entities.is_empty() {
                    "—".to_owned()
                } else {
                    format!(
                        "{:.3} / {:.3} / {:.3}",
                        min_speed, stats.mean_speed, stats.max_speed
                    )
                };
                let behaviors = kind_behaviors(&self.scenario)
                    .into_iter()
                    .map(|(kind, behavior)| format!("{kind} ({behavior})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.horizontal_wrapped(|ui| {
                    info_chip(ui, "tick", self.sim.tick().to_string());
                    info_chip(ui, "sim time", format!("{:.2} s", self.sim.time()));
                    info_chip(ui, "seed", self.scenario.seed.to_string());
                    info_chip(ui, "fixed timestep", format!("{:.4} s", self.scenario.fixed_dt));
                    info_chip(ui, "state hash", format!("{:016x}", self.sim.state_hash()));
                });
                ui.horizontal_wrapped(|ui| {
                    info_chip(
                        ui,
                        "entities",
                        format!(
                            "{total} ({explicit} placed + {} generated by spawn rules)",
                            total.saturating_sub(explicit)
                        ),
                    );
                    info_chip(ui, "speed (min / mean / max)", speed);
                    info_chip(
                        ui,
                        "kinds & behaviors",
                        if behaviors.is_empty() {
                            "—".to_owned()
                        } else {
                            behaviors
                        },
                    );
                });
            }
            BottomTab::Data => {
                use engine_data::RECORD_SCHEMA;
                let default_sample = engine_data::RecorderConfig::default().sample_every;
                ui.horizontal_wrapped(|ui| {
                    info_chip(ui, "record format", RECORD_SCHEMA);
                    info_chip(
                        ui,
                        "sampling",
                        format!(
                            "step 0, then every sample_every steps (default {default_sample} = every step)"
                        ),
                    );
                    info_chip(
                        ui,
                        "run contents",
                        "steps · source · tags · notes (manifest)",
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    info_chip(
                        ui,
                        "each step records",
                        "schema, step, tick (sim_tick), time, state_hash, mean_speed, max_speed, entity_count, entities[], events[], events_dropped, actions[]",
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    info_chip(
                        ui,
                        "each entity records",
                        "id, position (px, py, pz), velocity (vx, vy, vz), size, speed",
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    info_chip(
                        ui,
                        "runs folder",
                        format!(
                            "{} · per run: manifest.toml + data.jsonl",
                            self.data.root.join("runs").display()
                        ),
                    );
                    info_chip(
                        ui,
                        "datasets folder",
                        format!(
                            "{} · versioned manifests · JSONL/CSV export",
                            self.data.root.join("datasets").display()
                        ),
                    );
                });
            }
            BottomTab::Perf => {
                let p = &self.perf;
                let latest = p.latest;
                let steps = latest.map(|s| s.steps).unwrap_or(0);
                let entities = latest
                    .map(|s| s.entities)
                    .unwrap_or(self.entities.len());
                let explicit = latest
                    .map(|s| s.explicit)
                    .unwrap_or(self.scenario.entities.len());
                ui.horizontal_wrapped(|ui| {
                    info_chip(
                        ui,
                        "fps",
                        format!(
                            "{:.1} (avg {:.1} · min {:.1})",
                            p.fps.latest(),
                            p.fps.avg(),
                            p.fps.min()
                        ),
                    );
                    info_chip(
                        ui,
                        "frame ms",
                        format!(
                            "{:.2} (avg {:.2} · min {:.2} · max {:.2} · p95 {:.2})",
                            p.frame_ms.latest(),
                            p.frame_ms.avg(),
                            p.frame_ms.min(),
                            p.frame_ms.max(),
                            p.frame_ms.percentile(95.0)
                        ),
                    );
                    info_chip(
                        ui,
                        "sim ms",
                        format!("{:.2} (avg {:.2})", p.sim_ms.latest(), p.sim_ms.avg()),
                    );
                    info_chip(ui, "steps / frame", steps.to_string());
                    info_chip(
                        ui,
                        "ms / step",
                        format!(
                            "{:.3} (avg {:.3})",
                            latest.map(|s| s.step_ms).unwrap_or(0.0),
                            p.step_ms.avg()
                        ),
                    );
                    info_chip(
                        ui,
                        "ui/render ms",
                        format!(
                            "{:.2} (avg {:.2})",
                            latest.map(|s| s.ui_ms).unwrap_or(0.0),
                            p.ui_ms.avg()
                        ),
                    );
                    info_chip(ui, "entities", format!("{entities} ({explicit} explicit)"));
                    info_chip(ui, "window", format!("{} frames", p.frame_ms.len()));
                });
                let orange = egui::Color32::from_rgb(0xFF, 0x8A, 0x3D);
                ui.horizontal_wrapped(|ui| {
                    sparkline(ui, "fps", &p.fps, YELLOW);
                    sparkline(ui, "frame ms", &p.frame_ms, PURPLE_SOFT);
                    sparkline(ui, "sim ms", &p.sim_ms, orange);
                });
            }
            BottomTab::Status => {
                let explicit = self.scenario.entities.len();
                let total = total_entity_count(&self.scenario);
                let issues = self.scenario.validate();
                ui.horizontal_wrapped(|ui| {
                    let status_rt = RichText::new(format!("STATUS: {}", self.status)).size(12.0);
                    ui.label(if self.status_error {
                        style::error_text(status_rt)
                    } else {
                        status_rt.color(TEXT)
                    });
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "entities: {total} = {explicit} explicit + {} spawned",
                            total.saturating_sub(explicit)
                        ))
                        .size(11.5)
                        .color(TEXT),
                    );
                    ui.separator();
                    let dirty = self.is_dirty();
                    ui.label(
                        RichText::new(if dirty { "dirty" } else { "clean" })
                            .size(11.5)
                            .color(if dirty { style::ORANGE } else { MUTED }),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    if issues.is_empty() {
                        ui.label(RichText::new("validation: ok").size(11.0).color(TEXT));
                    } else {
                        let text = issues
                            .iter()
                            .take(3)
                            .map(|e| e.to_string())
                            .collect::<Vec<_>>()
                            .join("; ");
                        ui.label(style::error_text(RichText::new(format!(
                            "validation: {} issue(s): {text}",
                            issues.len()
                        ))
                        .size(11.0)));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "EDIT LOG ({} action(s))",
                            self.edits.edits().len()
                        ))
                        .size(11.0)
                        .strong()
                        .color(PURPLE),
                    );
                    if self.edits.edits().is_empty() {
                        ui.label(
                            RichText::new(
                                "no edits",
                            )
                            .size(11.0)
                            .color(MUTED),
                        );
                    } else {
                        let recent: Vec<String> = self
                            .edits
                            .edits()
                            .iter()
                            .rev()
                            .take(6)
                            .map(describe_edit)
                            .collect();
                        ui.label(
                            RichText::new(recent.join("  ·  "))
                                .size(11.0)
                                .monospace()
                                .color(MUTED),
                        );
                    }
                });
            }
        }
    }

    fn reset_right_panel_layout(&mut self, ctx: &egui::Context) {
        self.layout.set_controls_w(CONTROLS_DEFAULT);
        self.right_sections.reset_to_defaults();
        self.snap = SnapConfig::default();
        self.right_tab = RightTab::Mode;
        ctx.data_mut(|d| d.remove_by_type::<egui::PanelState>());
    }

    fn snapping_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.snap.enabled, RichText::new("Enabled").strong());
            let (badge, color) = if self.snap.enabled {
                ("ON", YELLOW)
            } else {
                ("OFF", MUTED)
            };
            ui.label(RichText::new(badge).size(10.5).strong().color(color));
        });
        ui.add_enabled_ui(self.snap.enabled, |ui| {
            ui.checkbox(&mut self.snap.object_snap, "Object / edge snap");
            ui.horizontal(|ui| {
                ui.label(RichText::new("distance").size(11.5).color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut self.snap.object_distance)
                        .speed(0.01)
                        .range(0.05..=2.0)
                        .suffix(" m"),
                );
            });
            ui.checkbox(&mut self.snap.grid_snap, "Grid snap");
            ui.horizontal(|ui| {
                ui.label(RichText::new("grid step").size(11.5).color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut self.snap.grid_step)
                        .speed(0.05)
                        .range(0.05..=2.0)
                        .suffix(" m"),
                );
                for step in [0.25f32, 0.5, 1.0] {
                    if ui
                        .selectable_label(
                            (self.snap.grid_step - step).abs() < 1.0e-4,
                            format!("{step}"),
                        )
                        .clicked()
                    {
                        self.snap.grid_step = step;
                    }
                }
            });
            ui.checkbox(&mut self.snap.angle_snap, "Angle snap");
            ui.horizontal(|ui| {
                ui.label(RichText::new("angle").size(11.5).color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut self.snap.angle_deg)
                        .speed(1.0)
                        .range(1.0..=90.0)
                        .suffix("°"),
                );
            });
        });
        if ui.small_button("Reset snapping").clicked() {
            self.snap = SnapConfig::default();
        }
    }

    fn controls_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(CONFIGS_TITLE)
                    .size(20.0)
                    .strong()
                    .color(PURPLE_SOFT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Reset")
                    .on_hover_text("Reset right panel")
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.reset_right_panel_layout(&ctx);
                }
            });
        });
        let scene_sub = self
            .save_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("scenario")
            .to_owned();
        ui.label(
            RichText::new(format!("scene · {scene_sub}"))
                .size(12.0)
                .color(MUTED),
        );
        ui.add_space(4.0);
        ui.separator();
        let tab_labels = right_tab_labels(self.scene_play);
        ui.horizontal(|ui| {
            for (tab, label) in [(RightTab::Mode, tab_labels[0]), (RightTab::Object, tab_labels[1])] {
                let selected = self.right_tab == tab;
                let button = egui::Button::new(
                    RichText::new(label)
                        .strong()
                        .color(if selected { TEXT } else { MUTED }),
                )
                .fill(if selected { style::ACTIVE_FILL } else { PANEL })
                .stroke(egui::Stroke::new(1.0, if selected { YELLOW } else { BORDER }));
                if ui.add(button).clicked() {
                    self.right_tab = tab;
                }
            }
        });
        ui.add_space(4.0);

        if self.right_tab == RightTab::Mode {
        let mut open = self.right_sections.view;
        if section_toggle(ui, "VIEW", &mut open, PURPLE) {
        ui.label(
            RichText::new("1/2 view · Space run/pause · WASD camera · G/R/S transform (Edit) · Ctrl+C/V · Shift+D · arrows step (paused, over viewport) · Del delete · Ctrl+S save · Home reset camera")
                .size(11.0)
                .color(MUTED),
        )
        .on_hover_text(
            "1 = 3D · 2 = 2D · View left-drag = pan · Edit left-drag empty = marquee select · right-drag = orbit/2D pan · shift+right-drag / middle-drag = pan · Space = run/pause · WASD or Shift+arrows = orbit · wheel = zoom · Home = reset camera · G = grab/move · R = rotate · S = scale (selected explicit entity, Edit mode) · X/Y/Z = axis during move/rotate · Ctrl+Z/Ctrl+Y = undo/redo · Ctrl+C/Ctrl+V = copy/paste · Shift+D = duplicate & grab · Delete = delete · Ctrl+D = duplicate · Ctrl+S = save · Esc = cancel/deselect",
        );
        }
        self.right_sections.view = open;

        open = self.right_sections.camera;
        if section_toggle(ui, "CAMERA", &mut open, PURPLE) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("left-drag pan · right-drag orbit · middle / shift+right pan").size(11.5).color(MUTED))
                .on_hover_text("left-drag: pan · right-drag: orbit · shift+right-drag / middle-drag: pan · wheel: zoom · WASD / Shift+arrows: orbit");
            if ui
                .button("Reset")
                .on_hover_text("reset camera (Home)")
                .clicked()
            {
                self.reset_camera();
            }
        });
        egui::Grid::new("camera_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                stat_row(
                    ui,
                    "yaw / pitch",
                    format!("{:.2} / {:.2}", self.camera.yaw, self.camera.pitch),
                );
                stat_row(ui, "distance", format!("{:.2}", self.camera.distance));
                stat_row(
                    ui,
                    "target",
                    format!(
                        "{:.2}, {:.2}, {:.2}",
                        self.camera.target[0], self.camera.target[1], self.camera.target[2]
                    ),
                );
            });
        }
        self.right_sections.camera = open;

        open = self.right_sections.snapping;
        if section_toggle(ui, "SNAPPING", &mut open, PURPLE) {
            self.snapping_ui(ui);
        }
        self.right_sections.snapping = open;

        open = self.right_sections.simulation;
        if section_toggle(ui, "SIMULATION", &mut open, PURPLE) {
        ui.add(egui::Slider::new(&mut self.speed, 0.1..=4.0).text("time scale"));
        ui.add(egui::DragValue::new(&mut self.ui_seed).prefix("seed "));
        ui.add(egui::Slider::new(&mut self.ui_particle_count, 32..=2048).text("entities"));
        if ui.button("Apply seed & count").clicked() {
            self.apply_seed_and_count();
        }
        }
        self.right_sections.simulation = open;

        open = self.right_sections.scenario;
        if section_toggle(ui, "SCENARIO", &mut open, PURPLE) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.save_path.is_some(), egui::Button::new("Save"))
                .clicked()
            {
                self.save_scenario();
            }
            if ui
                .add_enabled(self.is_dirty(), egui::Button::new("Revert edits"))
                .clicked()
            {
                self.revert_edits();
            }
            if ui.button("Save As").on_hover_text("write the scenario to a new .toml path").clicked() {
                self.save_as_open = !self.save_as_open;
                if self.save_as_path.trim().is_empty() {
                    self.save_as_path = self
                        .save_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "scenario.toml".to_owned());
                }
            }
        });
        if self.save_as_open {
            ui.label(RichText::new("save as path (.toml)").size(10.5).color(MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.save_as_path)
                    .desired_width(f32::INFINITY)
                    .hint_text("scenarios/my_scene.toml"),
            );
            let path_now = self.save_as_path.clone();
            ui.horizontal(|ui| {
                if ui.button("Write file").clicked() {
                    self.save_scenario_as(&path_now);
                }
                if ui.button("Cancel").clicked() {
                    self.save_as_open = false;
                    self.set_status("save as cancelled", false);
                }
            });
        }
        ui.label(
            RichText::new(match &self.save_path {
                Some(path) => format!("file: {}", path.display()),
                None => "file: none".to_owned(),
            })
            .size(11.0)
            .color(MUTED),
        );
        let status_rt = RichText::new(&self.status).size(11.5);
        ui.label(if self.status_error {
            style::error_text(status_rt)
        } else {
            status_rt.color(TEXT)
        });
        let dirty = self.is_dirty();
        let count = self.edits.edits().len();
        ui.label(
            RichText::new(format!(
                "edit log: {count} action(s) · {}",
                if dirty { "dirty" } else { "clean" }
            ))
            .size(11.5)
            .color(if dirty { style::ORANGE } else { MUTED }),
        );
        // Live validation: click an issue with an `entities[i]` path to select
        // and highlight that entity; the full message goes to the status line.
        let mut issues = self.scenario.validate();
        if issues.is_empty() {
            ui.label(RichText::new("validation: ok").size(11.0).color(TEXT));
        } else {
            ui.label(style::error_text(
                RichText::new(format!("validation: {} issue(s)", issues.len()))
                    .size(11.0)
                    .strong(),
            ));
            let mut clicked: Option<usize> = None;
            for (idx, issue) in issues.iter().enumerate() {
                let label = egui::Label::new(style::error_text(
                    RichText::new(format!("• {issue}")).size(10.5),
                ))
                .sense(egui::Sense::click())
                .wrap();
                let resp = ui
                    .add(label)
                    .on_hover_text("click to select the offending entity and show the message");
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    clicked = Some(idx);
                }
            }
            if let Some(idx) = clicked {
                let issue = issues.swap_remove(idx);
                let mut selected_entity = None;
                if let Some(i) = validation_entity_index(&issue.path) {
                    if i < self.scenario.entities.len() {
                        self.select_single_entity(Some(i as u32));
                        selected_entity = Some(i);
                    }
                }
                let text = match selected_entity {
                    Some(i) => format!("validation: {issue} · selected entity #{i}"),
                    None => format!("validation: {issue}"),
                };
                self.set_status(text, true);
            }
        }
        }
        self.right_sections.scenario = open;

        if game_section_present(self.scene_play) {
            open = self.right_sections.game;
            if section_toggle(ui, "GAME", &mut open, PURPLE) {
                self.game_section_ui(ui);
            }
            self.right_sections.game = open;
        }

        open = self.right_sections.settings;
        if section_toggle(ui, "SCENARIO SETTINGS", &mut open, PURPLE) {
            self.scenario_settings_ui(ui);
        }
        self.right_sections.settings = open;
        } // end Mode tab global sections

        if self.right_tab == RightTab::Object {
        ui.label(
            RichText::new(self.object_tab_header())
                .size(14.0)
                .strong()
                .color(PURPLE_SOFT),
        );
        ui.separator();
        let mut open = self.right_sections.selection;
        if section_toggle(ui, "SELECTION", &mut open, PURPLE) {
        if self.selected.is_none() && self.selected_group.is_none() {
            if let Some((scope, kind)) = self.selected_bucket.clone() {
                let ids = bucket_member_ids(scope, &kind, &self.scenario, &self.entities);
                ui.label(
                    RichText::new(format!("type {kind}"))
                        .size(13.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
                stat_row(ui, "count", format!("{} entities", ids.len()));
                ui.label(
                    RichText::new("browse in Objects")
                        .size(10.5)
                        .color(MUTED),
                );
            } else {
                ui.label(RichText::new("none").size(11.5).color(MUTED));
            }
        }
        if let Some(gi) = self.selected_group.filter(|&i| i < self.scenario.groups().len()) {
            let name = self.scenario.groups()[gi].name.clone();
            let member_labels: Vec<String> = self.scenario.groups()[gi]
                .entities
                .iter()
                .filter_map(|&i| self.nearest_entity(i as u32))
                .map(entity_label)
                .collect();
            ui.label(
                RichText::new(format!("selected group {name}"))
                    .size(13.0)
                    .strong()
                    .color(PURPLE_SOFT),
            );
            let mut edit_name = name.clone();
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut edit_name)
                        .desired_width(140.0)
                        .hint_text("group name"),
                );
                if ui.button("Rename").clicked() {
                    self.rename_selected_group(edit_name.clone());
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Duplicate").clicked() {
                    self.duplicate_selected_group([0.2, 0.0, 0.0], false);
                }
                if ui
                    .button("Ungroup")
                    .on_hover_text("remove group, keep entities")
                    .clicked()
                {
                    self.ungroup_selected();
                }
                if ui.button("Delete group + entities").clicked() {
                    self.delete_selected_group();
                }
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("members ({})", member_labels.len()))
                    .size(11.0)
                    .color(MUTED),
            );
            for m in member_labels {
                ui.label(RichText::new(m).size(11.5).monospace().color(TEXT));
            }
            ui.label(
                RichText::new("G/R/S group transform · Ctrl+C/V · Shift+D")
                    .size(10.5)
                    .color(MUTED),
            );
        } else if self.selected.is_some() {
        let selected_data = self
            .selected
            .and_then(|id| self.nearest_entity(id))
            .cloned();
        match selected_data {
            Some(e) => {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("selected entity #{}", e.id))
                            .size(13.0)
                            .strong()
                            .color(PURPLE_SOFT),
                    );
                    if ui.button("Deselect").clicked() {
                        self.selected = None;
                    }
                });
                egui::Grid::new("selection_grid")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        stat_row(ui, "kind", e.kind.clone());
                        stat_row(
                            ui,
                            "rotation",
                            format!(
                                "{:.0}°, {:.0}°, {:.0}°",
                                e.rotation[0], e.rotation[1], e.rotation[2]
                            ),
                        );
                        stat_row(
                            ui,
                            "position",
                            format!(
                                "{:+.3}, {:+.3}, {:+.3}",
                                e.position[0], e.position[1], e.position[2]
                            ),
                        );
                        stat_row(
                            ui,
                            "velocity",
                            format!(
                                "{:+.3}, {:+.3}, {:+.3}",
                                e.velocity[0], e.velocity[1], e.velocity[2]
                            ),
                        );
                        stat_row(ui, "speed", format!("{:.3}", e.speed));
                        stat_row(ui, "size", format!("{:.3}", e.size));
                        stat_row(
                            ui,
                            "origin",
                            if e.explicit {
                                format!("explicit entities[{}]", e.id)
                            } else {
                                "bulk spawn rule (read-only)".to_owned()
                            },
                        );
                        stat_row(ui, "highlight", highlight_summary());
                    });
                if e.explicit {
                    if self.sel_meta_for != Some(e.id) {
                        self.sel_meta_for = Some(e.id);
                        let def = self.scenario.entities.get(e.id as usize);
                        self.sel_name_edit = def.and_then(|d| d.name.clone()).unwrap_or_default();
                        self.sel_tags_edit = def.map(|d| d.tags.join(", ")).unwrap_or_default();
                    }
                    let mut apply_name = None;
                    let mut apply_tags = None;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("name").size(10.5).color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.sel_name_edit)
                                .desired_width(120.0),
                        );
                        if ui.small_button("Set").on_hover_text("set entity name").clicked() {
                            apply_name = Some(self.sel_name_edit.clone());
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("tags").size(10.5).color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.sel_tags_edit)
                                .desired_width(120.0)
                                .hint_text("tag, tag"),
                        );
                        if ui.small_button("Set").on_hover_text("set entity tags").clicked() {
                            apply_tags = Some(self.sel_tags_edit.clone());
                        }
                    });
                    if let Some(name) = apply_name {
                        self.set_entity_name_ui(e.id, name);
                    }
                    if let Some(raw) = apply_tags {
                        let tags: Vec<String> = raw
                            .split(',')
                            .map(|t| t.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .collect();
                        self.set_entity_tags_ui(e.id, tags);
                    }
                    let kind_def = self.scenario.effective_kinds().get(&e.kind).cloned();
                    if let Some(def) = kind_def {
                        for pname in ["size", "speed"] {
                            if let Some(pdef) = def.params.get(pname) {
                                let mut value = self
                                    .scenario
                                    .entities
                                    .get(e.id as usize)
                                    .and_then(|ent| ent.params.get(pname).copied())
                                    .unwrap_or(pdef.default);
                                let response = ui.add(
                                    egui::Slider::new(&mut value, pdef.min..=pdef.max)
                                        .text(format!("{pname} (param)")),
                                );
                                if response.changed() {
                                    self.apply_entity_param(e.id, pname, value);
                                }
                            }
                        }
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button("Duplicate").clicked() {
                        self.duplicate_selected();
                    }
                    let can_delete = e.explicit;
                    if ui
                        .add_enabled(can_delete, egui::Button::new("Delete"))
                        .on_disabled_hover_text("read-only bulk-spawn entity — Duplicate creates an explicit copy")
                        .clicked()
                    {
                        self.delete_selected();
                    }
                });
            }
            None => {
                ui.label(
                    RichText::new("none")
                        .size(11.5)
                        .color(MUTED),
                );
            }
        }
        }
        }
        self.right_sections.selection = open;
        } // end Object tab

        if self.right_tab == RightTab::Mode {
        let mut open = self.right_sections.state;
        if section_toggle(ui, "STATE", &mut open, PURPLE_SOFT) {
        let stats = self.sim.stats();
        egui::Grid::new("state_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                stat_row(ui, "tick", format!("{}", self.sim.tick()));
                stat_row(ui, "sim time", format!("{:.2} s", self.sim.time()));
                stat_row(ui, "steps / frame", format!("{}", self.steps_last_frame));
                stat_row(ui, "fps", format!("{:.0}", self.fps));
                stat_row(ui, "particles", format!("{}", stats.particle_count));
                stat_row(ui, "mean speed", format!("{:.3}", stats.mean_speed));
                stat_row(ui, "max speed", format!("{:.3}", stats.max_speed));
                stat_row(ui, "fixed dt", format!("{:.4} s", self.sim.config().fixed_dt));
                stat_row(
                    ui,
                    "edits",
                    format!(
                        "{} ({})",
                        self.edits.edits().len(),
                        if self.is_dirty() { "dirty" } else { "clean" }
                    ),
                );
                stat_row(
                    ui,
                    "explicit / spawn",
                    format!(
                        "{} explicit · {} spawned",
                        self.scenario.entities.len(),
                        total_entity_count(&self.scenario) - self.scenario.entities.len()
                    ),
                );
                stat_row(ui, "state hash", format!("{:016x}", self.sim.state_hash()));
            });
        }
        self.right_sections.state = open;

        open = self.right_sections.renderer;
        if section_toggle(ui, "RENDERER", &mut open, PURPLE_SOFT) {
            ui.label(RichText::new(&self.adapter_label).size(11.0).color(MUTED))
                .on_hover_text("requested backend: Vulkan (wgpu)");
        }
        self.right_sections.renderer = open;

        open = self.right_sections.not_in_development;
        if section_toggle(ui, "Not in development yet", &mut open, PURPLE_SOFT) {
            self.not_in_development_ui(ui);
        }
        self.right_sections.not_in_development = open;
        } // end Mode tab footer sections
    }

    fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        let size = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        if rect.width() <= 4.0 || rect.height() <= 4.0 {
            return;
        }
        let aspect = rect.width() / rect.height();
        self.viewport_rect = Some(rect);
        self.viewport_aspect = aspect;
        if self.location_pick_mode {
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if let Some(render_state) = &self.render_state {
                let frame = SceneFrame {
                    instances: self.instances.clone(),
                    parts: self.part_instances.clone(),
                    mode: self.view_mode,
                    camera: self.camera,
                    half_extent: self.scenario.half_extent,
                };
                engine_render::paint_scene(ui.painter(), rect, render_state, frame);
            }
            ui.painter().text(
                rect.left_top() + egui::vec2(16.0, 52.0),
                egui::Align2::LEFT_TOP,
                "Pick location · click ground · Esc cancel",
                egui::FontId::monospace(12.0),
                YELLOW,
            );
            if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    let uv = Self::cursor_uv(rect, pos);
                    let world = match self.view_mode {
                        ViewMode::View3D => self.camera.hit_horizontal_plane(aspect, uv, 0.0),
                        ViewMode::View2D => {
                            Some(self.camera.cursor_to_world_2d(aspect, uv, 0.0))
                        }
                    };
                    if let Some(point) = world {
                        apply_location_pick(&mut self.bucket_filters, point);
                        self.bucket_filters.sort = ObjectSort::Distance;
                        self.location_pick_mode = false;
                        self.set_status(
                            format!("picked [{:.2}, {:.2}, {:.2}]", point[0], point[1], point[2]),
                            false,
                        );
                    }
                }
            }
            draw_axis_gizmo(ui.painter(), rect, &self.camera, self.view_mode);
            return;
        }
        if self.transform_active() {
            self.transform_modal_ui(ui, &response, aspect);
            if let Some(render_state) = &self.render_state {
                let frame = SceneFrame {
                    instances: self.instances.clone(),
                    parts: self.part_instances.clone(),
                    mode: self.view_mode,
                    camera: self.camera,
                    half_extent: self.scenario.half_extent,
                };
                engine_render::paint_scene(ui.painter(), rect, render_state, frame);
            }
            if let Some(readout) = self.active_transform_readout() {
                ui.painter().text(
                    rect.left_top() + egui::vec2(16.0, 52.0),
                    egui::Align2::LEFT_TOP,
                    readout,
                    egui::FontId::monospace(13.0),
                    YELLOW,
                );
            }
            draw_axis_gizmo(ui.painter(), rect, &self.camera, self.view_mode);
            return;
        }
        let game_mode = self.scene_play.is_game();
        // Game uses the exact same editor controls as Simulation: Edit/View
        // (no forced camera-only pointer), panels, selection and picking.
        let eff_interaction = effective_interaction(self.scene_play, self.interaction_mode);
        let goal = if game_mode {
            match &self.game_runtime {
                GameRuntime::Loaded(session) => session.objective().cloned(),
                _ => None,
            }
        } else {
            None
        };
        self.viewport_hovered = response.hovered() && self.mode == AppMode::SceneEditor;

        // Palette drag-and-drop is airtight: only an armed palette gesture that
        // crosses the threshold and releases inside the viewport spawns. A press
        // elsewhere, focus loss, missed release or button-up cancels it first.
        // View mode cancels palette gestures entirely (camera-only pointer);
        // Game keeps the normal Edit/View behavior of Simulation.
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let pointer_in_viewport = pointer_pos.filter(|p| rect.contains(*p));
        let mut dragging_kind: Option<String> = None;
        if eff_interaction == InteractionMode::View {
            self.palette_spawn.cancel();
        } else {
        let any_pressed = ui.input(|i| i.pointer.any_pressed());
        let any_released = ui.input(|i| i.pointer.any_released());
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let focused = ui.input(|i| i.focused);
        if !focused {
            self.palette_spawn.cancel();
        }
        if any_pressed {
            if let Some(p) = pointer_pos {
                self.palette_spawn
                    .cancel_if_press_elsewhere([p.x, p.y]);
            }
        }
        if primary_down && focused {
            if let Some(p) = pointer_pos {
                self.palette_spawn.move_pointer([p.x, p.y]);
            }
        } else if any_released && !self.palette_spawn.is_idle() {
            let in_viewport = pointer_pos.is_some_and(|p| rect.contains(p));
            let place = if in_viewport {
                ReleasePlace::InViewport
            } else {
                ReleasePlace::Elsewhere
            };
            let outcome = self.palette_spawn.release(place);
            let cursor_world = pointer_pos
                .and_then(|pos| self.spawn_point(rect, aspect, pos))
                .unwrap_or([0.0; 3]);
            if let Some(placement) = outcome.resolve(cursor_world) {
                self.active_palette_kind = Some(placement.kind.clone());
                self.spawn_entity(&placement.kind, placement.position);
            }
        } else if !self.palette_spawn.is_idle() {
            // Missed release / pointer no longer down: never keep a stale gesture.
            self.palette_spawn.cancel();
        }
        dragging_kind = self.palette_spawn.dragging_kind().map(str::to_owned);
        }

        self.viewport_pointer_frame(ui, rect, &response, aspect, eff_interaction);

        if let Some(render_state) = &self.render_state {
            // Preview ghost for a palette drag: render a translucent instance at
            // the cursor's drop point on the spawn plane.
            let mut preview_instances: Option<Vec<Instance>> = None;
            let mut preview_world: Option<[f32; 3]> = None;
            let mut preview_pos: Option<egui::Pos2> = None;
            if let (Some(kind), Some(pos)) = (&dragging_kind, pointer_in_viewport) {
                if let Some(world) = self.spawn_point(rect, aspect, pos) {
                    let size = self
                        .scenario
                        .effective_kinds()
                        .get(kind)
                        .map(|def| param_default(def, "size", 0.045))
                        .unwrap_or(0.045);
                    let (shape, _, scale_factor) = kind_visual(&self.scenario, kind);
                    let mut list: Vec<Instance> = self.instances.iter().copied().collect();
                    list.push(Instance::with_shape(
                        world,
                        size * scale_factor * 1.4,
                        [1.0, 0.76, 0.2, 0.55],
                        shape,
                    ));
                    preview_instances = Some(list);
                    preview_world = Some(world);
                    preview_pos = Some(pos);
                }
            }
            let instances = match preview_instances {
                Some(list) => Arc::from(list),
                None => self.instances.clone(),
            };
            let frame = SceneFrame {
                instances,
                parts: self.part_instances.clone(),
                mode: self.view_mode,
                camera: self.camera,
                half_extent: self.scenario.half_extent,
            };
            engine_render::paint_scene(ui.painter(), rect, render_state, frame);
            if let (Some(kind), Some(world), Some(pos)) =
                (&dragging_kind, preview_world, preview_pos)
            {
                let painter = ui.painter();
                let screen = self
                    .camera
                    .project(self.view_mode, aspect, world)
                    .map(|uv| {
                        rect.left_top()
                            + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height())
                    })
                    .unwrap_or(pos);
                painter.circle_stroke(screen, 9.0, egui::Stroke::new(2.0, YELLOW));
                painter.circle_stroke(pos, 4.0, egui::Stroke::new(1.5, YELLOW));
                painter.text(
                    screen + egui::vec2(12.0, -12.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("+ {kind}"),
                    egui::FontId::monospace(11.0),
                    YELLOW,
                );
            }
        }

        if response.hovered() && eff_interaction == InteractionMode::Edit {
            let hover = ui.input(|i| i.pointer.latest_pos()).and_then(|p| {
                let uv = Self::cursor_uv(rect, p);
                self.pick_entity_at_pixels(rect, aspect, uv)
            });
            if let Some((id, _)) = hover {
                if let Some(e) = self.entities.iter().find(|e| e.id == id) {
                    ui.painter().text(
                        rect.right_top() + egui::vec2(-16.0, 104.0),
                        egui::Align2::RIGHT_TOP,
                        format!("hover: {} #{}", e.kind, e.id),
                        egui::FontId::monospace(10.5),
                        MUTED,
                    );
                }
            }
        }
        if let Some(m) = self.marquee {
            let r = egui::Rect::from_two_pos(m.start, m.current).intersect(rect);
            if r.width() > 0.5 && r.height() > 0.5 {
                let painter = ui.painter();
                painter.rect_filled(r, 0.0, style::soft_tint(YELLOW));
                painter.rect_stroke(
                    r,
                    0.0,
                    egui::Stroke::new(1.0, YELLOW),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let painter = ui.painter();
        if self.view_mode == ViewMode::View2D {
            let corners = engine_render::world_bounds_rect_2d(self.scenario.half_extent);
            let color = Color32::from_rgba_unmultiplied(0xB5, 0x8C, 0xF5, 190);
            let pts: Vec<Option<egui::Pos2>> = corners
                .iter()
                .map(|c| {
                    self.camera.project(ViewMode::View2D, aspect, [c[0], 0.0, c[1]]).map(|uv| {
                        rect.left_top()
                            + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height())
                    })
                })
                .collect();
            for i in 0..4 {
                if let (Some(a), Some(b)) = (pts[i], pts[(i + 1) % 4]) {
                    painter.line_segment([a, b], egui::Stroke::new(1.5, color));
                }
            }
        }
        let (title, hint) = match (self.view_mode, eff_interaction) {
            (ViewMode::View3D, InteractionMode::Edit) => (
                "3D VIEWPORT".to_owned(),
                format!(
                    "drag entity · G/R/S grab/rotate/scale · left-drag empty: marquee select · right-drag: orbit · shift+right-drag / middle-drag: pan · wheel zoom · click select",
                ),
            ),
            (ViewMode::View3D, InteractionMode::View) => (
                "3D VIEWPORT · VIEW".to_owned(),
                "left-drag: pan · right-drag: orbit · shift+right-drag / middle-drag: pan · wheel zoom".to_owned(),
            ),
            (ViewMode::View2D, InteractionMode::Edit) => (
                "2D FLOOR PLAN · XZ".to_owned(),
                "drag entity · G/R/S grab/rotate/scale · left-drag empty: marquee select · right-drag / middle-drag: pan · wheel zoom · click select".to_owned(),
            ),
            (ViewMode::View2D, InteractionMode::View) => (
                "2D FLOOR PLAN · XZ · VIEW".to_owned(),
                "left-drag / right-drag / middle-drag: pan · wheel zoom".to_owned(),
            ),
        };
        painter.text(
            rect.left_top() + egui::vec2(16.0, 14.0),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::monospace(12.0),
            TEXT,
        );
        painter.text(
            rect.left_top() + egui::vec2(16.0, 32.0),
            egui::Align2::LEFT_TOP,
            hint,
            egui::FontId::monospace(11.0),
            MUTED,
        );

        let to_screen = |uv: [f32; 2]| {
            rect.left_top() + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height())
        };

        // World-axis/origin gizmo in the 3D view.
        if self.view_mode == ViewMode::View3D {
            let axis_len = 0.55_f32;
            let axes: [([f32; 3], Color32, &str); 3] = [
                ([axis_len, 0.0, 0.0], AXIS_X, "X"),
                ([0.0, axis_len, 0.0], YELLOW, "Y"),
                ([0.0, 0.0, axis_len], PURPLE_SOFT, "Z"),
            ];
            if let Some(origin_uv) = self
                .camera
                .project(ViewMode::View3D, aspect, [0.0, 0.0, 0.0])
            {
                let origin_screen = to_screen(origin_uv);
                painter.circle_filled(origin_screen, 2.5, TEXT);
                for (tip, color, label) in axes {
                    if let Some(tip_uv) = self.camera.project(ViewMode::View3D, aspect, tip) {
                        let tip_screen = to_screen(tip_uv);
                        painter.line_segment(
                            [origin_screen, tip_screen],
                            egui::Stroke::new(2.0, color),
                        );
                        painter.text(
                            tip_screen + egui::vec2(4.0, -4.0),
                            egui::Align2::LEFT_BOTTOM,
                            label,
                            egui::FontId::monospace(10.0),
                            color,
                        );
                    }
                }
            }
        }

        if let Some(obj) = &goal {
            draw_goal_wireframe(
                painter,
                &self.camera,
                self.view_mode,
                aspect,
                rect,
                obj.center,
                obj.radius,
            );
        }

        // Selected group or entity label anchored at its projected position;
        // highlight instances themselves mark the selection.
        if let Some(gi) = self
            .selected_group
            .filter(|&i| i < self.scenario.groups().len())
        {
            if let Some(center_world) = self.selected_group_center() {
                if let Some(uv) = self.camera.project(self.view_mode, aspect, center_world) {
                    let center = to_screen(uv);
                    let name = &self.scenario.groups()[gi].name;
                    painter.text(
                        center + egui::vec2(12.0, -12.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("group {name}"),
                        egui::FontId::monospace(11.0),
                        YELLOW,
                    );
                }
            }
        } else if let Some(id) = self.selected {
            if let Some(e) = self.nearest_entity(id) {
                if let Some(uv) = self.camera.project(self.view_mode, aspect, e.position) {
                    let center = to_screen(uv);
                    painter.text(
                        center + egui::vec2(12.0, -12.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("entity #{id}"),
                        egui::FontId::monospace(11.0),
                        YELLOW,
                    );
                }
            }
        }
        if eff_interaction == InteractionMode::Edit {
            if let Some(center_world) = self.gizmo_center() {
                let handles = move_gizmo_handles(
                    &self.camera,
                    self.view_mode,
                    aspect,
                    rect,
                    center_world,
                );
                let hover = if let Some(drag) = &self.gizmo_drag {
                    Some(drag.axis)
                } else if response.hovered() {
                    ui.input(|i| i.pointer.latest_pos())
                        .and_then(|p| move_gizmo_hit(&handles, p))
                } else {
                    None
                };
                draw_move_gizmo(
                    painter,
                    &handles,
                    hover,
                    self.gizmo_drag.as_ref().map(|d| d.axis),
                );
            }
        }
        draw_axis_gizmo(painter, rect, &self.camera, self.view_mode);
    }
}

impl eframe::App for SimulationApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app_ui(ui);
    }
}

impl SimulationApp {
    /// Full app UI for one frame. `eframe::App::ui` delegates here so tests can
    /// drive the real layout/panel/pointer path through `egui::Context::run_ui`
    /// with RawInput events (no eframe::Frame needed).
    pub(crate) fn app_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if !self.on_close_requested() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        self.unsaved_guard_ui(&ctx);
        self.debug_window_ui(&ctx);
        if self.mode != AppMode::SceneEditor {
            self.viewport_hovered = false;
        }
        if self.mode == AppMode::Data && !self.palette_spawn.is_idle() {
            self.palette_spawn.cancel();
        }
        let frame_now = Instant::now();
        if let Some(status) = self.reap_play_child() {
            if status.success() {
                self.set_status("game window closed", false);
            } else {
                self.set_status(format!("game window exited: {status}"), true);
            }
        }
        if !self.auto_game_triggered
            && self.mode == AppMode::SceneEditor
            && !self.scene_play.is_game()
            && std::env::var("ENGINE_DEBUG_AUTO_GAME").ok().as_deref() == Some("1")
        {
            self.auto_game_triggered = true;
            self.scene_play = ScenePlayMode::Game;
        }
        if let Some(prev) = self.last_frame_start {
            let frame_ms = frame_now.duration_since(prev).as_secs_f64() as f32 * 1000.0;
            self.perf.record(
                frame_ms,
                self.perf_pending_sim_ms,
                self.perf_pending_steps,
                self.entities.len(),
                self.scenario.entities.len(),
            );
            if self.perf_log && self.last_perf_log.elapsed().as_secs_f64() >= 2.0 {
                eprintln!("{}", self.perf.summary_line());
                self.last_perf_log = frame_now;
            }
        }
        self.last_frame_start = Some(frame_now);
        self.perf_pending_sim_ms = 0.0;
        self.perf_pending_steps = 0;
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let typing = ctx.egui_wants_keyboard_input();

        ctx.input(|i| {
            if self.location_pick_mode {
                if i.key_pressed(egui::Key::Escape) {
                    cancel_location_pick(&mut self.location_pick_mode);
                    self.set_status("pick cancelled", false);
                }
                return;
            }
            if self.transform_active() {
                if i.key_pressed(egui::Key::Enter) {
                    self.finish_active_transform(true);
                }
                if i.key_pressed(egui::Key::Escape) {
                    self.finish_active_transform(false);
                }
                if !typing {
                    for (key, axis) in [
                        (egui::Key::X, TransformAxis::X),
                        (egui::Key::Y, TransformAxis::Y),
                        (egui::Key::Z, TransformAxis::Z),
                    ] {
                        if i.key_pressed(key) {
                            if let Some(s) = self.transform_session.as_mut() {
                                let next = if s.axis == Some(axis) {
                                    None
                                } else {
                                    Some(axis)
                                };
                                s.set_axis(next);
                            }
                            if let Some(s) = self.group_transform_session.as_mut() {
                                let next = if s.axis == Some(axis) {
                                    None
                                } else {
                                    Some(axis)
                                };
                                s.set_axis(next);
                            }
                            self.apply_active_transform_preview();
                        }
                    }
                }
                return;
            }
            if i.key_pressed(egui::Key::Num1) {
                self.view_mode = ViewMode::View3D;
            }
            if i.key_pressed(egui::Key::Num2) {
                self.view_mode = ViewMode::View2D;
            }
            let in_game = self.mode == AppMode::SceneEditor && self.scene_play.is_game();
            if i.key_pressed(egui::Key::Space) && !in_game {
                self.transport.toggle_run();
            }
            let ctrl = i.modifiers.ctrl;
            let shift_mod = i.modifiers.shift;
            // Camera reset lives on Home; R starts the rotate transform.
            if i.key_pressed(egui::Key::Home) {
                self.reset_camera();
            }
            if !typing
                && i.key_pressed(egui::Key::V)
                && edit_hotkey(egui::Key::V, ctrl, shift_mod)
                    == Some(EditHotkey::ToggleInteraction)
                && self.mode == AppMode::SceneEditor
            {
                self.interaction_mode = self.interaction_mode.toggle();
                self.dragging_entity = None;
                self.camera_drag_suppressed = false;
                self.palette_spawn.cancel();
            }
            if i.key_pressed(egui::Key::F11)
                && self.mode == AppMode::SceneEditor
            {
                self.fullscreen = !self.fullscreen;
            }
            self.debug_toggle_key(typing, i.key_pressed(egui::Key::F3));
            if i.key_pressed(egui::Key::Escape) {
                if self.gizmo_drag.is_some()
                    || self.viewport_press.and_then(|p| p.gizmo).is_some()
                {
                    self.cancel_gizmo_drag();
                } else if self.fullscreen {
                    // Esc leaves fullscreen first; selection is kept.
                    self.fullscreen = false;
                } else {
                    self.selected = None;
                    self.selected_group = None;
                    self.multi_selected.clear();
                    self.dragging_entity = None;
                    self.marquee = None;
                    self.viewport_press = None;
                    self.camera_drag_suppressed = false;
                    self.drag_undo_base = None;
                    self.palette_spawn.cancel();
                }
            }
            if !typing && (i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
            {
                if self.selected_group.is_some() {
                    self.delete_selected_group();
                } else {
                    self.delete_selected();
                }
            }
            if !typing && ctrl && i.key_pressed(egui::Key::G) {
                self.create_group_from_selection();
            }
            if !typing && i.modifiers.ctrl && i.key_pressed(egui::Key::D) {
                self.duplicate_selected();
            }
            if i.modifiers.ctrl && i.key_pressed(egui::Key::S) {
                self.save_scenario();
            }
            if !typing && ctrl && i.key_pressed(egui::Key::Z) {
                if shift_mod {
                    self.redo_edit();
                } else {
                    self.undo_edit();
                }
            }
            if !typing && ctrl && i.key_pressed(egui::Key::Y) {
                self.redo_edit();
            }
            if !typing
                && self.mode == AppMode::SceneEditor
                && self.interaction_mode == InteractionMode::Edit
            {
                let pointer_pos = i.pointer.latest_pos();
                let cursor_zero = pointer_pos.and_then(|p| self.world_from_pointer(p, 0.0, 0.0));
                let pressed = |key: egui::Key, expect: EditHotkey| -> bool {
                    edit_hotkey(key, ctrl, shift_mod) == Some(expect) && i.key_pressed(key)
                };
                if pressed(egui::Key::C, EditHotkey::Copy) {
                    self.copy_selected_entity();
                }
                if pressed(egui::Key::V, EditHotkey::Paste) {
                    self.paste_clipboard(cursor_zero);
                }
                if pressed(egui::Key::D, EditHotkey::Duplicate) {
                    self.duplicate_and_grab();
                }
                if pressed(egui::Key::G, EditHotkey::Grab) {
                    let target = self
                        .selected_explicit_entity()
                        .map(|e| e.position)
                        .or_else(|| self.selected_group_center());
                    let cursor = target.and_then(|pos| {
                        pointer_pos.and_then(|p| self.world_from_pointer(p, pos[1], pos[2]))
                    });
                    if self.selected_group.is_some() {
                        self.start_group_move(cursor);
                    } else {
                        self.start_move_selected(cursor);
                    }
                }
                if pressed(egui::Key::R, EditHotkey::Rotate) {
                    if self.selected_group.is_some() {
                        self.start_group_rotate();
                    } else {
                        self.start_rotate_selected();
                    }
                }
                if pressed(egui::Key::S, EditHotkey::Scale) {
                    if self.selected_group.is_some() {
                        self.start_group_scale();
                    } else {
                        self.start_scale_selected();
                    }
                }
            }
            // Keyboard camera orbit on WASD (or Shift+arrows); bare arrows over
            // the viewport step only in the Paused state.
            let shift = i.modifiers.shift;
            let mut orbit_delta = [0.0_f32; 2];
            if i.key_down(egui::Key::A) || (shift && i.key_down(egui::Key::ArrowLeft)) {
                orbit_delta[0] -= 1.0;
            }
            if i.key_down(egui::Key::D) || (shift && i.key_down(egui::Key::ArrowRight)) {
                orbit_delta[0] += 1.0;
            }
            if i.key_down(egui::Key::W) || (shift && i.key_down(egui::Key::ArrowUp)) {
                orbit_delta[1] -= 1.0;
            }
            if i.key_down(egui::Key::S) || (shift && i.key_down(egui::Key::ArrowDown)) {
                orbit_delta[1] += 1.0;
            }
            if orbit_delta != [0.0, 0.0] {
                self.camera
                    .orbit([orbit_delta[0] * 140.0 * dt, orbit_delta[1] * 140.0 * dt]);
            }
            if i.key_down(egui::Key::Plus) || i.key_down(egui::Key::Equals) {
                self.camera.zoom(160.0 * dt);
            }
            if i.key_down(egui::Key::Minus) {
                self.camera.zoom(-160.0 * dt);
            }
            if !typing
                && !shift
                && self.viewport_hovered
                && self.scene_play == ScenePlayMode::Simulation
            {
                let pressed = if i.key_pressed(egui::Key::ArrowRight) {
                    Some(StepArrow::Right)
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    Some(StepArrow::Up)
                } else if i.key_pressed(egui::Key::ArrowLeft) {
                    Some(StepArrow::Left)
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    Some(StepArrow::Down)
                } else {
                    None
                };
                if let Some(arrow) = pressed {
                    match arrow_step_action(self.transport.state(), true, arrow) {
                        ArrowStepAction::Forward => self.transport_step(),
                        ArrowStepAction::Back => self.transport_step_back(),
                        ArrowStepAction::None => {}
                    }
                }
            }
        });

        let sim_start = Instant::now();
        let fixed = self.sim.config().fixed_dt;
        let max_steps = 16u32;
        let mut steps = 0u32;
        // Inline stepping is Simulation-only; Game sub-mode plays in the
        // separate play window and keeps this editor viewport static.
        if self.transport.is_running() && !self.scene_play.is_game() {
            self.transport.accumulator += dt * self.speed;
            while self.transport.accumulator >= fixed && steps < max_steps {
                self.step_history.push_state(self.sim.capture_state());
                self.sim.step();
                self.transport.accumulator -= fixed;
                steps += 1;
            }
            if self.transport.accumulator > fixed * max_steps as f32 {
                self.transport.accumulator = fixed * max_steps as f32;
            }
        }
        self.perf_pending_sim_ms += sim_start.elapsed().as_secs_f32() * 1000.0;
        self.perf_pending_steps += steps;
        self.steps_last_frame = steps;

        if dt > 0.0 {
            let instant_fps = 1.0 / dt;
            self.fps = if self.fps <= 0.0 {
                instant_fps
            } else {
                self.fps * 0.9 + instant_fps * 0.1
            };
        }
        self.rebuild_frame_data();

        let fullscreen = self.mode == AppMode::SceneEditor && self.fullscreen;
        let prev_interaction = self.interaction_mode;
        let prev_scene_play = self.scene_play;
        if !fullscreen {
            egui::Panel::top("mode_tabs")
                .resizable(false)
                .exact_size(34.0)
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, BORDER))
                        .inner_margin(egui::Margin::symmetric(12, 5)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if style::top_tab(ui, self.mode == AppMode::SceneEditor, "Scene Editor").clicked() {
                            self.mode = AppMode::SceneEditor;
                        }
                        if style::top_tab(ui, self.mode == AppMode::Data, "Data Analysis/Storage").clicked() {
                            self.mode = AppMode::Data;
                        }
                        if self.mode == AppMode::SceneEditor {
                            ui.separator();
                            if style::top_tab(ui, self.scene_play == ScenePlayMode::Simulation, "Simulation")
                                .on_hover_text("scene editor")
                                .clicked()
                            {
                                self.request_scene_play(ScenePlayMode::Simulation);
                            }
                            if style::top_tab(ui, self.scene_play == ScenePlayMode::Game, "Game")
                                .on_hover_text("play scene")
                                .clicked()
                            {
                                self.request_scene_play(ScenePlayMode::Game);
                            }
                            ui.separator();
                            ui.selectable_value(&mut self.interaction_mode, InteractionMode::Edit, "Edit")
                                .on_hover_text("viewport: edit");
                            ui.selectable_value(&mut self.interaction_mode, InteractionMode::View, "View")
                                .on_hover_text("viewport: camera only");
                            ui.separator();
                            if self.scene_play.is_game() {
                                // Game sub-mode: Run launches the separate play
                                // window; no inline Pause/Stop/Step/Reset controls.
                                if style::primary_button(ui, GAME_TOP_BAR_LABELS[0])
                                    .on_hover_text("open game play window")
                                    .clicked()
                                {
                                    self.transport_run();
                                }
                            } else {
                                for button in self.transport.top_bar_buttons() {
                                    match button {
                                        TransportButton::Run => {
                                            if style::primary_button(ui, "▶ Run").clicked() {
                                                self.transport_run();
                                            }
                                        }
                                        TransportButton::Pause => {
                                            if ui.button("⏸ Pause").clicked() {
                                                self.transport_pause();
                                            }
                                        }
                                        TransportButton::Stop => {
                                            if ui.button("■ Stop").clicked() {
                                                self.transport_stop();
                                            }
                                        }
                                        TransportButton::Step => {
                                            if ui
                                                .add_enabled(
                                                    self.transport.can_step(),
                                                    egui::Button::new("Step"),
                                                )
                                                .clicked()
                                            {
                                                self.transport_step();
                                            }
                                        }
                                        TransportButton::Reset => {
                                            if ui.button("Reset").clicked() {
                                                self.transport_reset();
                                            }
                                        }
                                    }
                                }
                            }
                            ui.separator();
                            if ui.button("Fullscreen (F11)").clicked() {
                                self.palette_spawn.cancel();
                                self.fullscreen = true;
                            }
                            ui.separator();
                            if ui.button("Reset layout").clicked() {
                                self.layout.reset_to_defaults();
                                self.right_sections.reset_to_defaults();
                                ui.ctx()
                                    .data_mut(|d| d.remove_by_type::<egui::PanelState>());
                            }
                            ui.separator();
                            ui.selectable_value(&mut self.view_mode, ViewMode::View3D, "3D")
                                .on_hover_text("perspective 3D viewport");
                            ui.selectable_value(&mut self.view_mode, ViewMode::View2D, "2D")
                                .on_hover_text("top-down XZ floor plan");
                            ui.separator();
                            if ui
                                .selectable_label(self.debug_open, "Debug")
                                .on_hover_text("floating Debug window (F3)")
                                .clicked()
                            {
                                self.toggle_debug();
                            }
                        } else {
                            ui.separator();
                            if style::top_tab(
                                ui,
                                self.data.data_section == crate::analysis::DataSection::Storage,
                                "Storage",
                            )
                            .clicked()
                            {
                                self.data.data_section = crate::analysis::DataSection::Storage;
                            }
                            if style::top_tab(
                                ui,
                                self.data.data_section == crate::analysis::DataSection::Analysis,
                                "Analysis",
                            )
                            .clicked()
                            {
                                self.data.data_section = crate::analysis::DataSection::Analysis;
                                self.data.ensure_analysis_selection();
                            }
                            ui.separator();
                            if style::top_tab(
                                ui,
                                self.data.run_type == crate::data_ui::DataRunType::Simulation,
                                "Simulation",
                            )
                            .clicked()
                            {
                                self.data.set_run_type(crate::data_ui::DataRunType::Simulation);
                            }
                            if style::top_tab(
                                ui,
                                self.data.run_type == crate::data_ui::DataRunType::Game,
                                "Game",
                            )
                            .clicked()
                            {
                                self.data.set_run_type(crate::data_ui::DataRunType::Game);
                            }
                            ui.separator();
                            if ui.button("Reset layout").clicked() {
                                self.layout.reset_to_defaults();
                                self.right_sections.reset_to_defaults();
                                ui.ctx()
                                    .data_mut(|d| d.remove_by_type::<egui::PanelState>());
                            }
                        }
                    });
                });
        }
        if self.interaction_mode != prev_interaction {
            self.dragging_entity = None;
            self.camera_drag_suppressed = false;
            self.palette_spawn.cancel();
        }
        if self.scene_play != prev_scene_play {
            self.switch_scene_play(prev_scene_play);
        }
        if !self.auto_run_triggered
            && self.mode == AppMode::SceneEditor
            && self.scene_play.is_game()
            && std::env::var("ENGINE_DEBUG_AUTO_RUN").ok().as_deref() == Some("1")
        {
            self.auto_run_triggered = true;
            self.transport_run();
        }

        match self.mode {
            AppMode::SceneEditor => {
                let layout = self.layout.clamped();
                if editor_panels_visible(fullscreen, self.scene_play) {
                let bottom_style = PanelNeutralStyle::neutralise(ui);
                let bottom = egui::Panel::bottom("scene_bottom")
                    .resizable(true)
                    .min_size(BOTTOM_MIN)
                    .max_size(BOTTOM_MAX)
                    .default_size(layout.bottom_h)
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| {
                        bottom_style.restore(ui);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.scene_bottom_ui(ui));
                    });
                bottom_style.restore(ui);
                self.layout.set_bottom_h(bottom.response.rect.height());

                let outliner = egui::Panel::left("scene_outliner")
                    .resizable(false)
                    .exact_size(self.layout.outliner_w.clamp(OUTLINER_MIN, OUTLINER_MAX))
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.scene_outliner_ui(ui));
                    });
                let panel_rect = outliner.response.rect;
                if let Some(w) = left_resize_handle(
                    &ctx,
                    panel_rect,
                    self.layout.outliner_w,
                    OUTLINER_MIN,
                    OUTLINER_MAX,
                ) {
                    self.layout.set_outliner_w(w);
                }

                let controls_style = PanelNeutralStyle::neutralise(ui);
                let controls = egui::Panel::right("controls")
                    .resizable(true)
                    .min_size(CONTROLS_MIN)
                    .max_size(CONTROLS_MAX)
                    .default_size(layout.controls_w)
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .inner_margin(egui::Margin::same(16)),
                    )
                    .show(ui, |ui| {
                        controls_style.restore(ui);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.controls_ui(ui));
                    });
                controls_style.restore(ui);
                self.layout.set_controls_w(controls.response.rect.width());
                }

                egui::CentralPanel::no_frame()
                    .frame(
                        egui::Frame::new()
                            .fill(BG)
                            .inner_margin(egui::Margin::same(0)),
                    )
                    .show(ui, |ui| self.viewport_ui(ui));
            }
            AppMode::Data => {
                let library = egui::Panel::left("data_library")
                    .resizable(false)
                    .exact_size(self.layout.data_library_w.clamp(DATA_LIBRARY_MIN, DATA_LIBRARY_MAX))
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .inner_margin(egui::Margin::same(12)),
                    )
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.data.library_ui(ui));
                    });
                let panel_rect = library.response.rect;
                if let Some(w) = left_resize_handle(
                    &ctx,
                    panel_rect,
                    self.layout.data_library_w,
                    DATA_LIBRARY_MIN,
                    DATA_LIBRARY_MAX,
                ) {
                    self.layout.set_data_library_w(w);
                }

                egui::CentralPanel::no_frame()
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .inner_margin(egui::Margin::same(14)),
                    )
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.data.workspace_ui(ui));
                    });
            }
        }

        if fullscreen {
            let content = ctx.content_rect();
            egui::Area::new(egui::Id::unique("fullscreen_exit"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(
                    (content.right() - 196.0).max(content.left() + 8.0),
                    content.top() + 10.0,
                ))
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, BORDER))
                        .inner_margin(egui::Margin::same(6))
                        .corner_radius(8.0)
                        .show(ui, |ui| {
                            if ui.button("Exit fullscreen (Esc)").clicked() {
                                self.fullscreen = false;
                            }
                        });
                });
        }

        ctx.request_repaint();
    }
}

impl Drop for SimulationApp {
    fn drop(&mut self) {
        self.stop_play_child();
    }
}

/// Saves widget-visual strokes so an egui resizable panel's edge separator can
/// be forced to a neutral, non-highlighting line while its content keeps its
/// normal hovered/active colours.
#[derive(Clone, Copy)]
pub(crate) struct PanelNeutralStyle {
    noninteractive_bg: egui::Stroke,
    hovered_fg: egui::Stroke,
    active_fg: egui::Stroke,
}

impl PanelNeutralStyle {
    /// Force the resize-separator strokes on `ui` to the same 1 px `BORDER`
    /// line in idle/hover/drag states: the panel stays resizable but the edge
    /// shows NO colour highlight. Call `restore` on the panel content Ui (first
    /// line of the closure) and again on the parent Ui after the show call.
    pub(crate) fn neutralise(ui: &mut egui::Ui) -> Self {
        let w = &mut ui.style_mut().visuals.widgets;
        let saved = Self {
            noninteractive_bg: w.noninteractive.bg_stroke,
            hovered_fg: w.hovered.fg_stroke,
            active_fg: w.active.fg_stroke,
        };
        let line = egui::Stroke::new(1.0, BORDER);
        w.noninteractive.bg_stroke = line;
        w.hovered.fg_stroke = line;
        w.active.fg_stroke = line;
        saved
    }

    /// Restore the saved widget strokes (no-op colours revert to the app theme).
    pub(crate) fn restore(self, ui: &mut egui::Ui) {
        let w = &mut ui.style_mut().visuals.widgets;
        w.noninteractive.bg_stroke = self.noninteractive_bg;
        w.hovered.fg_stroke = self.hovered_fg;
        w.active.fg_stroke = self.active_fg;
    }
}

/// Draggable edge handle for the left panel (OBJECTS / Data library): a
/// foreground 8px strip on the panel's right edge with horizontal-resize
/// cursor feedback. Returns the requested clamped width while dragged.
/// Left panel resize handle colour: always the neutral border colour — the
/// handle stays resizable but shows NO colour/highlight on hover or drag.
pub(crate) fn left_resize_handle_color(_active: bool) -> egui::Color32 {
    BORDER
}

fn left_resize_handle(
    ctx: &egui::Context,
    panel_rect: egui::Rect,
    current_w: f32,
    min_w: f32,
    max_w: f32,
) -> Option<f32> {
    let edge_x = panel_rect.right();
    let mut new_w = None;
    egui::Area::new(egui::Id::unique("left_panel_resize_handle"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(edge_x - 4.0, panel_rect.top()))
        .show(ctx, |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(8.0, panel_rect.height()), egui::Sense::click_and_drag());
            let active = resp.hovered() || resp.dragged();
            if active {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            // Same neutral 1 px line at rest, hover and drag (no highlight).
            let color = left_resize_handle_color(active);
            ui.painter()
                .vline(rect.center().x, rect.y_range(), egui::Stroke::new(1.0, color));
            if resp.dragged() {
                if let Some(pos) = ui.ctx().pointer_interact_pos() {
                    new_w = Some((pos.x - panel_rect.left()).clamp(min_w, max_w));
                }
            } else if resp.double_clicked() {
                new_w = Some(current_w);
            }
        });
    new_w
}

/// Axis orientation gizmo square in the viewport's top-right corner (margin 10).
pub(crate) const AXIS_GIZMO_SIZE: f32 = 84.0;
pub(crate) const AXIS_GIZMO_MARGIN: f32 = 10.0;
pub(crate) fn axis_gizmo_rect(viewport: egui::Rect) -> egui::Rect {
    let size = AXIS_GIZMO_SIZE;
    egui::Rect::from_min_size(
        egui::pos2(
            viewport.right() - size - AXIS_GIZMO_MARGIN,
            viewport.top() + AXIS_GIZMO_MARGIN,
        ),
        egui::vec2(size, size),
    )
}

/// Paint-only (no interaction) axis orientation gizmo: world +X/+Y/+Z projected
/// through camera yaw/pitch; colors match the in-world axes (X red, Y yellow,
/// Z purple). Never captures pointer events.
pub(crate) fn draw_axis_gizmo(
    painter: &egui::Painter,
    viewport: egui::Rect,
    camera: &Camera,
    mode: ViewMode,
) {
    let rect = axis_gizmo_rect(viewport);
    let center = rect.center();
    let radius = AXIS_GIZMO_SIZE * 0.34;
    painter.circle_filled(center, rect.width() * 0.48, PANEL);
    painter.circle_stroke(center, rect.width() * 0.48, egui::Stroke::new(1.0, BORDER));
    let axes = camera.axis_gizmo_vectors(mode);
    let colors = [AXIS_X, YELLOW, PURPLE_SOFT];
    let labels = ["X", "Y", "Z"];
    for i in 0..3 {
        let dir = axes[i];
        let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
        let color = colors[i];
        if len < 0.05 {
            // Axis along the view direction: small centre dot + label.
            painter.circle_filled(center, 3.0, color);
            painter.text(
                center + egui::vec2(7.0, -4.0),
                egui::Align2::LEFT_BOTTOM,
                labels[i],
                egui::FontId::monospace(10.0),
                color,
            );
            continue;
        }
        let tip = center + egui::vec2(dir[0] * radius, dir[1] * radius);
        painter.line_segment([center, tip], egui::Stroke::new(2.5, color));
        painter.circle_filled(tip, 2.5, color);
        let label_pos = tip + egui::vec2(dir[0] * 10.0, dir[1] * 10.0);
        painter.text(
            label_pos,
            egui::Align2::CENTER_CENTER,
            labels[i],
            egui::FontId::monospace(10.5),
            color,
        );
    }
}

// --- Selection move gizmo (viewport axis handles) -------------------------

/// Screen-space length of a move-gizmo axis handle (constant pixels).
pub(crate) const MOVE_GIZMO_LEN_PX: f32 = 64.0;
const MOVE_GIZMO_HIT_PX: f32 = 8.0;
/// The handle hit zone starts past this gap from the selection centre so a
/// click on the centre still selects/drags the entity itself.
const MOVE_GIZMO_ORIGIN_GAP_PX: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MoveGizmoHandle {
    pub axis: TransformAxis,
    pub center: egui::Pos2,
    pub tip: egui::Pos2,
}

/// Axis handles for the selection move gizmo at projected world `center`:
/// X/Y/Z in 3D, X/Z in the 2D floor plan. Screen directions follow the same
/// camera-rotation vectors as the corner axis orientation gizmo.
pub(crate) fn move_gizmo_handles(
    camera: &Camera,
    mode: ViewMode,
    aspect: f32,
    rect: egui::Rect,
    center: [f32; 3],
) -> Vec<MoveGizmoHandle> {
    let Some(uv) = camera.project(mode, aspect, center) else {
        return Vec::new();
    };
    let center_px = rect.left_top() + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height());
    let axes = camera.axis_gizmo_vectors(mode);
    let mut out = Vec::with_capacity(3);
    for (i, axis) in [TransformAxis::X, TransformAxis::Y, TransformAxis::Z]
        .into_iter()
        .enumerate()
    {
        if mode == ViewMode::View2D && axis == TransformAxis::Y {
            continue;
        }
        let d = axes[i];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if len < 0.05 {
            continue;
        }
        let tip = center_px
            + egui::vec2(
                d[0] / len * MOVE_GIZMO_LEN_PX,
                d[1] / len * MOVE_GIZMO_LEN_PX,
            );
        out.push(MoveGizmoHandle {
            axis,
            center: center_px,
            tip,
        });
    }
    out
}

fn point_segment_distance(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Nearest gizmo axis handle under `pos` (within the hit radius, past the
/// origin gap). `None` at/near the selection centre so entity picking works.
pub(crate) fn move_gizmo_hit(handles: &[MoveGizmoHandle], pos: egui::Pos2) -> Option<TransformAxis> {
    let mut best: Option<(TransformAxis, f32)> = None;
    for h in handles {
        let dir = (h.tip - h.center).normalized();
        let a = h.center + dir * MOVE_GIZMO_ORIGIN_GAP_PX;
        let b = h.tip + dir * 6.0;
        let d = point_segment_distance(pos, a, b);
        if d <= MOVE_GIZMO_HIT_PX && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((h.axis, d));
        }
    }
    best.map(|(axis, _)| axis)
}

pub(crate) fn draw_move_gizmo(
    painter: &egui::Painter,
    handles: &[MoveGizmoHandle],
    hover: Option<TransformAxis>,
    active: Option<TransformAxis>,
) {
    if handles.is_empty() {
        return;
    }
    let center = handles[0].center;
    painter.circle_filled(center, 3.2, TEXT);
    painter.circle_stroke(center, 3.2, egui::Stroke::new(1.0, BORDER));
    for h in handles {
        let color = match h.axis {
            TransformAxis::X => AXIS_X,
            TransformAxis::Y => YELLOW,
            TransformAxis::Z => PURPLE_SOFT,
        };
        let dir = (h.tip - h.center).normalized();
        let hot = hover == Some(h.axis) || active == Some(h.axis);
        let width = if hot { 3.6 } else { 2.4 };
        let start = h.center + dir * 4.0;
        painter.line_segment([start, h.tip], egui::Stroke::new(width, color));
        painter.circle_filled(h.tip, if hot { 5.5 } else { 4.2 }, color);
        if hot {
            painter.circle_stroke(h.tip, 8.0, egui::Stroke::new(1.5, color));
        }
        let label_pos = h.tip + dir * 12.0;
        painter.text(
            label_pos,
            egui::Align2::CENTER_CENTER,
            h.axis.label(),
            egui::FontId::monospace(10.5),
            color,
        );
    }
}

/// World-space parameter along the axis line through `center` under a
/// viewport cursor: closest point between the 3D camera ray and the axis
/// line, or the exact 2D floor-plan coordinate (no Y axis in 2D).
pub(crate) fn gizmo_axis_param(
    camera: &Camera,
    mode: ViewMode,
    aspect: f32,
    center: [f32; 3],
    axis: TransformAxis,
    cursor: [f32; 2],
) -> Option<f32> {
    let a = match axis {
        TransformAxis::X => [1.0, 0.0, 0.0],
        TransformAxis::Y => [0.0, 1.0, 0.0],
        TransformAxis::Z => [0.0, 0.0, 1.0],
    };
    match mode {
        ViewMode::View3D => {
            let (origin, dir) = camera.ray_3d(aspect, cursor)?;
            let w0 = [
                origin[0] - center[0],
                origin[1] - center[1],
                origin[2] - center[2],
            ];
            let b = dir[0] * a[0] + dir[1] * a[1] + dir[2] * a[2];
            let d = a[0] * w0[0] + a[1] * w0[1] + a[2] * w0[2];
            let e = dir[0] * w0[0] + dir[1] * w0[1] + dir[2] * w0[2];
            let denom = 1.0 - b * b;
            if denom.abs() < 1e-4 {
                return None;
            }
            Some((d - b * e) / denom)
        }
        ViewMode::View2D => {
            let world = camera.cursor_to_world_2d(aspect, cursor, center[1]);
            match axis {
                TransformAxis::X => Some(world[0] - center[0]),
                TransformAxis::Z => Some(world[2] - center[2]),
                TransformAxis::Y => Some(0.0),
            }
        }
    }
}

pub(crate) fn apply_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.faint_bg_color = RAISED;
    // Text colors come from the widget visuals (not a global override), so
    // selected widgets can switch to dark ink on the yellow selection fill.
    visuals.override_text_color = None;
    // Selected rows/pills: neutral surface + subtle yellow border indicator
    // (never a full yellow fill in panels; top-level tabs use `top_tab`).
    visuals.selection.bg_fill = style::ACTIVE_FILL;
    visuals.selection.stroke = egui::Stroke::new(1.0, YELLOW);
    visuals.hyperlink_color = YELLOW;
    visuals.warn_fg_color = style::ORANGE;
    visuals.error_fg_color = style::ERROR_PURE_RED;
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_fill = RAISED;
    visuals.widgets.inactive.weak_bg_fill = RAISED;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_fill = style::HOVER_FILL;
    visuals.widgets.hovered.weak_bg_fill = style::HOVER_FILL;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, style::HOVER_BORDER);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);
    visuals.widgets.active.bg_fill = style::ACTIVE_FILL;
    visuals.widgets.active.weak_bg_fill = style::ACTIVE_FILL;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, style::HOVER_BORDER);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
    });
}

/// Clickable accordion header with a ▸/▾ indicator; returns the new open state.
fn section_toggle(ui: &mut egui::Ui, title: &str, open: &mut bool, color: Color32) -> bool {
    ui.add_space(4.0);
    ui.separator();
    let arrow = if *open { "▾" } else { "▸" };
    let resp = ui.add(
        egui::Button::new(
            RichText::new(format!("{arrow} {title}"))
                .size(11.0)
                .strong()
                .color(color),
        )
        .frame(false)
        .min_size(egui::vec2(ui.available_width(), 18.0)),
    );
    if resp.clicked() {
        *open = !*open;
    }
    *open
}

/// Outliner bottom action buttons: wrap cleanly at narrow left-panel widths
/// (min 180 px panel → ~148 px content) instead of clipping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlinerAction {
    Duplicate,
    Delete,
    Ungroup,
}

pub(crate) fn outliner_actions_ui(
    ui: &mut egui::Ui,
    can_act: bool,
    can_ungroup: bool,
) -> Option<OutlinerAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(can_act, egui::Button::new("Duplicate")).clicked() {
            action = Some(OutlinerAction::Duplicate);
        }
        if ui.add_enabled(can_act, egui::Button::new("Delete")).clicked() {
            action = Some(OutlinerAction::Delete);
        }
        if ui
            .add_enabled(can_ungroup, egui::Button::new("Ungroup"))
            .clicked()
        {
            action = Some(OutlinerAction::Ungroup);
        }
    });
    action
}

/// Large, clearly visible `Assets folder (N)` button for the left palette
/// (full content width, 34 px tall, neutral raised surface + orange border;
/// no yellow fill). Opens the assets folder; manifest assets are NOT listed as
/// per-asset add buttons.
pub(crate) fn palette_assets_folder_button(
    ui: &mut egui::Ui,
    asset_count: usize,
) -> egui::Response {
    let width = ui.available_width().max(60.0);
    ui.add(
        egui::Button::new(
            RichText::new(format!("Assets folder ({asset_count})"))
                .size(12.5)
                .strong()
                .color(TEXT),
        )
        .fill(RAISED)
        .stroke(egui::Stroke::new(1.5, style::ORANGE))
        .corner_radius(9.0)
        .min_size(egui::vec2(width, 34.0)),
    )
    .on_hover_text("open the assets folder")
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn section_label(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).size(11.0).strong().color(color));
    ui.add_space(2.0);
}

pub(crate) fn stat_row(ui: &mut egui::Ui, label: &str, value: String) {
    ui.label(RichText::new(label).size(12.0).color(MUTED));
    ui.label(RichText::new(value).size(12.0).monospace().color(TEXT));
    ui.end_row();
}

/// Wireframe goal zone: three rings in 3D (XY/XZ/YZ), one XY circle in 2D.
pub(crate) fn draw_goal_wireframe(
    painter: &egui::Painter,
    camera: &Camera,
    mode: ViewMode,
    aspect: f32,
    rect: egui::Rect,
    center: [f32; 3],
    radius: f32,
) {
    let color = Color32::from_rgb(0xFF, 0x8A, 0x3D);
    let project = |p: [f32; 3]| -> Option<egui::Pos2> {
        camera.project(mode, aspect, p).map(|uv| {
            rect.left_top() + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height())
        })
    };
    let planes: &[(usize, usize)] = match mode {
        ViewMode::View3D => &[(0, 1), (0, 2), (1, 2)],
        ViewMode::View2D => &[(0, 1)],
    };
    const SEGMENTS: usize = 28;
    for &(a, b) in planes {
        let point_at = |i: usize| -> [f32; 3] {
            let angle = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
            let mut p = center;
            p[a] += angle.cos() * radius;
            p[b] += angle.sin() * radius;
            p
        };
        let mut prev = project(point_at(0));
        for i in 1..=SEGMENTS {
            let current = project(point_at(i));
            if let (Some(p0), Some(p1)) = (prev, current) {
                painter.line_segment([p0, p1], egui::Stroke::new(2.0, color));
            }
            prev = current;
        }
    }
    if let Some(c) = project(center) {
        painter.circle_stroke(c, 3.0, egui::Stroke::new(1.5, color));
        painter.text(
            c + egui::vec2(10.0, -10.0),
            egui::Align2::LEFT_BOTTOM,
            "goal",
            egui::FontId::monospace(10.5),
            color,
        );
    }
}

/// World AABB used for startup/switch camera framing: explicit entity
/// positions padded by their visual footprints (characters span 1.0 world
/// unit upward from `pos.y - size`; props/others pad by `size`).
pub fn scenario_frame_bounds(scenario: &Scenario) -> ([f32; 3], [f32; 3]) {
    let kinds = scenario.effective_kinds();
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for e in &scenario.entities {
        let size = e
            .params
            .get("size")
            .copied()
            .or_else(|| {
                kinds
                    .get(&e.kind)
                    .and_then(|def| def.params.get("size"))
                    .map(|p| p.default)
            })
            .unwrap_or(0.12);
        let is_character = kind_asset_name(scenario, &e.kind)
            .and_then(|name| engine_render::assets().get(&name).map(|a| a.kind == "character"))
            .unwrap_or(false);
        let (y_lo, y_hi, pad_xz) = if is_character {
            (-size, -size + 1.0, 0.35)
        } else {
            (-size, size, size)
        };
        let lo = [e.position[0] - pad_xz, e.position[1] + y_lo, e.position[2] - pad_xz];
        let hi = [e.position[0] + pad_xz, e.position[1] + y_hi, e.position[2] + pad_xz];
        for i in 0..3 {
            min[i] = min[i].min(lo[i]);
            max[i] = max[i].max(hi[i]);
        }
        any = true;
    }
    if !any {
        let h = (scenario.half_extent * 0.75).max(0.5);
        return ([-h, -h, -h], [h, h, h]);
    }
    (min, max)
}

/// Startup/switch 3/4 camera framing for a scenario (closer to the action).
pub fn frame_scenario(scenario: &Scenario) -> Camera {
    let (min, max) = scenario_frame_bounds(scenario);
    let mut camera = Camera::framing_bounds(min, max);
    // Dynamic orbit/zoom limit from the scenario world size (32x32 -> 80).
    camera.set_world_extent(scenario.half_extent);
    // 2D XZ floor plan fits the whole world box (half_extent) with margin.
    camera.frame_2d_world(scenario.half_extent);
    camera
}

/// Debug-only close-up camera override for screenshots (Scene Editor + play
/// window): `ENGINE_DEBUG_CAMERA="yaw,pitch,distance,tx,ty,tz"`.
pub(crate) fn apply_debug_camera_env(camera: &mut Camera) {
    if let Ok(spec) = std::env::var("ENGINE_DEBUG_CAMERA") {
        let nums: Vec<f32> = spec
            .split(',')
            .filter_map(|s| s.trim().parse::<f32>().ok())
            .collect();
        if nums.len() == 6 {
            camera.yaw = nums[0];
            camera.pitch = nums[1].clamp(-1.45, 1.45);
            camera.distance = nums[2].max(1.2);
            camera.target = [nums[3], nums[4], nums[5]];
        }
    }
}

/// Fit-world camera: frames the whole ±half_extent world box in 3D at the
/// dynamic max distance (and fits the 2D XZ floor plan); used by Debug Fit world.
pub fn fit_world_camera(scenario: &Scenario) -> Camera {
    let mut camera = Camera::default();
    camera.set_world_extent(scenario.half_extent);
    camera.target = [0.0, 0.0, 0.0];
    camera.distance = camera.max_distance;
    camera.frame_2d_world(scenario.half_extent);
    camera
}

/// Small rolling-history sparkline for the Perf tab.
fn sparkline(ui: &mut egui::Ui, label: &str, stats: &RollingStats, color: Color32) {
    use egui::{Align2, FontId, Pos2, Rect, Stroke, StrokeKind};
    let width = 190.0;
    let height = 40.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 5.0, RAISED);
    painter.rect_stroke(rect, 5.0, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    painter.text(
        rect.left_top() + egui::vec2(5.0, 3.0),
        Align2::LEFT_TOP,
        format!("{label} {:.2}", stats.latest()),
        FontId::monospace(9.5),
        TEXT,
    );
    let samples = stats.samples();
    if stats.is_empty() || samples.len() < 2 {
        return;
    }
    let min = stats.min();
    let span = (stats.max() - min).max(1.0e-6);
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 5.0, rect.top() + 16.0),
        Pos2::new(rect.right() - 5.0, rect.bottom() - 4.0),
    );
    let n = samples.len();
    let points: Vec<Pos2> = samples
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let x = plot.left() + plot.width() * i as f32 / (n - 1) as f32;
            let norm = ((value - min) / span).clamp(0.0, 1.0);
            Pos2::new(x, plot.bottom() - norm * plot.height())
        })
        .collect();
    painter.add(egui::Shape::line(points, Stroke::new(1.5, color)));
}

/// Compact label/value chip used by the bottom information strip and stats views.
pub(crate) fn info_chip(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    egui::Frame::new()
        .fill(RAISED)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).size(10.5).color(MUTED));
                ui.label(
                    RichText::new(value.into())
                        .size(11.0)
                        .monospace()
                        .color(TEXT),
                );
            });
        });
}

/// Shape, color and scale factor per entity kind (behavior-based defaults with
/// explicit per-kind visual overrides for the built-in demo kinds).
fn render_shape_of(scenario: &Scenario, kind: &str) -> Shape {
    match scenario
        .effective_kinds()
        .get(kind)
        .map(|def| def.effective_shape())
    {
        Some(engine_core::Shape::Sphere) => Shape::Sphere,
        Some(engine_core::Shape::Box | engine_core::Shape::Cube) => Shape::Box,
        Some(engine_core::Shape::Octahedron) => Shape::Octahedron,
        Some(engine_core::Shape::Cylinder) => Shape::Cylinder,
        Some(engine_core::Shape::Cone) => Shape::Cone,
        Some(engine_core::Shape::Capsule) => Shape::Capsule,
        Some(engine_core::Shape::Torus) => Shape::Torus,
        Some(engine_core::Shape::Icosahedron) => Shape::Icosahedron,
        Some(engine_core::Shape::Dodecahedron) => Shape::Dodecahedron,
        Some(engine_core::Shape::Pyramid) => Shape::Pyramid,
        _ => Shape::Box,
    }
}

/// Deterministic warm-palette color for scenario-defined kinds without an
/// explicit visual entry.
fn fallback_kind_color(kind: &str) -> [f32; 4] {
    const WARM: [[f32; 4]; 6] = [
        [0.95, 0.72, 0.28, 1.0],
        [1.0, 0.60, 0.30, 1.0],
        [0.82, 0.46, 0.30, 1.0],
        [0.74, 0.60, 0.46, 1.0],
        [0.68, 0.55, 0.82, 1.0],
        [0.88, 0.52, 0.40, 1.0],
    ];
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in kind.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    WARM[(h % WARM.len() as u64) as usize]
}

fn kind_visual(scenario: &Scenario, kind: &str) -> (Shape, [f32; 4], f32) {
    let behavior = scenario
        .effective_kinds()
        .get(kind)
        .map(|def| def.behavior.as_str())
        .unwrap_or("bounce");
    let shape = render_shape_of(scenario, kind);
    let color = match kind {
        "ball" => [0.96, 0.72, 0.28, 1.0],
        "bouncy" => [1.0, 0.56, 0.22, 1.0],
        "dead" => [0.60, 0.45, 0.32, 1.0],
        "obstacle" => [0.57, 0.53, 0.48, 1.0],
        "bumper" => [0.66, 0.52, 0.82, 1.0],
        "particle" => [0.95, 0.78, 0.28, 1.0],
        _ => match behavior {
            "physics" => fallback_kind_color(kind),
            "static" => [0.56, 0.52, 0.47, 1.0],
            _ => fallback_kind_color(kind),
        },
    };
    let scale_factor = if shape == Shape::Octahedron { 1.15 } else { 1.0 };
    (shape, color, scale_factor)
}

/// Hex code for the selection highlight tint, derived from `SELECTED_COLOR`.
fn selected_color_hex() -> String {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02X}{:02X}{:02X}",
        c(SELECTED_COLOR[0]),
        c(SELECTED_COLOR[1]),
        c(SELECTED_COLOR[2])
    )
}

/// Right-panel SELECTION highlight summary derived from the shared constants.
fn highlight_summary() -> String {
    format!(
        "exact mesh/rotation · {:.2}× scale · warm cream {}",
        HIGHLIGHT_SCALE,
        selected_color_hex()
    )
}

pub(crate) fn entity_instance(scenario: &Scenario, e: &EditorEntity, selected: bool) -> Instance {
    let (shape, color, scale_factor) = kind_visual(scenario, &e.kind);
    let (color, scale) = if selected {
        (SELECTED_COLOR, e.size * scale_factor * HIGHLIGHT_SCALE)
    } else {
        (color, e.size * scale_factor)
    };
    Instance::with_shape_rotation(e.position, scale, color, shape, e.rotation)
}

/// Resolve the visual asset name for an entity kind: the scenario kind's
/// `effective_asset()` first, then legacy name mapping (`player` → `runner`,
/// `crate` → `crate`) when the scenario kinds omit an asset binding.
pub(crate) fn kind_asset_name(scenario: &Scenario, kind: &str) -> Option<String> {
    if let Some(asset) = scenario
        .effective_kinds()
        .get(kind)
        .and_then(|def| def.effective_asset().map(str::to_owned))
    {
        return Some(asset);
    }
    match kind {
        "player" => Some("runner".to_owned()),
        "crate" => Some("crate".to_owned()),
        _ => None,
    }
}

/// Asset-driven part instances for any kind bound to a manifest asset
/// (character assets animate/yaw; props use size/Euler). `None` falls back to
/// the built-in shape pipeline (missing/invalid asset or no asset binding).
/// Per-character render context (play window supplies facing/grounded/jump
/// phase/run phase; editor defaults to idle-grounded + entity rotation yaw).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CharacterCtx {
    pub facing_yaw: Option<f32>,
    pub grounded: bool,
    pub run_time: Option<f32>,
    pub carrying: bool,
    /// Explicit jump / airborne (bypasses coyote-ground tolerance immediately).
    pub jumping: bool,
    /// Vertical velocity for jump clip phase (rise/fall frames).
    pub vertical_velocity: f32,
    /// Jump impulse / launch speed for mapping vy to clip phase (default 4.8).
    pub jump_speed: f32,
    /// Stair climb direction when the player is inside a stair footprint.
    pub stairs: Option<engine_render::StairsDir>,
}

impl Default for CharacterCtx {
    fn default() -> Self {
        Self {
            facing_yaw: None,
            grounded: true,
            run_time: None,
            carrying: false,
            jumping: false,
            vertical_velocity: 0.0,
            jump_speed: 4.8,
            stairs: None,
        }
    }
}

/// Union AABB of an entity's custom `collider_boxes` (entity-local coords).
pub(crate) fn collider_boxes_union(
    def: &engine_core::EntityDef,
) -> Option<([f32; 3], [f32; 3])> {
    if def.collider_boxes.is_empty() {
        return None;
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for b in &def.collider_boxes {
        for i in 0..3 {
            lo[i] = lo[i].min(b.center[i] - b.half_extents[i]);
            hi[i] = hi[i].max(b.center[i] + b.half_extents[i]);
        }
    }
    Some((lo, hi))
}

/// Inverse-rotate an entity-relative world-space AABB (the physics truth for
/// `collider_boxes`, which ignore entity rotation) into entity-local axes so
/// `build_prop_instances_fitted` + entity rotation reproduces it. Exact for
/// axis-aligned rotations (90° steps, e.g. rotated wall panels); for general
/// Euler it returns the local AABB of the inverse-rotated world box.
fn inverse_rotate_world_aabb(
    lo: [f32; 3],
    hi: [f32; 3],
    euler_deg: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let r = engine_render::rotation_matrix_deg(euler_deg);
    let mut llo = [f32::INFINITY; 3];
    let mut lhi = [f32::NEG_INFINITY; 3];
    for i in 0..8 {
        let w = [
            if i & 1 == 0 { lo[0] } else { hi[0] },
            if i & 2 == 0 { lo[1] } else { hi[1] },
            if i & 4 == 0 { lo[2] } else { hi[2] },
        ];
        for b in 0..3 {
            let local = r[0][b] * w[0] + r[1][b] * w[1] + r[2][b] * w[2];
            llo[b] = llo[b].min(local);
            lhi[b] = lhi[b].max(local);
        }
    }
    (llo, lhi)
}

#[allow(dead_code)]
pub(crate) fn entity_asset_instances(
    asset_lib: &AssetLibrary,
    scenario: &Scenario,
    e: &EditorEntity,
    selected: bool,
    ticks: u64,
    fixed_dt: f32,
) -> Option<Vec<PartInstance>> {
    entity_asset_instances_full(
        asset_lib,
        scenario,
        e,
        selected,
        ticks,
        fixed_dt,
        &CharacterCtx::default(),
    )
}

pub(crate) fn entity_asset_instances_full(
    asset_lib: &AssetLibrary,
    scenario: &Scenario,
    e: &EditorEntity,
    selected: bool,
    ticks: u64,
    fixed_dt: f32,
    ctx: &CharacterCtx,
) -> Option<Vec<PartInstance>> {
    let asset_name = kind_asset_name(scenario, &e.kind)?;
    let asset = asset_lib.get(&asset_name)?;
    let tint = selected.then_some(SELECTED_COLOR);
    if asset.kind == "character" {
        let hspeed = horizontal_speed(e.velocity);
        let state = engine_render::select_character_state_stairs(
            ctx.grounded,
            hspeed,
            ctx.jumping,
            !ctx.grounded,
            ctx.carrying,
            ctx.stairs,
            asset.jump.is_some(),
            asset.carry.is_some(),
            asset.carry_run.is_some(),
            asset.stairs_up.is_some(),
            asset.stairs_down.is_some(),
        );
        let yaw = ctx.facing_yaw.unwrap_or(e.rotation[1]);
        let run_time = ctx.run_time.unwrap_or_else(|| {
            run_animation_time(ticks, fixed_dt, hspeed)
        });
        Some(build_character_instances_state(
            asset,
            e.position,
            e.size,
            yaw,
            state,
            run_time,
            engine_render::jump_phase_time_with_speed(
                ctx.vertical_velocity,
                asset.jump.as_ref().map(|j| j.duration_seconds).unwrap_or(0.667),
                ctx.jump_speed,
            ),
            tint,
        ))
    } else {
        let def = scenario.entities.get(e.id as usize);
        if let Some(ramp) = def.and_then(|d| d.collider_ramp) {
            // Ramp collider: match the rendered wedge exactly to the sloped
            // collider footprint (width/length/height from the entity base,
            // high end toward the uphill axis). Never cube-fill to ±size.
            return Some(build_prop_instances_ramp(
                asset,
                e.position,
                e.size,
                ramp.width,
                ramp.length,
                ramp.height,
                ramp.axis.uphill(),
                tint,
            ));
        }
        if let Some(arc) = def.and_then(|d| d.collider_arc) {
            // Curved wall (quarter arc): anchor the quadrant asset at the arc
            // centre corner, base on the entity base, outer radius = r+th/2.
            return Some(build_prop_instances_arc(
                asset,
                e.position,
                e.size,
                arc.radius,
                arc.thickness,
                arc.height,
                arc.start_angle,
                tint,
            ));
        }
        if let Some((lo, hi)) = def.and_then(collider_boxes_union) {
            // Custom collider boxes (stairs, ramp_wedge, rotated wall panels)
            // are world-axis AABBs: physics ignores entity rotation, so the
            // visual must match that world box after rotation. Inverse-rotate
            // the collider union into local axes, fit, then rotate. Doors are
            // the exception: their live rotation IS the swing animation about
            // the hinge, so fit the panel to its closed local collider box and
            // apply the current swing rotation as-is.
            let is_door = def.is_some_and(|d| d.door.is_some());
            let (local_lo, local_hi) = if !is_door && e.rotation.iter().any(|r| r.abs() > 1e-6) {
                inverse_rotate_world_aabb(lo, hi, e.rotation)
            } else {
                (lo, hi)
            };
            return Some(build_prop_instances_fitted(
                asset,
                e.position,
                e.rotation,
                local_lo,
                local_hi,
                tint,
            ));
        }
        let is_box_shape = scenario.effective_kinds().get(&e.kind).is_some_and(|k| {
            matches!(
                k.effective_shape(),
                engine_core::Shape::Box | engine_core::Shape::Cube
            )
        });
        if asset.kind == "prop" && is_box_shape {
            // Box/cube collider without custom boxes: fill the ±size cube per
            // axis so static/dynamic box props rest exactly on the collider.
            Some(build_prop_instances_box_fit(
                asset, e.position, e.size, e.rotation, tint,
            ))
        } else {
            Some(build_prop_instances(asset, e.position, e.size, e.rotation, tint))
        }
    }
}

/// Per-door latched swing sign (-1/+1): once a door starts opening, keep the
/// chosen side until it is fully closed again, so a player stepping around the
/// plane cannot flip an in-progress swing.
#[derive(Clone, Debug, Default)]
pub(crate) struct DoorSwingMemory {
    signs: std::collections::BTreeMap<u32, f32>,
}

impl DoorSwingMemory {
    pub(crate) fn clear(&mut self) {
        self.signs.clear();
    }
}

/// Door metadata + closed local box used to derive the exact hinge swing.
#[derive(Clone, Copy, Debug)]
struct DoorVisualSpec {
    hinge_local: [f32; 3],
    edge_dir_local: [f32; 3],
    open_angle_deg: f32,
    default_open_dir: [f32; 3],
}

fn door_visual_spec(scenario: &Scenario, e: &EditorEntity, def: &engine_core::EntityDef) -> DoorVisualSpec {
    let asset = kind_asset_name(scenario, &e.kind)
        .and_then(|name| engine_render::assets().get(&name));
    let door = asset.and_then(|a| a.door.as_ref());
    let open_angle_deg = door
        .map(|d| d.open_angle_deg.clamp(0.0, 90.0))
        .unwrap_or(90.0);
    let default_open_dir = door
        .map(|d| d.open_dir)
        .unwrap_or([0.0, 0.0, -1.0]);
    let pivot = door.map(|d| d.hinge_pivot).unwrap_or([-0.5, 0.0, 0.0]);
    let (lo, hi) = collider_boxes_union(def).unwrap_or_else(|| {
        let hw = e.size.max(0.05);
        ([-hw, -e.size, -0.06], [hw, e.size, 0.06])
    });
    let center_x = (lo[0] + hi[0]) * 0.5;
    let center_z = (lo[2] + hi[2]) * 0.5;
    let (hinge_x, hinge_z) = match asset {
        Some(asset) => {
            let size_x = (asset.bounds_max[0] - asset.bounds_min[0]).max(1e-3);
            let size_z = (asset.bounds_max[2] - asset.bounds_min[2]).max(1e-3);
            let tx = (pivot[0] - asset.bounds_min[0]) / size_x;
            let tz = (pivot[2] - asset.bounds_min[2]) / size_z;
            (
                lo[0] + tx.clamp(0.0, 1.0) * (hi[0] - lo[0]),
                lo[2] + tz.clamp(0.0, 1.0) * (hi[2] - lo[2]),
            )
        }
        None => (lo[0], center_z),
    };
    let mut ex = center_x - hinge_x;
    let mut ez = center_z - hinge_z;
    let elen = (ex * ex + ez * ez).sqrt();
    if elen < 1e-4 {
        ex = 1.0;
        ez = 0.0;
    } else {
        ex /= elen;
        ez /= elen;
    }
    DoorVisualSpec {
        hinge_local: [hinge_x, 0.0, hinge_z],
        edge_dir_local: [ex, 0.0, ez],
        open_angle_deg,
        default_open_dir,
    }
}

/// Swing sign in local space so the free panel edge moves toward the metadata
/// `open_dir` by default; if a controlled/player entity is on that side of the
/// door plane, flip so the panel opens away from the player.
fn door_swing_sign(spec: &DoorVisualSpec, base_yaw: f32, def: &engine_core::EntityDef, player: Option<[f32; 3]>) -> f32 {
    let theta = spec.open_angle_deg.to_radians();
    let rotate_xz = |v: [f32; 3], ang: f32| -> (f32, f32) {
        let (s, c) = ang.sin_cos();
        (v[0] * c + v[2] * s, -v[0] * s + v[2] * c)
    };
    let (dpx, dpz) = rotate_xz(spec.edge_dir_local, theta);
    let (dmx, dmz) = rotate_xz(spec.edge_dir_local, -theta);
    let dir = spec.default_open_dir;
    let dot_plus = dpx * dir[0] + dpz * dir[2];
    let dot_minus = dmx * dir[0] + dmz * dir[2];
    let mut sign = if dot_plus >= dot_minus { 1.0 } else { -1.0 };
    if let Some(p) = player {
        let (s, c) = base_yaw.to_radians().sin_cos();
        // World direction of local open_dir under the closed base yaw.
        let open_world = [c * dir[0] + s * dir[2], -s * dir[0] + c * dir[2]];
        let dx = p[0] - def.position[0];
        let dz = p[2] - def.position[2];
        if dx * open_world[0] + dz * open_world[1] > 1e-4 {
            sign = -sign;
        }
    }
    sign
}

/// Player/controlled entity position for context-aware door swing.
pub(crate) fn player_visual_position(entities: &[EditorEntity]) -> Option<[f32; 3]> {
    entities
        .iter()
        .find(|e| matches!(e.kind.as_str(), "player" | "runner" | "runner_v2"))
        .map(|e| e.position)
}

/// Apply door open progress from the simulation to the visual entities:
/// `swing` rotates the panel about its hinge (metadata hinge pivot, Y axis)
/// through at most exactly the metadata/90° angle, choosing the side away from
/// the player when context is present; `slide` translates it sideways by its
/// own width. `memory` latches the chosen swing sign while the door is open.
pub(crate) fn apply_door_visuals_with(
    sim: &Simulation,
    scenario: &Scenario,
    entities: &mut [EditorEntity],
    player: Option<[f32; 3]>,
    memory: &mut DoorSwingMemory,
) {
    for e in entities.iter_mut() {
        let Some(progress) = sim.door_progress(e.id) else {
            continue;
        };
        if (e.id as usize) >= scenario.entities.len() {
            continue;
        }
        if progress <= 1e-6 {
            memory.signs.remove(&e.id);
            continue;
        }
        let def = &scenario.entities[e.id as usize];
        let Some(open) = sim.door_open_kind(e.id) else {
            continue;
        };
        let base_yaw = def.rotation[1];
        match open {
            engine_core::DoorOpen::Swing => {
                let spec = door_visual_spec(scenario, e, def);
                let computed = door_swing_sign(&spec, base_yaw, def, player);
                let sign = *memory.signs.entry(e.id).or_insert(computed);
                let progress = progress.clamp(0.0, 1.0);
                let angle = sign * spec.open_angle_deg * progress;
                let h = spec.hinge_local;
                let rotate = |yaw: f32| -> (f32, f32) {
                    let (s, c) = yaw.to_radians().sin_cos();
                    (c * h[0] + s * h[2], -s * h[0] + c * h[2])
                };
                let (rx0, rz0) = rotate(base_yaw);
                let (rx1, rz1) = rotate(base_yaw + angle);
                e.position[0] = def.position[0] + rx0 - rx1;
                e.position[2] = def.position[2] + rz0 - rz1;
                e.position[1] = def.position[1];
                e.rotation[1] = base_yaw + angle;
            }
            engine_core::DoorOpen::Slide => {
                let hw = def
                    .collider_boxes
                    .iter()
                    .map(|b| (b.center[0].abs() + b.half_extents[0]).max(0.05))
                    .fold(0.05f32, f32::max);
                let (sb, cb) = base_yaw.to_radians().sin_cos();
                let shift = 2.0 * hw * progress.clamp(0.0, 1.0);
                e.position[0] = def.position[0] + cb * shift;
                e.position[2] = def.position[2] - sb * shift;
                e.rotation[1] = base_yaw;
            }
        }
    }
}

/// Stateless wrapper (no player context): keeps the metadata default swing.
pub(crate) fn apply_door_visuals(
    sim: &Simulation,
    scenario: &Scenario,
    entities: &mut [EditorEntity],
) {
    let mut memory = DoorSwingMemory::default();
    apply_door_visuals_with(sim, scenario, entities, None, &mut memory);
}

/// Build both draw lists for the current entity set: arbitrary-part asset
/// instances where available, built-in shape instances elsewhere.
pub(crate) fn build_entity_visuals(
    asset_lib: &AssetLibrary,
    scenario: &Scenario,
    entities: &[EditorEntity],
    highlighted: &BTreeSet<u32>,
    ticks: u64,
    fixed_dt: f32,
) -> (Vec<Instance>, Vec<PartInstance>) {
    build_entity_visuals_with_ctx(
        asset_lib,
        scenario,
        entities,
        highlighted,
        ticks,
        fixed_dt,
        None,
    )
}

/// Focused-character variant: `focus` supplies the controlled character's
/// render context (e.g. play window player facing/grounded/jump/run phase).
pub(crate) fn build_entity_visuals_with_ctx(
    asset_lib: &AssetLibrary,
    scenario: &Scenario,
    entities: &[EditorEntity],
    highlighted: &BTreeSet<u32>,
    ticks: u64,
    fixed_dt: f32,
    focus: Option<(u32, CharacterCtx)>,
) -> (Vec<Instance>, Vec<PartInstance>) {
    let mut instances = Vec::new();
    let mut parts = Vec::new();
    for e in entities {
        let sel = highlighted.contains(&e.id);
        let ctx = match focus {
            Some((id, c)) if id == e.id => c,
            _ => CharacterCtx::default(),
        };
        if let Some(mut p) =
            entity_asset_instances_full(asset_lib, scenario, e, sel, ticks, fixed_dt, &ctx)
        {
            parts.append(&mut p);
        } else {
            instances.push(entity_instance(scenario, e, sel));
        }
    }
    (instances, parts)
}

/// World-space pick radius for an entity: its rendered half-extent (including
/// the shape visual scale factor) inflated to circumscribe a unit box under
/// rotation (`sqrt(3) ~= 1.73`, rounded to 1.8). Matches the rendered shape
/// for all shapes/rotations, including the octahedron's 1.15 visual scale.
fn entity_hit_radius(scenario: &Scenario, e: &EditorEntity) -> f32 {
    let (_, _, scale_factor) = kind_visual(scenario, &e.kind);
    e.size * scale_factor * 1.8
}

/// Entity index parsed from a validation path like `entities[3].position` or
/// `entities[12].params.size` (None for non-entity paths such as `seed`).
pub(crate) fn validation_entity_index(path: &str) -> Option<usize> {
    let rest = path.strip_prefix("entities[")?;
    let end = rest.find(']')?;
    rest[..end].parse::<usize>().ok()
}

fn total_entity_count(scenario: &Scenario) -> usize {
    scenario.entities.len()
        + scenario
            .spawn_rules
            .iter()
            .map(|r| r.count as usize)
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity() -> EditorEntity {
        EditorEntity {
            id: 3,
            kind: "particle".to_owned(),
            position: [0.1, -0.2, 0.3],
            rotation: [0.0; 3],
            velocity: [0.4, 0.0, -0.3],
            size: 0.05,
            speed: 0.5,
            name: None,
            tags: Vec::new(),
            explicit: false,
        }
    }

    #[test]
    fn asset_render_maps_player_and_crate_with_shape_fallback() {
        let scenario = Scenario::default();
        let mut player = entity();
        player.id = 0;
        player.kind = "player".into();
        player.position = [1.0, -0.2, 0.5];
        player.size = 0.12;
        player.rotation = [0.0; 3];
        player.velocity = [0.0; 3];
        player.speed = 0.0;
        let mut crate_e = entity();
        crate_e.id = 1;
        crate_e.kind = "crate".into();
        crate_e.position = [0.5, -1.5, 0.5];
        crate_e.size = 0.14;
        crate_e.rotation = [0.0, 30.0, 0.0];
        crate_e.velocity = [0.0; 3];
        crate_e.speed = 0.0;
        let mut other = entity();
        other.id = 2;
        other.kind = "particle".into();
        let entities = vec![player.clone(), crate_e.clone(), other.clone()];

        // Missing asset library -> graceful fallback to built-in shape rendering.
        let empty = AssetLibrary::empty();
        assert!(entity_asset_instances(&empty, &scenario, &player, false, 0, 1.0 / 60.0).is_none());
        assert!(entity_asset_instances(&empty, &scenario, &crate_e, false, 0, 1.0 / 60.0).is_none());
        let (inst, parts) = build_entity_visuals(
            &empty,
            &scenario,
            &entities,
            &BTreeSet::new(),
            0,
            1.0 / 60.0,
        );
        assert_eq!(inst.len(), 3);
        assert!(parts.is_empty());

        let lib = engine_render::assets();
        if lib.runner().is_some() && lib.crate_prop().is_some() {
            let (inst, parts) = build_entity_visuals(
                lib,
                &scenario,
                &entities,
                &BTreeSet::from([0]),
                0,
                1.0 / 60.0,
            );
            assert_eq!(inst.len(), 1, "only non-asset kinds use shape instances");
            assert_eq!(parts.len(), 8 + 2);
            let slots = lib.part_meshes().len() as u32;
            assert!(parts.iter().all(|p| p.gpu_slot < slots));
            // Selection tint changes character part colors.
            let plain =
                entity_asset_instances(lib, &scenario, &player, false, 0, 1.0 / 60.0).unwrap();
            let selected =
                entity_asset_instances(lib, &scenario, &player, true, 0, 1.0 / 60.0).unwrap();
            assert_ne!(plain[0].color, selected[0].color);
            // Moving runner animates over ticks (run cycle pose changes).
            let mut moving = player.clone();
            moving.velocity = [1.2, 0.0, 0.3];
            moving.speed = 1.24;
            let a = entity_asset_instances(lib, &scenario, &moving, false, 0, 1.0 / 60.0).unwrap();
            let b = entity_asset_instances(lib, &scenario, &moving, false, 12, 1.0 / 60.0).unwrap();
            assert_ne!(a[0].model, b[0].model);
            // Facing follows the desired input yaw override, not velocity:
            // opposite velocity with the same facing keeps the same model.
            moving.velocity = [1.2, 0.0, 0.0];
            let east = entity_asset_instances_full(
                lib,
                &scenario,
                &moving,
                false,
                0,
                1.0 / 60.0,
                &CharacterCtx {
                    facing_yaw: Some(90.0),
                    ..Default::default()
                },
            )
            .unwrap();
            moving.velocity = [-1.2, 0.0, 0.5];
            let east_bounced = entity_asset_instances_full(
                lib,
                &scenario,
                &moving,
                false,
                0,
                1.0 / 60.0,
                &CharacterCtx {
                    facing_yaw: Some(90.0),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(east[0], east_bounced[0], "velocity bounce must not flip facing");
            let north = entity_asset_instances_full(
                lib,
                &scenario,
                &moving,
                false,
                0,
                1.0 / 60.0,
                &CharacterCtx {
                    facing_yaw: Some(0.0),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_ne!(east[0].model, north[0].model, "facing yaw rotates the runner");
        }
    }

    #[test]
    fn kind_effective_asset_binds_any_manifest_asset_with_fallback() {
        let mut scenario = Scenario::default();
        let mut make_kind = |name: &str, asset: Option<&str>| {
            scenario.kinds.insert(
                name.to_owned(),
                engine_core::KindDef {
                    behavior: engine_core::Behavior::Physics,
                    shape: None,
                    asset: asset.map(str::to_owned),
                    params: Default::default(),
                },
            );
        };
        make_kind("runner_kind", Some("runner"));
        make_kind("rounded_kind", Some("crate_rounded"));
        make_kind("big_box_kind", Some("box_big"));
        make_kind("wedge_kind", Some("ramp_wedge"));
        make_kind("broken_kind", Some("no_such_asset"));
        assert_eq!(kind_asset_name(&scenario, "runner_kind").as_deref(), Some("runner"));
        assert_eq!(kind_asset_name(&scenario, "player").as_deref(), Some("runner"));
        assert_eq!(kind_asset_name(&scenario, "crate").as_deref(), Some("crate"));
        assert_eq!(kind_asset_name(&scenario, "broken_kind").as_deref(), Some("no_such_asset"));

        let lib = engine_render::assets();
        if lib.get("crate_rounded").is_some() {
            let mut e = entity();
            e.size = 0.14;
            e.position = [0.2, -0.5, 0.1];
            e.rotation = [0.0, 25.0, 0.0];
            e.velocity = [0.0; 3];
            e.speed = 0.0;
            for (kind, parts) in [
                ("runner_kind", 8usize),
                ("rounded_kind", 1),
                ("big_box_kind", 1),
                ("wedge_kind", 1),
            ] {
                e.kind = kind.to_owned();
                let got = entity_asset_instances(lib, &scenario, &e, false, 0, 1.0 / 60.0)
                    .unwrap_or_else(|| panic!("{kind} should render asset"));
                assert_eq!(got.len(), parts, "{kind} parts");
                assert!(got.iter().all(|p| p.gpu_slot < lib.part_meshes().len() as u32));
            }
            // Unknown asset name -> fallback to shape rendering.
            e.kind = "broken_kind".to_owned();
            assert!(entity_asset_instances(lib, &scenario, &e, false, 0, 1.0 / 60.0).is_none());
            // Selection highlight tints prop parts too.
            e.kind = "rounded_kind".to_owned();
            let plain = entity_asset_instances(lib, &scenario, &e, false, 0, 1.0 / 60.0).unwrap();
            let hi = entity_asset_instances(lib, &scenario, &e, true, 0, 1.0 / 60.0).unwrap();
            assert_ne!(plain[0].color, hi[0].color);
        }
    }

    #[test]
    fn runner_v2_and_stairs_bind_via_effective_asset_and_animate() {
        let lib = engine_render::assets();
        let (Some(v2), Some(stairs)) = (lib.get("runner_v2"), lib.get("stairs")) else {
            return;
        };
        let mut scenario = Scenario::default();
        scenario.kinds.insert(
            "player".into(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Physics,
                shape: Some(engine_core::Shape::Capsule),
                asset: Some("runner_v2".into()),
                params: Default::default(),
            },
        );
        scenario.kinds.insert(
            "stairs".into(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Static,
                shape: Some(engine_core::Shape::Box),
                asset: Some("stairs".into()),
                params: Default::default(),
            },
        );
        assert_eq!(kind_asset_name(&scenario, "player").as_deref(), Some("runner_v2"));
        assert_eq!(kind_asset_name(&scenario, "stairs").as_deref(), Some("stairs"));
        let mut player = entity();
        player.id = 0;
        player.kind = "player".into();
        player.position = [1.0, -7.76, 2.0];
        player.size = 0.24;
        player.velocity = [1.5, 0.0, 1.5];
        player.speed = 2.1;
        let stairs_e = {
            let mut e = entity();
            e.id = 1;
            e.kind = "stairs".into();
            e.position = [2.0, -7.5, 1.0];
            e.size = 0.4;
            e.rotation = [0.0, 30.0, 0.0];
            e.velocity = [0.0; 3];
            e.speed = 0.0;
            e
        };
        // Runner_v2 renders 14 animated parts.
        let a = entity_asset_instances(lib, &scenario, &player, false, 0, 1.0 / 60.0).unwrap();
        assert_eq!(a.len(), 20);
        let b = entity_asset_instances(lib, &scenario, &player, false, 12, 1.0 / 60.0).unwrap();
        assert_eq!(b.len(), 20);
        assert_ne!(a[0].model, b[0].model, "run cycle advances by tick");
        let tinted = entity_asset_instances(lib, &scenario, &player, true, 0, 1.0 / 60.0).unwrap();
        assert_ne!(tinted[0].color, a[0].color, "highlight tint applies to runner_v2 parts");
        // Stairs prop renders its 8 parts; highlight and rotation apply.
        let sp = entity_asset_instances(lib, &scenario, &stairs_e, false, 0, 1.0 / 60.0).unwrap();
        assert_eq!(sp.len(), stairs.parts.len());
        assert!(sp.iter().all(|p| p.gpu_slot < lib.part_meshes().len() as u32));
        let sh = entity_asset_instances(lib, &scenario, &stairs_e, true, 0, 1.0 / 60.0).unwrap();
        assert_ne!(sh[0].color, sp[0].color);
        // Missing/invalid asset still falls back to shape rendering.
        let mut broken = stairs_e.clone();
        broken.kind = "unknown_kind".into();
        assert!(entity_asset_instances(lib, &scenario, &broken, false, 0, 1.0 / 60.0).is_none());
        // The game demo scenario binds player -> runner_v2 now.
        let (demo, _) = load_initial_scene(
            ScenePlayMode::Game,
            Some("scenarios/game_demo.toml"),
        );
        let kinds = demo.effective_kinds();
        assert_eq!(
            kinds.get("player").and_then(|k| k.effective_asset()),
            Some("runner_v2")
        );
        let _ = (v2, stairs);
    }

    #[test]
    fn game_demo_prop_visual_bounds_match_collider_bounds() {
        let lib = engine_render::assets();
        let (sc, _) = load_initial_scene(
            ScenePlayMode::Game,
            Some("scenarios/game_demo.toml"),
        );
        let sim = sc.build().expect("game_demo builds");
        let entities = compose_entities(&sc, &sim.view());
        let mut checked = 0;
        for e in entities.iter().filter(|e| e.explicit) {
            let Some(asset_name) = kind_asset_name(&sc, &e.kind) else {
                continue;
            };
            let Some(asset) = lib.get(&asset_name) else { continue };
            if asset.kind != "prop" {
                continue;
            }
            let Some(def) = sc.entities.get(e.id as usize) else { continue };
            let collider = if let Some(ramp) = def.collider_ramp {
                // Local box relative to the entity position: width across,
                // length along the ramp axis, base at -size up to -size+height.
                let (hw, hl) = match ramp.axis {
                    engine_core::RampAxis::X | engine_core::RampAxis::NegX => {
                        (ramp.length * 0.5, ramp.width * 0.5)
                    }
                    engine_core::RampAxis::Z | engine_core::RampAxis::NegZ => {
                        (ramp.width * 0.5, ramp.length * 0.5)
                    }
                };
                ([-hw, -e.size, -hl], [hw, -e.size + ramp.height, hl])
            } else if let Some(arc) = def.collider_arc {
                // Curved wall: outer-radius arc sampled over its angular range,
                // base at -size up to -size+height (matches the arc visual).
                let r_out = arc.radius + arc.thickness * 0.5;
                let (mut xmin, mut zmin, mut xmax, mut zmax) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for i in 0..=24 {
                    let a = (arc.start_angle + arc.arc_deg * i as f32 / 24.0).to_radians();
                    let (x, z) = (r_out * a.cos(), r_out * a.sin());
                    xmin = xmin.min(x);
                    xmax = xmax.max(x);
                    zmin = zmin.min(z);
                    zmax = zmax.max(z);
                }
                ([xmin, -e.size, zmin], [xmax, -e.size + arc.height, zmax])
            } else if let Some((lo, hi)) = collider_boxes_union(def) {
                (lo, hi)
            } else {
                let shape = sc
                    .effective_kinds()
                    .get(&e.kind)
                    .map(|k| k.effective_shape());
                if !matches!(shape, Some(engine_core::Shape::Box | engine_core::Shape::Cube)) {
                    continue;
                }
                ([-e.size; 3], [e.size; 3])
            };
            let parts = entity_asset_instances(lib, &sc, e, false, 0, 1.0 / 60.0).unwrap();
            let mut vlo = [f32::INFINITY; 3];
            let mut vhi = [f32::NEG_INFINITY; 3];
            for (part, inst) in asset.parts.iter().zip(parts.iter()) {
                let m = inst.model;
                for v in &part.vertices {
                    for a in 0..3 {
                        let w = m[12 + a]
                            + m[a] * v[0]
                            + m[4 + a] * v[1]
                            + m[8 + a] * v[2]
                            - e.position[a];
                        vlo[a] = vlo[a].min(w);
                        vhi[a] = vhi[a].max(w);
                    }
                }
            }
            // Physics treats `collider_boxes` as world-axis AABBs (entity
            // rotation is ignored), so visual world bounds must equal the
            // collider union directly (both relative to the entity position).
            let (clo, chi) = collider;
            for a in 0..3 {
                assert!(
                    (vlo[a] - clo[a]).abs() < 0.02
                        && (vhi[a] - chi[a]).abs() < 0.02,
                    "{}#{} rot {:?} axis {a}: visual [{:.3},{:.3}] vs collider [{:.3},{:.3}]",
                    e.kind, e.id, e.rotation, vlo[a], vhi[a], clo[a], chi[a]
                );
            }
            checked += 1;
        }
        assert!(checked >= 8, "checked {checked} prop entities in game_demo");
    }

    #[test]
    fn rotated_wall_tall_visual_matches_world_collider_and_room_panels_meet() {
        let lib = engine_render::assets();
        if lib.get("wall_tall").is_none() {
            return;
        }
        let sc = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.wall_tall]
behavior = "static"
shape = "box"
asset = "wall_tall"
params = { size = { type = "f32", default = 0.5, min = 0.05, max = 1.0 } }

[[entities]]
kind = "wall_tall"
position = [0.0, 0.0, 0.0]
rotation = [0.0, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 1.0, 0.125] }]

[[entities]]
kind = "wall_tall"
position = [4.0, 0.0, 0.0]
rotation = [0.0, 90.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.125, 1.0, 1.0] }]

[[entities]]
kind = "wall_tall"
position = [4.0, 0.0, 2.0]
rotation = [0.0, 90.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.125, 1.0, 1.0] }]

[[entities]]
kind = "wall_tall"
position = [5.0, 0.0, 2.0]
rotation = [0.0, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 1.0, 0.125] }]
"#,
        )
        .unwrap();
        let sim = sc.build().expect("rotated wall scenario builds");
        let entities = compose_entities(&sc, &sim.view());
        let asset = lib.get("wall_tall").unwrap();
        let world_aabb = |idx: usize| -> ([f32; 3], [f32; 3]) {
            let e = &entities[idx];
            let parts = entity_asset_instances_full(
                &lib,
                &sc,
                e,
                false,
                0,
                1.0 / 60.0,
                &CharacterCtx::default(),
            )
            .unwrap();
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for (part, inst) in asset.parts.iter().zip(parts.iter()) {
                let m = inst.model;
                for v in &part.vertices {
                    for a in 0..3 {
                        let w = m[12 + a]
                            + m[a] * v[0]
                            + m[4 + a] * v[1]
                            + m[8 + a] * v[2];
                        lo[a] = lo[a].min(w);
                        hi[a] = hi[a].max(w);
                    }
                }
            }
            (lo, hi)
        };
        // Unrotated wall: 2 m along X, 0.25 m thick along Z.
        let (lo0, hi0) = world_aabb(0);
        assert!((hi0[0] - lo0[0] - 2.0).abs() < 0.02, "unrotated x span {:?}", (lo0, hi0));
        assert!((hi0[2] - lo0[2] - 0.25).abs() < 0.02, "unrotated z span {:?}", (lo0, hi0));
        // Rotated wall: physics collider is world-axis 0.25 X x 2 Z, so the
        // visual must span Z (not double-rotate back to X).
        let (lo1, hi1) = world_aabb(1);
        assert!((lo1[0] - 3.875).abs() < 0.02 && (hi1[0] - 4.125).abs() < 0.02, "rotated x {:?}", (lo1, hi1));
        assert!((lo1[2] + 1.0).abs() < 0.02 && (hi1[2] - 1.0).abs() < 0.02, "rotated z {:?}", (lo1, hi1));
        // Adjacent rotated panels meet edge-to-edge (no Z gap: 0..2 / 2..4).
        let (lo2, hi2) = world_aabb(2);
        assert!((lo2[2] - 1.0).abs() < 0.02 && (hi2[2] - 3.0).abs() < 0.02, "second rotated z {:?}", (lo2, hi2));
        assert!((hi1[2] - lo2[2]).abs() < 0.02, "rotated panels meet: {} vs {}", hi1[2], lo2[2]);
        // Corner: rotated wall and perpendicular unrotated wall overlap/touch.
        let (lo3, hi3) = world_aabb(3);
        let overlap_x = hi1[0].min(hi3[0]) - lo1[0].max(lo3[0]);
        let overlap_z = hi2[2].min(hi3[2]) - lo2[2].max(lo3[2]);
        assert!(overlap_x > 0.0 && overlap_z > 0.0, "corner walls meet: {overlap_x} x {overlap_z}");
    }

    #[test]
    fn box_props_fill_cube_collider_and_collider_boxes_props_keep_mapping() {
        let lib = engine_render::assets();
        let (Some(box_big), Some(ramp)) = (lib.get("box_big"), lib.get("ramp_wedge")) else {
            return;
        };
        let mut scenario = Scenario::default();
        scenario.kinds.insert(
            "box_big".into(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Static,
                shape: Some(engine_core::Shape::Cube),
                asset: Some("box_big".into()),
                params: Default::default(),
            },
        );
        scenario.kinds.insert(
            "ramp_wedge".into(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Static,
                shape: Some(engine_core::Shape::Box),
                asset: Some("ramp_wedge".into()),
                params: Default::default(),
            },
        );
        scenario.entities.push(engine_core::EntityDef {
            kind: "box_big".into(),
            position: [0.0, -7.55, 0.0],
            velocity: None,
            rotation: [0.0; 3],
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            params: Default::default(),
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        scenario.entities.push(engine_core::EntityDef {
            kind: "ramp_wedge".into(),
            position: [1.8, -7.65, -4.0],
            velocity: None,
            rotation: [0.0; 3],
            name: None,
            tags: Vec::new(),
            collider_boxes: vec![engine_core::ColliderBox {
                center: [0.0, 0.0, 0.0],
                half_extents: [0.35, 0.14, 0.25],
            }],
            collider_ramp: None,
            params: Default::default(),
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        let mut e_box = entity();
        e_box.id = 0;
        e_box.kind = "box_big".into();
        e_box.position = [0.0, -7.55, 0.0];
        e_box.size = 0.45;
        e_box.rotation = [0.0; 3];
        let got = entity_asset_instances(lib, &scenario, &e_box, false, 0, 1.0 / 60.0).unwrap();
        let expected = build_prop_instances_box_fit(box_big, e_box.position, 0.45, [0.0; 3], None);
        assert_eq!(got, expected, "box_big fills cube collider per axis");
        let tinted = entity_asset_instances(lib, &scenario, &e_box, true, 0, 1.0 / 60.0).unwrap();
        assert_ne!(tinted[0].color, got[0].color);
        // Props with collider_boxes (ramp_wedge/stairs) keep the existing mapping.
        let mut e_ramp = entity();
        e_ramp.id = 1;
        e_ramp.kind = "ramp_wedge".into();
        e_ramp.position = [1.8, -7.65, -4.0];
        e_ramp.size = 0.35;
        e_ramp.rotation = [0.0; 3];
        let got = entity_asset_instances(lib, &scenario, &e_ramp, false, 0, 1.0 / 60.0).unwrap();
        let expected = build_prop_instances_fitted(
            ramp,
            e_ramp.position,
            [0.0; 3],
            [-0.35, -0.14, -0.25],
            [0.35, 0.14, 0.25],
            None,
        );
        assert_eq!(got, expected, "collider_boxes prop fits collider union bounds");
    }

    #[test]
    fn real_game_demo_stairs_selects_stairs_clips_in_render_pipeline() {
        use engine_render::CharacterState;
        let lib = engine_render::assets();
        let Some(runner) = lib.get("runner_v2") else { return };
        assert!(
            runner.stairs_up.is_some() && runner.stairs_down.is_some(),
            "real runner_v2.json must carry stairs_up/stairs_down"
        );
        let (sc, _) = load_initial_scene(ScenePlayMode::Game, Some("scenarios/game_demo.toml"));
        let fps = crate::stairs::scenario_stair_footprints(&sc);
        assert_eq!(fps.len(), 1, "game_demo has exactly one stairs entity");
        let fp = fps[0];
        // Footprint follows the scenario's stairs placement (layout-agnostic).
        let stairs_def = sc
            .entities
            .iter()
            .find(|d| crate::stairs::is_stairs_entity(&sc, d))
            .expect("game_demo stairs entity");
        assert_eq!(fp.center, [stairs_def.position[0], stairs_def.position[2]]);
        assert_eq!(fp.half, [0.6, 0.9]);
        assert_eq!(crate::stairs::ascent_dir(&fp), [0.0, 1.0]);

        let mut e = entity();
        e.id = 0;
        e.kind = "player".into();
        e.position = [fp.center[0] + 0.13, -7.44, fp.center[1] - 0.78]; // on the stairs, low side
        e.rotation = [0.0; 3];
        e.size = 0.24;
        e.speed = 2.0;
        e.velocity = [0.0, 1.2, 2.0];
        let frac = 11.0 / 24.0;
        let jump_dur = runner.jump.as_ref().map(|j| j.duration_seconds).unwrap_or(0.666667);
        let jt = engine_render::jump_phase_time_with_speed(1.2, jump_dur, 4.7);
        let pose_of = |ctx: CharacterCtx, e: &EditorEntity| {
            entity_asset_instances_full(lib, &sc, e, false, 0, 1.0 / 60.0, &ctx).unwrap()
        };
        let ctx_up = CharacterCtx {
            grounded: true,
            run_time: Some(frac),
            jumping: false,
            vertical_velocity: 1.2,
            jump_speed: 4.7,
            stairs: crate::stairs::stair_motion_at(&fps, e.position[0], e.position[2], [e.velocity[0], e.velocity[2]]),
            ..Default::default()
        };
        assert_eq!(ctx_up.stairs, Some(engine_render::StairsDir::Up));
        let got_up = pose_of(ctx_up, &e);
        let want_up = build_character_instances_state(
            runner, e.position, e.size, e.rotation[1], CharacterState::StairsUp, frac, jt, None,
        );
        assert_eq!(got_up, want_up, "climbing inside the real stairs footprint renders the stairs_up clip");
        let got_run = pose_of(CharacterCtx { stairs: None, ..ctx_up }, &e);
        let want_run = build_character_instances_state(
            runner, e.position, e.size, e.rotation[1], CharacterState::Run, frac, jt, None,
        );
        assert_eq!(got_run, want_run);
        assert_ne!(got_up, got_run, "stairs_up pose differs from Run (not falling back)");

        // Descending inside the footprint -> stairs_down clip.
        e.velocity = [0.0, -0.6, -2.0];
        let ctx_down = CharacterCtx {
            vertical_velocity: -0.6,
            stairs: crate::stairs::stair_motion_at(&fps, e.position[0], e.position[2], [e.velocity[0], e.velocity[2]]),
            ..ctx_up
        };
        assert_eq!(ctx_down.stairs, Some(engine_render::StairsDir::Down));
        let got_down = pose_of(ctx_down, &e);
        let jt_down = engine_render::jump_phase_time_with_speed(-0.6, jump_dur, 4.7);
        let want_down = build_character_instances_state(
            runner, e.position, e.size, e.rotation[1], CharacterState::StairsDown, frac, jt_down, None,
        );
        assert_eq!(got_down, want_down, "descending inside the real stairs footprint renders stairs_down");
        assert_ne!(got_down, got_up);

        // Standing on the stairs (zero velocity) -> Idle; jump press still
        // wins over stairs.
        e.velocity = [0.0, 0.0, 0.0];
        let ctx_idle = CharacterCtx { run_time: Some(frac), stairs: ctx_up.stairs, ..ctx_up };
        let got_idle = pose_of(ctx_idle, &e);
        let want_idle = build_character_instances_state(
            runner, e.position, e.size, e.rotation[1], CharacterState::Idle, frac, jt_down, None,
        );
        assert_eq!(got_idle, want_idle);
        let ctx_jump = CharacterCtx { jumping: true, vertical_velocity: 4.5, run_time: Some(frac), stairs: ctx_up.stairs, ..ctx_up };
        let got_jump = pose_of(ctx_jump, &e);
        let jt_jump = engine_render::jump_phase_time_with_speed(4.5, jump_dur, 4.7);
        let want_jump = build_character_instances_state(
            runner, e.position, e.size, e.rotation[1], CharacterState::Jump, frac, jt_jump, None,
        );
        assert_eq!(got_jump, want_jump, "jump press takes precedence over stairs");
    }

    #[test]
    fn ramp_collider_visual_matches_footprint_and_uphill_end() {
        let lib = engine_render::assets();
        let Some(asset) = lib.get("ramp_wedge") else { return };
        let (sc, _) = load_initial_scene(ScenePlayMode::Game, Some("scenarios/game_demo.toml"));
        let sim = sc.build().expect("game_demo builds");
        let entities = compose_entities(&sc, &sim.view());
        let ramp_e = entities
            .iter()
            .find(|e| e.kind == "ramp_wedge" && sc.entities.get(e.id as usize).is_some_and(|d| d.collider_ramp.is_some()))
            .expect("game_demo has walkable ramp entity");
        let def = &sc.entities[ramp_e.id as usize];
        let r = def.collider_ramp.expect("ramp collider");
        assert_eq!(r.axis, engine_core::RampAxis::NegZ);
        let parts = entity_asset_instances(lib, &sc, ramp_e, false, 0, 1.0 / 60.0).unwrap();
        let world_bounds = |parts: &[PartInstance]| {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for (part, inst) in asset.parts.iter().zip(parts.iter()) {
                let m = inst.model;
                for v in &part.vertices {
                    for a in 0..3 {
                        let w = m[12 + a] + m[a] * v[0] + m[4 + a] * v[1] + m[8 + a] * v[2];
                        lo[a] = lo[a].min(w);
                        hi[a] = hi[a].max(w);
                    }
                }
            }
            (lo, hi)
        };
        let (lo, hi) = world_bounds(&parts);
        let base_y = def.position[1] - ramp_e.size; // -8.0 floor
        let (cx, cz) = (def.position[0], def.position[2]);
        let expect_lo = [cx - r.width * 0.5, base_y, cz - r.length * 0.5];
        let expect_hi = [cx + r.width * 0.5, base_y + r.height, cz + r.length * 0.5];
        for a in 0..3 {
            assert!(
                (lo[a] - expect_lo[a]).abs() < 0.02 && (hi[a] - expect_hi[a]).abs() < 0.02,
                "ramp axis {a}: visual [{:.4},{:.4}] vs collider [{:.4},{:.4}] (must NOT cube-fill ±size)",
                lo[a], hi[a], expect_lo[a], expect_hi[a]
            );
        }
        // Height is the wedge height (0.2547), not the 2*size (0.7) cube fill.
        assert!((hi[1] - lo[1] - r.height).abs() < 0.02);
        assert!((hi[1] - lo[1]) < 0.3, "ramp visual is not enlarged to a 0.7 cube");
        // Ascends toward -Z (uphill axis "-z"): high end is at the -Z side.
        let mut high_at_neg_z = f32::NEG_INFINITY;
        let mut low_at_pos_z = f32::INFINITY;
        for (part, inst) in asset.parts.iter().zip(parts.iter()) {
            let m = inst.model;
            for v in &part.vertices {
                let wz = m[14] + m[2] * v[0] + m[6] * v[1] + m[10] * v[2];
                let wy = m[13] + m[1] * v[0] + m[5] * v[1] + m[9] * v[2];
                if wz < cz - r.length * 0.35 {
                    high_at_neg_z = high_at_neg_z.max(wy);
                }
                if wz > cz + r.length * 0.35 {
                    low_at_pos_z = low_at_pos_z.min(wy);
                }
            }
        }
        assert!((high_at_neg_z - expect_hi[1]).abs() < 0.02, "high end at -Z: {high_at_neg_z}");
        assert!((low_at_pos_z - base_y).abs() < 0.02, "low end at +Z on floor: {low_at_pos_z}");

        // Axis rotation mapping for the other ramp axes (same builder).
        let pos = [2.0, -7.65, -4.0];
        for (axis, uphill) in [
            (engine_core::RampAxis::X, [1.0, 0.0]),
            (engine_core::RampAxis::NegX, [-1.0, 0.0]),
            (engine_core::RampAxis::Z, [0.0, 1.0]),
        ] {
            let p = build_prop_instances_ramp(asset, pos, 0.35, r.width, r.length, r.height, uphill, None);
            let (lo, hi) = world_bounds(&p);
            let (hx, hz) = match axis {
                engine_core::RampAxis::X | engine_core::RampAxis::NegX => (r.length * 0.5, r.width * 0.5),
                _ => (r.width * 0.5, r.length * 0.5),
            };
            assert!((lo[0] - (pos[0] - hx)).abs() < 0.02 && (hi[0] - (pos[0] + hx)).abs() < 0.02, "{axis:?} x");
            assert!((lo[2] - (pos[2] - hz)).abs() < 0.02 && (hi[2] - (pos[2] + hz)).abs() < 0.02, "{axis:?} z");
            assert!((lo[1] - (pos[1] - 0.35)).abs() < 0.02 && (hi[1] - (pos[1] - 0.35 + r.height)).abs() < 0.02, "{axis:?} y");
            // Top end toward the uphill side.
            let mut top_along = 0.0f32;
            let mut max_y = f32::NEG_INFINITY;
            for (part, inst) in asset.parts.iter().zip(p.iter()) {
                let m = inst.model;
                for v in &part.vertices {
                    let wy = m[13] + m[1] * v[0] + m[5] * v[1] + m[9] * v[2];
                    let wx = m[12] + m[0] * v[0] + m[4] * v[1] + m[8] * v[2];
                    let wz = m[14] + m[2] * v[0] + m[6] * v[1] + m[10] * v[2];
                    if wy > max_y {
                        max_y = wy;
                        top_along = (wx - pos[0]) * uphill[0] + (wz - pos[2]) * uphill[1];
                    }
                }
            }
            assert!(top_along > r.length * 0.3, "{axis:?}: top toward uphill ({top_along})");
        }
    }

    #[test]
    fn mechanics_arc_visual_matches_arc_collider_and_door_swings() {
        let lib = engine_render::assets();
        let (sc, _) = load_initial_scene(ScenePlayMode::Game, Some("scenarios/mechanics_demo.toml"));
        let mut sim = sc.build().expect("mechanics_demo builds");
        let entities = compose_entities(&sc, &sim.view());
        // Curved wall: rendered as a quarter arc in +X/+Z (not a box-fill cube).
        let arc_e = entities
            .iter()
            .find(|e| e.kind == "wall_curved")
            .expect("wall_curved entity");
        let def = &sc.entities[arc_e.id as usize];
        let arc = def.collider_arc.expect("collider_arc");
        let asset = lib.get("wall_curved").expect("wall_curved asset");
        let parts = entity_asset_instances(lib, &sc, arc_e, false, 0, 1.0 / 60.0).unwrap();
        let (mut rmin, mut rmax) = (f32::INFINITY, 0.0f32);
        let (mut ymin, mut ymax) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut amin, mut amax) = (f32::INFINITY, f32::NEG_INFINITY);
        for (part, inst) in asset.parts.iter().zip(parts.iter()) {
            let m = inst.model;
            for v in &part.vertices {
                let w = [0, 1, 2].map(|a| m[12 + a] + m[a] * v[0] + m[4 + a] * v[1] + m[8 + a] * v[2]);
                let dx = w[0] - def.position[0];
                let dz = w[2] - def.position[2];
                let r = (dx * dx + dz * dz).sqrt();
                rmin = rmin.min(r);
                rmax = rmax.max(r);
                ymin = ymin.min(w[1]);
                ymax = ymax.max(w[1]);
                let ang = dz.atan2(dx).to_degrees().rem_euclid(360.0);
                amin = amin.min(ang);
                amax = amax.max(ang);
            }
        }
        let r_out = arc.radius + arc.thickness * 0.5;
        let base_y = def.position[1] - arc_e.size;
        assert!((rmax - r_out).abs() < 0.02, "arc outer radius {rmax} vs collider {r_out}");
        assert!(rmin > 0.8 && rmin < r_out - 0.15, "arc has thickness (no solid cube): {rmin}");
        assert!((ymax - ymin - arc.height).abs() < 0.02, "arc height {}", ymax - ymin);
        assert!((ymin - base_y).abs() < 0.02, "arc base on floor: {ymin} vs {base_y}");
        assert!(amin >= 358.0 || amin >= 0.0, "arc angles within quadrant: {amin}..{amax}");
        assert!(amax <= 92.0, "arc spans 90deg: {amin}..{amax}");

        // Button -> door: walk from spawn onto the button (+Z), door progress
        // rises and the visual door swings about its hinge (rotation changes,
        // hinge edge stays put).
        let door_id = sc
            .entities
            .iter()
            .position(|d| d.door.is_some())
            .expect("door entity") as u32;
        let button_id = sc
            .entities
            .iter()
            .position(|d| d.trigger_door.is_some())
            .expect("button entity");
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut session = engine_game::GameSession::load(
            &root.join("scenarios/mechanics_demo.game.toml"),
            &sc,
        )
        .expect("sidecar");
        let fwd = engine_game::GameInput::new(false, false, true, false, false);
        let mut max_progress = 0.0f32;
        for _ in 0..120 {
            let before = sim.door_progress(door_id).unwrap_or(0.0);
            session.advance(&mut sim, fwd).expect("advance");
            if let Some(p) = sim.door_progress(door_id) {
                max_progress = max_progress.max(p);
                if p >= 0.9 || (before >= 0.5 && p < 0.5) {
                    break;
                }
            }
        }
        let _ = button_id;
        let progress = sim.door_progress(door_id).unwrap_or(0.0);
        assert!(max_progress >= 0.5, "standing/walking over the button opens the door: {max_progress}");
        let mut world = compose_entities(&sc, &sim.view());
        let closed_door = world.iter().find(|e| e.id == door_id).unwrap().clone();
        apply_door_visuals(&sim, &sc, &mut world);
        let vis = world.iter().find(|e| e.id == door_id).unwrap();
        let def = &sc.entities[door_id as usize];
        let expect_ang = 90.0 * progress.clamp(0.0, 1.0);
        assert!((vis.rotation[1] - (def.rotation[1] + expect_ang)).abs() < 1e-3,
            "door swings by progress: {} vs {}", vis.rotation[1], expect_ang);
        let moved = ((vis.position[0] - closed_door.position[0]).powi(2)
            + (vis.position[2] - closed_door.position[2]).powi(2))
        .sqrt();
        assert!(moved > 0.2, "door panel visibly moved/rotated about hinge: {moved:.3}");
    }

    #[test]
    fn door_swing_closed_flush_open_90_away_from_player_and_smooth_both_ways() {
        let sc = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 8.0

[kinds.door]
behavior = "static"
shape = "box"
asset = "door"
params = { size = { type = "f32", default = 0.5, min = 0.05, max = 1.0 } }

[kinds.crate]
behavior = "physics"
shape = "cube"
asset = "crate"
params = { size = { type = "f32", default = 0.2, min = 0.08, max = 0.5 } }

[[entities]]
kind = "door"
name = "gate"
position = [4.0, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.5, 0.8, 0.06] }]
door = { open = "swing", interact = true }

[[entities]]
kind = "crate"
position = [-5.0, 0.0, 0.0]
velocity = [0.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        let lib = engine_render::assets();
        let Some(asset) = lib.get("door") else { return };
        // Metadata parsed (90 clamped from stale 95 asset metadata too).
        let meta = asset.door.as_ref().expect("door metadata");
        assert_eq!(meta.open_mode, "swing");
        assert_eq!(meta.hinge_pivot, [-0.5, 0.0, 0.0]);
        assert!((meta.open_angle_deg - 90.0).abs() < 1e-6);
        assert_eq!(meta.open_dir, [0.0, 0.0, -1.0]);
        let door_id = 0u32;
        let def = &sc.entities[0];

        let door_aabb = |e: &EditorEntity| -> ([f32; 3], [f32; 3]) {
            let parts = entity_asset_instances_full(
                lib,
                &sc,
                e,
                false,
                0,
                1.0 / 60.0,
                &CharacterCtx::default(),
            )
            .expect("door parts");
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for (part, inst) in asset.parts.iter().zip(parts.iter()) {
                let m = inst.model;
                for v in &part.vertices {
                    for a in 0..3 {
                        let w = m[12 + a]
                            + m[a] * v[0]
                            + m[4 + a] * v[1]
                            + m[8 + a] * v[2];
                        lo[a] = lo[a].min(w);
                        hi[a] = hi[a].max(w);
                    }
                }
            }
            (lo, hi)
        };
        let flush = |e: &EditorEntity| {
            let (lo, hi) = door_aabb(e);
            let p = def.position;
            assert!((lo[0] - (p[0] - 0.5)).abs() < 0.02 && (hi[0] - (p[0] + 0.5)).abs() < 0.02, "closed x {:?}", (lo, hi));
            assert!((lo[2] - (p[2] - 0.06)).abs() < 0.02 && (hi[2] - (p[2] + 0.06)).abs() < 0.02, "closed z {:?}", (lo, hi));
            assert!((lo[1] - (p[1] - 0.8)).abs() < 0.02 && (hi[1] - (p[1] + 0.8)).abs() < 0.02, "closed y {:?}", (lo, hi));
        };

        let mut sim = sc.build().unwrap();
        assert_eq!(sim.door_progress(door_id), Some(0.0));
        let mut ents = compose_entities(&sc, &sim.view());
        let mut mem = DoorSwingMemory::default();
        apply_door_visuals_with(&sim, &sc, &mut ents, Some([4.0, 0.0, 2.0]), &mut mem);
        let closed = ents[0].clone();
        assert_eq!(closed.position, def.position);
        assert_eq!(closed.rotation[1], 0.0);
        flush(&closed);

        // Player on +Z: default open_dir -Z swings away from them (+90).
        assert_eq!(sim.toggle_interact_door(door_id), Some(true));
        let mut prev_angle = 0.0f32;
        let mut max_abs = 0.0f32;
        let mut reached_full = false;
        for _ in 0..24 {
            sim.step_n(1);
            let p = sim.door_progress(door_id).unwrap();
            let mut ents = compose_entities(&sc, &sim.view());
            apply_door_visuals_with(&sim, &sc, &mut ents, Some([4.0, 0.0, 2.0]), &mut mem);
            let e = &ents[0];
            let ang = e.rotation[1];
            assert!(ang >= prev_angle - 1e-4, "monotonic open: {prev_angle} -> {ang} at p={p}");
            assert!(ang <= 90.0 + 1e-4, "never overshoots 90: {ang}");
            prev_angle = ang;
            max_abs = max_abs.max(ang.abs());
            if p >= 1.0 {
                reached_full = true;
                assert!((ang - 90.0).abs() < 1e-4, "exactly 90 at full open: {ang}");
                let (lo, hi) = door_aabb(e);
                // Hinge at left edge stays fixed; panel opens toward -Z at (pos.x-0.5, pos.z).
                assert!((lo[0] - (def.position[0] - 0.5 - 0.06)).abs() < 0.02 && (hi[0] - (def.position[0] - 0.5 + 0.06)).abs() < 0.02, "open90 x {:?}", (lo, hi));
                assert!((lo[2] - (def.position[2] - 1.0)).abs() < 0.02 && (hi[2] - def.position[2]).abs() < 0.02, "open90 z {:?}", (lo, hi));
                break;
            }
        }
        assert!(reached_full && (max_abs - 90.0).abs() < 1e-4, "door reached 90: {max_abs}");

        // Latching: player moves to the other side mid-open -> sign stays put.
        let mut ents_mid = compose_entities(&sc, &sim.view());
        let mut mem_mid = DoorSwingMemory::default();
        apply_door_visuals_with(&sim, &sc, &mut ents_mid, Some([4.0, 0.0, -2.0]), &mut mem_mid);
        let sign_latched = ents_mid[0].rotation[1];
        apply_door_visuals_with(&sim, &sc, &mut ents_mid, Some([4.0, 0.0, 2.0]), &mut mem_mid);
        assert_eq!(ents_mid[0].rotation[1], sign_latched, "swing sign latched while open");

        // Closing: progress 1 -> 0 smoothly returns exactly to the flush pose.
        assert_eq!(sim.toggle_interact_door(door_id), Some(false));
        prev_angle = 90.0;
        let mut reached_closed = false;
        for _ in 0..24 {
            sim.step_n(1);
            let p = sim.door_progress(door_id).unwrap();
            let mut ents = compose_entities(&sc, &sim.view());
            apply_door_visuals_with(&sim, &sc, &mut ents, Some([4.0, 0.0, -2.0]), &mut mem);
            let ang = ents[0].rotation[1];
            assert!(ang <= prev_angle + 1e-4, "monotonic close: {prev_angle} -> {ang} at p={p}");
            assert!(ang.abs() <= 90.0 + 1e-4, "close never overshoots: {ang}");
            prev_angle = ang;
            if p <= 0.0 {
                reached_closed = true;
                assert_eq!(ents[0].rotation[1], 0.0);
                assert_eq!(ents[0].position, def.position);
                flush(&ents[0]);
                break;
            }
        }
        assert!(reached_closed, "door closed back to progress 0");

        // Fresh open with the player on -Z: flips to -90 toward +Z (away).
        let mut mem_neg = DoorSwingMemory::default();
        let mut sim2 = sc.build().unwrap();
        assert_eq!(sim2.toggle_interact_door(door_id), Some(true));
        for _ in 0..24 {
            sim2.step_n(1);
            if sim2.door_progress(door_id).is_some_and(|p| p >= 1.0) {
                break;
            }
        }
        let mut ents2 = compose_entities(&sc, &sim2.view());
        apply_door_visuals_with(&sim2, &sc, &mut ents2, Some([4.0, 0.0, -2.0]), &mut mem_neg);
        assert!((ents2[0].rotation[1] + 90.0).abs() < 1e-4, "opposite side -> -90: {}", ents2[0].rotation[1]);
        let (lo, hi) = door_aabb(&ents2[0]);
        assert!((lo[0] - (def.position[0] - 0.5 - 0.06)).abs() < 0.02, "open-90 hinge x {:?}", (lo, hi));
        assert!((lo[2] - def.position[2]).abs() < 0.02 && (hi[2] - (def.position[2] + 1.0)).abs() < 0.02, "open-90 swings +Z {:?}", (lo, hi));
    }

    #[test]
    fn camera_framing_fits_scenario_spread_and_empty_fallback() {
        let mut s = Scenario::default();
        s.half_extent = 8.0;
        s.kinds.insert(
            "player".into(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Physics,
                shape: Some(engine_core::Shape::Capsule),
                asset: Some("runner".into()),
                params: Default::default(),
            },
        );
        s.entities.push(engine_core::EntityDef {
            kind: "player".into(),
            position: [-3.0, -7.6, -3.0],
            velocity: None,
            rotation: [0.0; 3],
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            params: Default::default(),
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        s.entities.push(engine_core::EntityDef {
            kind: "crate".into(),
            position: [4.3, -7.7, 4.2],
            velocity: None,
            rotation: [0.0; 3],
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            params: Default::default(),
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        let cam = frame_scenario(&s);
        assert!(cam.target[0] > -1.0 && cam.target[0] < 2.0, "{:?}", cam.target);
        assert!(cam.target[1] < -6.0, "target y {}", cam.target[1]);
        assert!(
            (4.0..=14.0).contains(&cam.distance) && cam.distance > 8.0,
            "distance {}",
            cam.distance
        );
        assert!(cam.pitch > 0.5);
        // Empty scenario falls back to half_extent-based framing.
        let mut empty = Scenario::default();
        empty.half_extent = 8.0;
        let empty_cam = frame_scenario(&empty);
        assert_eq!(empty_cam.target, [0.0, 0.0, 0.0]);
        assert!((4.0..=14.0).contains(&empty_cam.distance));
        let small = frame_scenario(&Scenario::default());
        assert!(small.distance <= empty_cam.distance);
    }


    #[test]
    fn axis_gizmo_layout_rect_top_right_and_passive() {
        let vp = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let r = axis_gizmo_rect(vp);
        assert!((r.width() - AXIS_GIZMO_SIZE).abs() < 1e-4);
        assert!((r.height() - AXIS_GIZMO_SIZE).abs() < 1e-4);
        assert!((vp.right() - r.right() - AXIS_GIZMO_MARGIN).abs() < 1e-4);
        assert!((r.top() - vp.top() - AXIS_GIZMO_MARGIN).abs() < 1e-4);
        assert!(vp.contains_rect(r));
        // Works after panel insets (any viewport rect).
        let vp2 = egui::Rect::from_min_size(egui::pos2(230.0, 40.0), egui::vec2(500.0, 400.0));
        let r2 = axis_gizmo_rect(vp2);
        assert!(vp2.contains_rect(r2));
        assert!((vp2.right() - r2.right() - AXIS_GIZMO_MARGIN).abs() < 1e-4);
    }

    #[test]
    fn highlight_summary_matches_shared_constants() {
        let summary = highlight_summary();
        assert!(summary.contains("1.06×"), "{summary}");
        assert!(summary.contains("exact mesh/rotation"), "{summary}");
        assert!(summary.contains(&selected_color_hex()), "{summary}");
        assert!(!summary.contains("1.8"), "{summary}");
    }

    #[test]
    fn bottom_tabs_are_four_and_parked_tools_live_in_side_panels() {
        let labels: Vec<&str> = BottomTab::ALL.iter().map(|(_, label)| *label).collect();
        assert_eq!(
            labels,
            vec!["Simulation", "Data", "Performance", "Status/Log"]
        );
        assert!(!labels.iter().any(|l| l.contains("Not in development")));
        assert_eq!(
            crate::layout::RightSection::order(true).last(),
            Some(&crate::layout::RightSection::NotInDevelopment)
        );
        assert_eq!(
            crate::layout::RightSection::order(false).last(),
            Some(&crate::layout::RightSection::NotInDevelopment)
        );
        // Right panel order includes GAME only in Game sub-mode, above the
        // parked section and below the standard sections.
        assert!(!crate::layout::RightSection::order(false)
            .contains(&crate::layout::RightSection::Game));
        assert!(crate::layout::RightSection::order(true)
            .contains(&crate::layout::RightSection::Game));
    }

    #[test]
    fn entity_name_tags_edit_roundtrip_hash_neutral() {
        let mut s = Scenario::default();
        s.add_entity("particle", [0.0; 3]).unwrap();
        let h0 = s.build().unwrap().state_hash();
        s.set_entity_name(0, Some("hero")).unwrap();
        s.set_entity_tags(0, vec!["red".into(), "fast".into()]).unwrap();
        assert_eq!(s.build().unwrap().state_hash(), h0, "name/tags are hash-neutral");
        let path = std::env::temp_dir().join("engine_app_meta_roundtrip.toml");
        s.save(&path).unwrap();
        let loaded = Scenario::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.entities[0].name.as_deref(), Some("hero"));
        assert_eq!(loaded.entities[0].tags, vec!["red", "fast"]);
        assert_eq!(loaded.build().unwrap().state_hash(), h0);
        // Clearing name and rejecting invalid tags.
        let mut c = loaded.clone();
        c.set_entity_name(0, None).unwrap();
        assert!(c.entities[0].name.is_none());
        assert!(c.set_entity_tags(0, vec!["".into()]).is_err());
        assert!(c.set_entity_tags(0, vec!["a".into(), "a".into()]).is_err());
        // Compose exposes metadata on EditorEntity for explicit entities.
        let sim = loaded.build().unwrap();
        let ents = compose_entities(&loaded, &sim.view());
        assert_eq!(ents[0].name.as_deref(), Some("hero"));
        assert_eq!(ents[0].tags, vec!["red", "fast"]);
    }

    #[test]
    fn narrow_left_panel_actions_and_assets_folder_button_fit() {
        use eframe::egui;
        for width in [148.0f32, 160.0, 260.0] {
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 420.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let start = ui.min_rect().min.x;
                        let _ = outliner_actions_ui(ui, true, true);
                        let used = ui.min_rect().max.x - start;
                        assert!(
                            used <= width + 0.8,
                            "outliner actions overflow at width {width}: used {used}"
                        );
                        let resp = palette_assets_folder_button(ui, 15);
                        assert!(
                            resp.rect.width() >= width - 0.5,
                            "assets folder button full width at {width}: {}",
                            resp.rect.width()
                        );
                        assert!(
                            resp.rect.height() >= 33.0,
                            "assets folder button tall at {width}: {}",
                            resp.rect.height()
                        );
                        // Disabled state at narrow width must not overflow either.
                        let _ = outliner_actions_ui(ui, false, false);
                        let used2 = ui.min_rect().max.x - start;
                        assert!(
                            used2 <= width + 0.8,
                            "outliner actions overflow (disabled) at {width}: used {used2}"
                        );
                    },
                );
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn selected_entity_gets_distinct_highlight_instance() {
        let e = entity();
        let scenario = Scenario::default();
        let normal = entity_instance(&scenario, &e, false);
        let selected = entity_instance(&scenario, &e, true);
        assert_eq!(normal.position, e.position);
        assert_eq!(selected.position, e.position);
        assert_eq!(selected.shape(), normal.shape());
        assert_eq!(selected.rotation, normal.rotation);
        assert!((selected.scale / normal.scale - HIGHLIGHT_SCALE).abs() < 1e-6);
        assert_ne!(selected.color, normal.color);
        assert_eq!(selected.color, SELECTED_COLOR);
    }

    #[test]
    fn highlight_instance_matches_shape_rotation_and_size_for_all_shapes() {
        let mut scenario = Scenario::default();
        let shapes = [
            ("box", engine_core::Shape::Box),
            ("sphere", engine_core::Shape::Sphere),
            ("octa", engine_core::Shape::Octahedron),
            ("cyl", engine_core::Shape::Cylinder),
            ("cone", engine_core::Shape::Cone),
            ("capsule", engine_core::Shape::Capsule),
            ("torus", engine_core::Shape::Torus),
            ("ico", engine_core::Shape::Icosahedron),
            ("dodeca", engine_core::Shape::Dodecahedron),
            ("pyramid", engine_core::Shape::Pyramid),
        ];
        for (name, shape) in shapes {
            scenario.kinds.insert(
                name.to_owned(),
                engine_core::KindDef {
                    behavior: engine_core::Behavior::Physics,
                    shape: Some(shape),
                    asset: None,
                    params: Default::default(),
                },
            );
            let mut e = entity();
            e.kind = name.to_owned();
            e.position = [0.25, -0.1, 0.4];
            e.rotation = [15.0, 40.0, -25.0];
            e.size = 0.08;
            let normal = entity_instance(&scenario, &e, false);
            let selected = entity_instance(&scenario, &e, true);
            let expected_shape = render_shape_of(&scenario, name);
            assert_eq!(normal.shape(), expected_shape, "normal shape {name}");
            assert_eq!(selected.shape(), expected_shape, "highlight shape {name}");
            assert_eq!(normal.rotation, [15.0, 40.0, -25.0], "normal rot {name}");
            assert_eq!(selected.rotation, normal.rotation, "highlight rot {name}");
            assert_eq!(selected.position, normal.position, "highlight pos {name}");
            assert!(
                (selected.scale / normal.scale - HIGHLIGHT_SCALE).abs() < 1e-6,
                "highlight scale {name}"
            );
            // Hit radius follows the rendered scale (octahedron uses 1.15x).
            let (_, _, factor) = kind_visual(&scenario, name);
            assert!((entity_hit_radius(&scenario, &e) - 0.08 * factor * 1.8).abs() < 1e-6);
        }
        // Octahedron visual scale inflates both instance and pick radius.
        let mut octa = entity();
        octa.kind = "octa".to_owned();
        octa.size = 0.1;
        let normal = entity_instance(&scenario, &octa, false);
        assert!((normal.scale - 0.115).abs() < 1e-6);
        assert!((entity_hit_radius(&scenario, &octa) - 0.115 * 1.8).abs() < 1e-6);
    }

    #[test]
    fn kind_visuals_map_behaviors_and_differ_by_kind() {
        let mut scenario = Scenario::default();
        for (name, behavior) in [
            ("bouncy", engine_core::Behavior::Physics),
            ("dead", engine_core::Behavior::Physics),
            ("bumper", engine_core::Behavior::Static),
        ] {
            scenario.kinds.insert(
                name.to_string(),
                engine_core::KindDef {
                    behavior,
                    shape: None,
                    asset: None,
                    params: Default::default(),
                },
            );
        }
        let (ball_shape, ball_color, _) = kind_visual(&scenario, "ball");
        let (bouncy_shape, bouncy_color, _) = kind_visual(&scenario, "bouncy");
        let (dead_shape, dead_color, _) = kind_visual(&scenario, "dead");
        let (obstacle_shape, _obstacle_color, _) = kind_visual(&scenario, "obstacle");
        let (bumper_shape, bumper_color, _) = kind_visual(&scenario, "bumper");
        let (particle_shape, particle_color, _) = kind_visual(&scenario, "particle");
        assert_eq!(ball_shape, Shape::Icosahedron);
        assert_eq!(bouncy_shape, Shape::Icosahedron);
        assert_eq!(dead_shape, Shape::Icosahedron);
        assert_eq!(obstacle_shape, Shape::Box);
        assert_eq!(bumper_shape, Shape::Box);
        assert_eq!(particle_shape, Shape::Box);
        assert_ne!(ball_color, bouncy_color);
        assert_ne!(bouncy_color, dead_color);
        assert_ne!(dead_color, ball_color);
        assert_ne!(bumper_color, bouncy_color);
        assert_ne!(particle_color, ball_color);
        // Generic fallback matches custom kind behavior; explicit scenario shape wins.
        scenario.kinds.insert(
            "custom_phys".to_string(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Physics,
                shape: None,
                asset: None,
                params: Default::default(),
            },
        );
        assert_eq!(kind_visual(&scenario, "custom_phys").0, Shape::Icosahedron);
        scenario.kinds.insert(
            "custom_octa".to_string(),
            engine_core::KindDef {
                behavior: engine_core::Behavior::Physics,
                shape: Some(engine_core::Shape::Octahedron),
                asset: None,
                params: Default::default(),
            },
        );
        assert_eq!(kind_visual(&scenario, "custom_octa").0, Shape::Octahedron);
        for (shape_name, expected) in [
            ("Cylinder", Shape::Cylinder),
            ("Cone", Shape::Cone),
            ("Capsule", Shape::Capsule),
            ("Torus", Shape::Torus),
            ("Icosahedron", Shape::Icosahedron),
            ("Dodecahedron", Shape::Dodecahedron),
            ("Pyramid", Shape::Pyramid),
        ] {
            let kind = format!("custom_{shape_name}");
            let shape = match shape_name {
                "Cylinder" => engine_core::Shape::Cylinder,
                "Cone" => engine_core::Shape::Cone,
                "Capsule" => engine_core::Shape::Capsule,
                "Torus" => engine_core::Shape::Torus,
                "Icosahedron" => engine_core::Shape::Icosahedron,
                "Dodecahedron" => engine_core::Shape::Dodecahedron,
                _ => engine_core::Shape::Pyramid,
            };
            scenario.kinds.insert(
                kind.clone(),
                engine_core::KindDef {
                    behavior: engine_core::Behavior::Physics,
                    shape: Some(shape),
                    asset: None,
                    params: Default::default(),
                },
            );
            assert_eq!(kind_visual(&scenario, &kind).0, expected);
        }
        assert_eq!(kind_visual(&scenario, "some-future-kind").0, Shape::Box);
    }

    #[test]
    fn right_panel_tabs_labels_headers_auto_switch_and_sections() {
        assert_eq!(right_tab_labels(ScenePlayMode::Simulation), ["Simulation", "Object"]);
        assert_eq!(right_tab_labels(ScenePlayMode::Game), ["Game", "Object"]);
        assert!(MODE_TAB_SECTIONS.contains(&"VIEW"));
        assert!(MODE_TAB_SECTIONS.contains(&"CAMERA"));
        assert!(MODE_TAB_SECTIONS.contains(&"SCENARIO"));
        assert!(MODE_TAB_SECTIONS.contains(&"SCENARIO SETTINGS"));
        assert!(MODE_TAB_SECTIONS.contains(&"GAME"));
        assert!(MODE_TAB_SECTIONS.contains(&"STATE"));
        assert!(MODE_TAB_SECTIONS.contains(&"RENDERER"));
        assert!(!MODE_TAB_SECTIONS.contains(&"SELECTION"), "object controls live in Object tab");
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [1.0, 0.0, 2.0]
name = "hero_crate"
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        app.right_tab = RightTab::Mode;
        assert_eq!(app.object_tab_header(), "No object selected");
        // Selecting in viewport/outliner auto-switches to the Object tab.
        app.select_single_entity(Some(0));
        assert_eq!(app.right_tab, RightTab::Object);
        assert_eq!(app.object_tab_header(), "Object: crate #0 · hero_crate");
        // Choosing the mode tab keeps the selection/header data available.
        app.right_tab = RightTab::Mode;
        assert_eq!(app.object_tab_header(), "Object: crate #0 · hero_crate");
        // Unnamed entity header has just kind + id.
        app.scenario.entities[0].name = None;
        assert_eq!(app.object_tab_header(), "Object: crate #0");
        // Group selection switches to Object tab with Group header.
        app.scenario.add_group("g1".to_owned(), vec![0]).unwrap();
        app.right_tab = RightTab::Mode;
        app.select_group(0);
        assert_eq!(app.right_tab, RightTab::Object);
        assert_eq!(app.object_tab_header(), "Group: g1");
    }

    #[test]
    fn marquee_binding_hits_and_multi_selection_3d_and_2d() {
        use eframe::egui;
        // (See below for the 2D XZ projection; camera is framed explicitly.)
        // Binding rule: only Shift + left-drag on empty background in Edit mode.
        assert!(marquee_drag_start(InteractionMode::Edit, None));
        assert!(!marquee_drag_start(
            InteractionMode::Edit,
            Some((3, true))
        ));
        assert!(!marquee_drag_start(InteractionMode::View, None));
        assert!(!marquee_drag_start(
            InteractionMode::View,
            Some((3, true))
        ));
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [1.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        for play in [ScenePlayMode::Simulation, ScenePlayMode::Game] {
        for view in [ViewMode::View3D, ViewMode::View2D] {
            let mut app = test_app(scenario.clone(), None, play);
            app.snap.enabled = false;
            app.view_mode = view;
            app.camera = Camera::default();
            let aspect = 800.0 / 600.0;
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
            let screen = |app: &SimulationApp, p: [f32; 3]| {
                let uv = app.camera.project(view, aspect, p).expect("entity projects");
                egui::pos2(uv[0] * 800.0, uv[1] * 600.0)
            };
            let s0 = screen(&app, app.entities[0].position);
            let s1 = screen(&app, app.entities[1].position);
            assert!((s0.x - s1.x).abs() > 5.0 || (s0.y - s1.y).abs() > 5.0, "{view:?} distinct");
            // Tight marquee around entity 0 only: hits {0}, misses 1.
            let only0 = egui::Rect::from_center_size(s0, egui::vec2(6.0, 6.0));
            let hits = app.marquee_hit_ids(rect, aspect, only0);
            assert_eq!(hits, vec![0], "{view:?}");
            // Wide marquee covers both: hits both in entity order.
            let both = egui::Rect::from_min_max(
                egui::pos2(s0.x.min(s1.x) - 10.0, s0.y.min(s1.y) - 10.0),
                egui::pos2(s0.x.max(s1.x) + 10.0, s0.y.max(s1.y) + 10.0),
            );
            let hits = app.marquee_hit_ids(rect, aspect, both);
            assert_eq!(hits, vec![0, 1], "{view:?}");
            // Multi-selection semantics: primary + multi_selected.
            app.apply_marquee_selection(&hits);
            assert_eq!(app.selected, Some(0));
            assert_eq!(app.multi_selected, BTreeSet::from([1u32]));
            assert_eq!(app.right_tab, RightTab::Object);
            // Single hit collapses multi selection.
            app.apply_marquee_selection(&[1]);
            assert_eq!(app.selected, Some(1));
            assert!(app.multi_selected.is_empty());
            // Empty marquee outside all entities clears selection.
            let empty = egui::Rect::from_center_size(egui::pos2(1.0, 1.0), egui::vec2(2.0, 2.0));
            let hits = app.marquee_hit_ids(rect, aspect, empty);
            assert!(hits.is_empty(), "{view:?}");
            app.apply_marquee_selection(&hits);
            assert_eq!(app.selected, None);
            assert!(app.multi_selected.is_empty());
        }
        }
    }

    #[test]
    fn object_tab_auto_switch_on_change_and_live_drag_modal_snapping() {
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[kinds.wall]
behavior = "static"
shape = "box"
asset = "wall"
params = {}

[[entities]]
kind = "wall"
position = [5.0, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 1.0, 0.5] }]

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [0.0, 5.0, 0.0]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Game);
        // New selection auto-switches to Object.
        app.right_tab = RightTab::Mode;
        app.select_single_entity(Some(1));
        assert_eq!(app.right_tab, RightTab::Object);
        // Manual mode tab + interacting with the same selected object stays Mode.
        app.right_tab = RightTab::Mode;
        app.snap = SnapConfig {
            enabled: true,
            object_snap: true,
            object_distance: 0.4,
            grid_snap: false,
            ..SnapConfig::default()
        };
        // Live drag (press selects same id without switching) near wall edge x=6:
        // raw 5.8 -> crate right edge 5.94 snaps flush to wall (center 5.86).
        app.select_single_entity(Some(1));
        assert_eq!(app.right_tab, RightTab::Mode, "same selection keeps mode tab");
        assert!(app.apply_drag_to(1, [5.8, 0.0, 0.0]));
        assert_eq!(app.right_tab, RightTab::Mode, "dragging current selection stays Mode");
        let p = app.scenario.entities[1].position;
        assert!((p[0] - 5.86).abs() < 1e-3, "live drag object snap: {p:?}");
        // Selecting ANOTHER object switches to Object as defined.
        app.select_single_entity(Some(2));
        assert_eq!(app.right_tab, RightTab::Object);
        // Grid snap via live drag.
        app.select_single_entity(Some(1));
        app.snap = SnapConfig {
            enabled: true,
            object_snap: false,
            grid_snap: true,
            grid_step: 0.5,
            ..SnapConfig::default()
        };
        assert!(app.apply_drag_to(1, [1.12, -2.2, 0.31]));
        let p = app.scenario.entities[1].position;
        assert!((p[0] - 1.0).abs() < 1e-4 && (p[1] + 2.0).abs() < 1e-4 && (p[2] - 0.5).abs() < 1e-4, "{p:?}");
        // Enabled off -> exact free movement.
        app.snap.enabled = false;
        assert!(app.apply_drag_to(1, [1.12, -2.2, 0.31]));
        assert_eq!(app.scenario.entities[1].position, [1.12, -2.2, 0.31]);
        // Modal G object snap (preview) and cancel restores.
        app.snap = SnapConfig {
            enabled: true,
            object_snap: true,
            object_distance: 0.4,
            grid_snap: false,
            angle_snap: false,
            ..SnapConfig::default()
        };
        app.move_explicit_entity(1, [0.0, 0.0, 0.0]);
        app.select_single_entity(Some(1));
        app.start_move_selected(Some([0.0, 0.0, 0.0]));
        app.transform_session.as_mut().unwrap().update_move([5.8, 0.0, 0.0]);
        app.apply_transform_preview();
        let p = app.scenario.entities[1].position;
        assert!((p[0] - 5.86).abs() < 1e-3, "modal G object snap: {p:?}");
        app.finish_transform(false);
        assert_eq!(app.scenario.entities[1].position, [0.0, 0.0, 0.0]);
        // Modal R angle snap (37 deg -> 30 with 15° step).
        app.snap.angle_snap = true;
        app.snap.angle_deg = 15.0;
        app.select_single_entity(Some(1));
        app.start_rotate_selected();
        app.transform_session.as_mut().unwrap().update_rotate(37.0);
        app.apply_transform_preview();
        assert_eq!(app.scenario.entities[1].rotation[1], 30.0);
        app.finish_transform(false);
    }

    #[test]
    fn viewport_pointer_event_path_selection_picking_threshold_and_view_noop() {
        use eframe::egui;
        use std::cell::Cell;
        use std::rc::Rc;
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [-1.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [1.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        for play in [ScenePlayMode::Simulation, ScenePlayMode::Game] {
            for view in [ViewMode::View3D, ViewMode::View2D] {
                let mut app = test_app(scenario.clone(), None, play);
                app.snap.enabled = false;
                app.view_mode = view;
                let ctx = egui::Context::default();
                let rect_cell = Rc::new(Cell::new(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )));
                let run = |app: &mut SimulationApp, mode: InteractionMode, events: Vec<egui::Event>| {
                    let raw = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        events,
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(raw, |ui| {
                        // Real viewport offset: panels/top bar occupy top-left.
                        ui.allocate_space(egui::vec2(120.0, 50.0));
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(800.0, 600.0),
                            egui::Sense::click_and_drag(),
                        );
                        rect_cell.set(rect);
                        app.viewport_pointer_frame(ui, rect, &response, 800.0 / 600.0, mode);
                    });
                    out.textures_delta.clear();
                };
                let project = |app: &SimulationApp, p: [f32; 3]| {
                    let r = rect_cell.get();
                    let uv = app.camera.project(view, 800.0 / 600.0, p).expect("entity in view");
                    egui::pos2(r.min.x + uv[0] * r.width(), r.min.y + uv[1] * r.height())
                };
                let ev_move = |p: egui::Pos2| egui::Event::PointerMoved(p);
                let ev_btn = |p: egui::Pos2, pressed: bool| egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                // User-facing default mode is Edit: no explicit mode switch needed.
                let edit = InteractionMode::default();
                assert_eq!(edit, InteractionMode::Edit);
                run(&mut app, edit, vec![]);
                let a0 = app.scenario.entities[0].position;
                let b0 = app.scenario.entities[1].position;
                let pa = project(&app, a0);
                let pb = project(&app, b0);
                assert!((pa.x - pb.x).abs() > 20.0, "{play:?} {view:?} positions {pa:?} {pb:?}");
                // A selected: one press on B selects B immediately; A never moves.
                app.select_single_entity(Some(0));
                assert_eq!(app.selected, Some(0));
                run(&mut app, edit, vec![ev_move(pb)]);
                run(&mut app, edit, vec![ev_btn(pb, true)]);
                assert_eq!(app.selected, Some(1), "press on B selects B ({play:?} {view:?})");
                run(&mut app, edit, vec![ev_btn(pb, false)]);
                assert_eq!(app.selected, Some(1), "release keeps B ({play:?} {view:?})");
                assert_eq!(app.scenario.entities[0].position, a0, "A unmoved");
                assert_eq!(app.scenario.entities[1].position, b0, "B unmoved on click");
                // Press + tiny jitter (<5px) + release on selected B never moves it.
                run(&mut app, edit, vec![ev_move(pb), ev_btn(pb, true)]);
                run(&mut app, edit, vec![ev_move(egui::pos2(pb.x + 3.0, pb.y + 2.0))]);
                run(&mut app, edit, vec![ev_btn(egui::pos2(pb.x + 3.0, pb.y + 2.0), false)]);
                assert_eq!(app.scenario.entities[1].position, b0, "tiny jitter no move ({play:?} {view:?})");
                // Drag above threshold moves picked entity B (not A).
                run(&mut app, edit, vec![ev_move(pb), ev_btn(pb, true)]);
                run(&mut app, edit, vec![ev_move(egui::pos2(pb.x + 30.0, pb.y))]);
                run(&mut app, edit, vec![ev_move(egui::pos2(pb.x + 40.0, pb.y))]);
                run(&mut app, edit, vec![ev_btn(egui::pos2(pb.x + 40.0, pb.y), false)]);
                assert_ne!(app.scenario.entities[1].position, b0, "drag above threshold moves B ({play:?} {view:?})");
                assert_eq!(app.scenario.entities[0].position, a0, "A stays put");
                // Empty click deselects (Edit).
                let empty = rect_cell.get().min + egui::vec2(18.0, 18.0);
                run(&mut app, edit, vec![ev_move(empty)]);
                run(&mut app, edit, vec![ev_btn(empty, true)]);
                run(&mut app, edit, vec![ev_btn(empty, false)]);
                assert_eq!(app.selected, None, "empty click deselects ({play:?} {view:?})");
                // View mode: click on B is a no-op (selection stays whatever it was).
                app.select_single_entity(Some(0));
                let pb_after = project(&app, app.scenario.entities[1].position);
                run(&mut app, InteractionMode::View, vec![ev_move(pb_after)]);
                run(&mut app, InteractionMode::View, vec![ev_btn(pb_after, true)]);
                run(&mut app, InteractionMode::View, vec![ev_btn(pb_after, false)]);
                assert_eq!(app.selected, Some(0), "View click no-op ({play:?} {view:?})");
                // Edit cycle: select A, empty deselect, immediately click A again
                // at the same point -> first press selects on the first click.
                let pa_now = project(&app, app.scenario.entities[0].position);
                let emp = rect_cell.get().min + egui::vec2(18.0, 18.0);
                for cycle in 0..2 {
                    run(&mut app, edit, vec![ev_move(pa_now), ev_btn(pa_now, true)]);
                    assert_eq!(app.selected, Some(0), "cycle {cycle} select A ({play:?} {view:?})");
                    run(&mut app, edit, vec![ev_btn(pa_now, false)]);
                    run(&mut app, edit, vec![ev_move(emp), ev_btn(emp, true)]);
                    run(&mut app, edit, vec![ev_btn(emp, false)]);
                    assert_eq!(app.selected, None, "cycle {cycle} empty deselects ({play:?} {view:?})");
                }
                run(&mut app, edit, vec![ev_move(pa_now), ev_btn(pa_now, true)]);
                assert_eq!(app.selected, Some(0), "re-select A on first press after deselect ({play:?} {view:?})");
            }
        }
    }

    #[test]
    fn picking_works_at_multiple_camera_angles_for_walls_props_ball_and_player() {
        use eframe::egui;
        use std::cell::Cell;
        use std::rc::Rc;
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 20.0

[kinds.player]
behavior = "physics"
shape = "capsule"
asset = "runner_v2"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }

[kinds.wall_tall]
behavior = "static"
shape = "box"
asset = "wall_tall"
params = {}

[kinds.tree]
behavior = "static"
shape = "box"
asset = "tree"
params = {}

[kinds.ball]
behavior = "physics"
shape = "sphere"
asset = "ball"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 0.5 } }

[[entities]]
kind = "player"
position = [0.0, 0.0, 0.0]

[[entities]]
kind = "wall_tall"
position = [8.0, 0.0, 0.0]
rotation = [0.0, 90.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.125, 1.0, 1.0] }]

[[entities]]
kind = "tree"
position = [0.0, 0.0, 8.0]
collider_boxes = [{ center = [0.0, 1.6, 0.0], half_extents = [0.8, 1.6, 0.8] }]

[[entities]]
kind = "ball"
position = [-8.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Game);
        app.snap.enabled = false;
        let ctx = egui::Context::default();
        let rect_cell = Rc::new(Cell::new(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )));
        let run = |app: &mut SimulationApp, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                ui.allocate_space(egui::vec2(120.0, 50.0));
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(800.0, 600.0),
                    egui::Sense::click_and_drag(),
                );
                rect_cell.set(rect);
                app.viewport_pointer_frame(ui, rect, &response, 800.0 / 600.0, InteractionMode::Edit);
            });
            out.textures_delta.clear();
        };
        let angles = [
            (0.3, 0.45, 3.2),
            (1.7, 0.2, 4.0),
            (-2.4, 0.75, 5.0),
            (0.9, -0.35, 3.0),
            (2.8, 1.15, 6.0),
        ];
        for (yaw, pitch, distance) in angles {
            for id in 0..4u32 {
                let e = app.entities.iter().find(|e| e.id == id).cloned().expect("entity");
                let b = entity_snap_box(&app.scenario, id, e.position, e.size);
                app.camera = Camera {
                    yaw,
                    pitch,
                    distance,
                    target: b.center,
                    ..Camera::default()
                };
                app.selected = None;
                run(&mut app, vec![]);
                let r = rect_cell.get();
                let uv = app.camera.project(ViewMode::View3D, 800.0 / 600.0, b.center).unwrap();
                let pos = egui::pos2(r.min.x + uv[0] * r.width(), r.min.y + uv[1] * r.height());
                let btn = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                run(&mut app, vec![egui::Event::PointerMoved(pos)]);
                run(&mut app, vec![btn(true)]);
                assert_eq!(
                    app.selected,
                    Some(id),
                    "id {id} (kind {}) selectable at yaw={yaw} pitch={pitch} dist={distance} pos={pos:?}",
                    e.kind
                );
                run(&mut app, vec![btn(false)]);
                // Whole silhouette clickable: interior face points of the AABB.
                for off in [
                    [0.5 * b.half[0], 0.0, 0.0],
                    [-0.5 * b.half[0], 0.0, 0.0],
                    [0.0, 0.5 * b.half[1], 0.0],
                    [0.0, -0.5 * b.half[1], 0.0],
                    [0.0, 0.0, 0.5 * b.half[2]],
                    [0.0, 0.0, -0.5 * b.half[2]],
                ] {
                    let pt = [b.center[0] + off[0], b.center[1] + off[1], b.center[2] + off[2]];
                    let puv = app.camera.project(ViewMode::View3D, 800.0 / 600.0, pt).unwrap();
                    let rr = rect_cell.get();
                    let sp = egui::pos2(rr.min.x + puv[0] * rr.width(), rr.min.y + puv[1] * rr.height());
                    let sb = |pressed| egui::Event::PointerButton {
                        pos: sp,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    app.selected = None;
                    run(&mut app, vec![egui::Event::PointerMoved(sp)]);
                    run(&mut app, vec![sb(true)]);
                    assert_eq!(
                        app.selected,
                        Some(id),
                        "silhouette point {off:?} selects id {id} yaw={yaw} pitch={pitch}"
                    );
                    run(&mut app, vec![sb(false)]);
                }
                // Deselect by clicking empty, then immediately re-click the same
                // object at the same point: selects on the FIRST click/press.
                let rr = rect_cell.get();
                let empty = [
                    rr.min + egui::vec2(14.0, 14.0),
                    rr.min + egui::vec2(rr.width() - 14.0, 14.0),
                    rr.min + egui::vec2(14.0, rr.height() - 14.0),
                    rr.min + egui::vec2(rr.width() - 14.0, rr.height() - 14.0),
                ]
                .into_iter()
                .find(|p| {
                    let uv = [
                        (p.x - rr.min.x) / rr.width(),
                        (p.y - rr.min.y) / rr.height(),
                    ];
                    app.pick_entity_at(800.0 / 600.0, uv, *p).is_none()
                })
                .expect("a corner with no entity");
                let empty_btn = |pressed| egui::Event::PointerButton {
                    pos: empty,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                run(&mut app, vec![egui::Event::PointerMoved(empty)]);
                run(&mut app, vec![empty_btn(true)]);
                run(&mut app, vec![empty_btn(false)]);
                assert_eq!(app.selected, None, "empty click deselects id {id} at yaw={yaw}");
                for cycle in 0..2 {
                    run(&mut app, vec![egui::Event::PointerMoved(pos)]);
                    run(&mut app, vec![btn(true)]);
                    assert_eq!(
                        app.selected,
                        Some(id),
                        "first press re-selects id {id} cycle {cycle} yaw={yaw} pitch={pitch}"
                    );
                    run(&mut app, vec![btn(false)]);
                    assert_eq!(app.selected, Some(id), "release keeps id {id}");
                    // Deselect again for the next cycle.
                    run(&mut app, vec![egui::Event::PointerMoved(empty)]);
                    run(&mut app, vec![empty_btn(true)]);
                    run(&mut app, vec![empty_btn(false)]);
                    assert_eq!(app.selected, None);
                }
            }
        }
    }

    #[test]
    fn pick_entity_at_is_tight_nearest_and_drag_threshold_is_armed() {
        assert!((4.0..=6.0).contains(&VIEWPORT_DRAG_THRESHOLD_PX));
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.wall]
behavior = "static"
shape = "box"
asset = "wall"
params = {}

[[entities]]
kind = "wall"
position = [-0.3, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.15, 1.0, 0.5] }]

[[entities]]
kind = "wall"
position = [0.6, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [0.15, 1.0, 0.5] }]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        app.view_mode = ViewMode::View2D;
        app.camera = Camera::default();
        let aspect = 1.6;
        // x -> u: half_w = 1.25 * 1.6 = 2.0.
        let ux = |x: f32| (x / 2.0 * 0.5 + 0.5);
        let uv_at = |x: f32| [ux(x), 0.5];
        // Tight box pick: each cursor picks only the wall under it (no oversized radius).
        let p0 = app.pick_entity_at(aspect, uv_at(-0.3), egui::pos2(0.0, 0.0));
        assert_eq!(p0, Some((0, true)));
        let p1 = app.pick_entity_at(aspect, uv_at(0.6), egui::pos2(0.0, 0.0));
        assert_eq!(p1, Some((1, true)));
        // Gap between walls (x=0.15, 0.2 away from each) is a miss -> empty click clears.
        let gap = app.pick_entity_at(aspect, uv_at(0.15), egui::pos2(0.0, 0.0));
        assert_eq!(gap, None);
        // Press selects the picked entity immediately; old selection unchanged elsewhere.
        app.select_single_entity(Some(0));
        assert_eq!(app.selected, Some(0));
        app.select_single_entity(Some(1));
        assert_eq!(app.selected, Some(1));
        app.select_single_entity(None);
        assert_eq!(app.selected, None);
    }

    #[test]
    fn explicit_scenario_with_sidecar_opens_in_game_submode() {
        // Explicit --game always Game.
        assert_eq!(resolve_open_play(None, true), ScenePlayMode::Game);
        // Plain app default: Simulation.
        assert_eq!(resolve_open_play(None, false), ScenePlayMode::Simulation);
        // Explicit path with sidecar (.game.toml) auto-opens Game.
        assert_eq!(
            resolve_open_play(Some("scenarios/game_demo.toml"), false),
            ScenePlayMode::Game
        );
        assert_eq!(
            resolve_open_play(Some("scenarios/stairs_test.toml"), false),
            ScenePlayMode::Game
        );
        // Explicit path without sidecar stays Simulation.
        assert_eq!(
            resolve_open_play(Some("scenarios/physics_demo.toml"), false),
            ScenePlayMode::Simulation
        );
        assert_eq!(
            resolve_open_play(Some("scenarios/nonexistent_scene.toml"), false),
            ScenePlayMode::Simulation
        );
        // Scene built for that sub-mode loads sidecar runtime/config in Game.
        let play = resolve_open_play(Some("scenarios/game_demo.toml"), false);
        let (sc, save_path) = load_initial_scene(play, Some("scenarios/game_demo.toml"));
        let slot = SceneSlot::from_scenario(play, sc, save_path);
        assert!(slot.game_runtime.is_loaded());
        assert!(slot.game_config.is_some());
        // stairs_test sidecar also loads (my_game.toml style pairing).
        let play = resolve_open_play(Some("scenarios/stairs_test.toml"), false);
        let (sc, save_path) = load_initial_scene(play, Some("scenarios/stairs_test.toml"));
        let slot = SceneSlot::from_scenario(play, sc, save_path);
        assert_eq!(play, ScenePlayMode::Game);
        assert!(slot.game_runtime.is_loaded());
        // No sidecar -> Simulation slot carries no game runtime.
        let play = resolve_open_play(Some("scenarios/physics_demo.toml"), false);
        let (sc, save_path) = load_initial_scene(play, Some("scenarios/physics_demo.toml"));
        let slot = SceneSlot::from_scenario(play, sc, save_path);
        assert!(matches!(slot.game_runtime, GameRuntime::Missing { sidecar: None }));
        assert!(slot.game_config.is_none());
    }

    #[test]
    fn shift_run_moves_faster_selects_run_clip_and_carry_run() {
        use engine_game::{GameConfig, GameInput, GameSession};
        // Open flat test world (no obstacles) so walk vs run displacement is
        // not blocked by game_demo stations.
        let sc = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 30.0

[kinds.player]
behavior = "physics"
shape = "capsule"
asset = "runner_v2"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }

[kinds.floor]
behavior = "static"
shape = "box"
params = {}

[[entities]]
kind = "player"
position = [0.0, -11.6, 0.0]

[[entities]]
kind = "floor"
position = [0.0, -12.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [20.0, 0.05, 20.0] }]
"#,
        )
        .unwrap();
        let cfg = GameConfig {
            controls: engine_game::ControlsConfig {
                kind: Some("player".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut run_steps = |run: bool| -> (f32, f32) {
            let mut session = GameSession::new(cfg.clone(), &sc).expect("session");
            let mut sim = sc.build().expect("sim");
            for _ in 0..30 {
                session.advance(&mut sim, GameInput::NONE).unwrap();
            }
            let p0 = sim.view().into_iter().find(|p| p.id == 0).unwrap().position;
            let input = GameInput { forward: true, run, ..Default::default() };
            let mut max_speed = 0.0f32;
            for _ in 0..45 {
                session.advance(&mut sim, input).unwrap();
                let v = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity;
                max_speed = max_speed.max(engine_render::horizontal_speed(v));
            }
            let p1 = sim.view().into_iter().find(|p| p.id == 0).unwrap().position;
            (((p1[0] - p0[0]).powi(2) + (p1[2] - p0[2]).powi(2)).sqrt(), max_speed)
        };
        let (walk_dist, walk_speed) = run_steps(false);
        let (run_dist, run_speed) = run_steps(true);
        assert!(
            walk_dist > 0.1 && run_dist > walk_dist * 1.4,
            "run moves faster: walk {walk_dist:.2} run {run_dist:.2}"
        );
        assert!(run_speed > walk_speed * 1.4, "speeds walk {walk_speed:.2} run {run_speed:.2}");
        // Animation state selection: grounded moving => Run; carrying => CarryRun;
        // faster run distance advances the same run phase faster.
        let v2 = engine_render::assets().get("runner_v2").expect("runner_v2");
        let sel = |speed: f32, carrying: bool| {
            engine_render::select_character_state_stairs(
                true, speed, false, false, carrying, None,
                v2.jump.is_some(), v2.carry.is_some(), v2.carry_run.is_some(),
                v2.stairs_up.is_some(), v2.stairs_down.is_some())
        };
        assert_eq!(sel(walk_speed, false), engine_render::CharacterState::Run);
        assert_eq!(sel(run_speed, false), engine_render::CharacterState::Run);
        assert_eq!(sel(run_speed, true), engine_render::CharacterState::CarryRun);
        let cycle = v2.animation.as_ref().map(|a| a.duration_seconds).unwrap_or(0.8333);
        let ph_walk = engine_render::run_phase_from_distance(walk_dist, cycle);
        let ph_run = engine_render::run_phase_from_distance(run_dist, cycle);
        assert!(ph_run > ph_walk, "run advances phase faster: {ph_walk:.2} vs {ph_run:.2}");
        let px_walk = v2.pose_for(engine_render::CharacterState::Run, ph_walk, 0.0);
        let px_run = v2.pose_for(engine_render::CharacterState::Run, ph_run, 0.0);
        assert_ne!(px_walk, px_run, "run clip pose reflects faster phase");
    }

    #[test]
    fn large_world_zoom_out_limit_and_fit_world_debug_camera() {
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 16.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        let mut cam = frame_scenario(&scenario);
        assert!(cam.max_distance >= 70.0, "32x32 world max distance: {}", cam.max_distance);
        // Wheel zoom-out reaches the dynamic limit.
        for _ in 0..50 {
            cam.zoom(-1000.0);
        }
        assert!((cam.distance - cam.max_distance).abs() < 1e-3, "reached {}", cam.distance);
        // Fit world (Debug helper) frames the whole box at the new limit.
        let fit = fit_world_camera(&scenario);
        assert_eq!(fit.target, [0.0, 0.0, 0.0]);
        assert!((fit.distance - fit.max_distance).abs() < 1e-4);
        assert!(fit.max_distance >= 70.0);
        let corner = fit.project(ViewMode::View3D, 1.6, [16.0, 16.0, 16.0]);
        assert!(corner.is_some(), "world corner visible in fit-world camera");
        // Play window's follow camera comes from frame_scenario -> same limit.
        let play_like = frame_scenario(&scenario);
        assert!(play_like.max_distance >= 70.0);
    }

    #[test]
    fn validation_entity_path_parsing_and_entity_issue_lookup() {
        assert_eq!(validation_entity_index("entities[3].position"), Some(3));
        assert_eq!(validation_entity_index("entities[12].params.size"), Some(12));
        assert_eq!(validation_entity_index("entities[0]"), Some(0));
        assert_eq!(validation_entity_index("seed"), None);
        assert_eq!(validation_entity_index("entities[x].position"), None);
        assert_eq!(validation_entity_index("spawn[2].region.min"), None);
        let mut s = Scenario::default();
        s.add_entity("particle", [0.0; 3]).unwrap();
        s.half_extent = 1.0;
        s.entities[0].position = [5.0, 0.0, 0.0]; // outside the world box
        let issues = s.validate();
        assert!(!issues.is_empty());
        let issue = issues
            .iter()
            .find(|e| validation_entity_index(&e.path) == Some(0))
            .expect("validation issue referencing entities[0]");
        assert!(issue.to_string().contains("entities[0]"), "{issue}");
    }

    #[test]
    fn half_extent_edit_validation_and_roundtrip() {
        let mut scenario = Scenario::default();
        scenario.half_extent = 2.0;
        scenario.add_entity("particle", [1.5, 0.0, 0.0]).unwrap();
        assert!(scenario.validate().is_empty());
        assert!(scenario.build().is_ok());

        // Invalid extents are rejected by validation.
        scenario.half_extent = 0.0;
        assert!(!scenario.validate().is_empty());
        scenario.half_extent = engine_core::scenario::MAX_HALF_EXTENT + 1.0;
        assert!(!scenario.validate().is_empty());
        // Shrinking below an existing entity position is rejected too.
        scenario.half_extent = 1.0;
        assert!(!scenario.validate().is_empty());
        assert!(scenario.build().is_err());

        // Valid edit round-trips through save/load and rebuild.
        scenario.half_extent = 2.5;
        let before = scenario.build().unwrap().state_hash();
        let path = std::env::temp_dir().join("engine_app_half_extent_test.toml");
        scenario.save(&path).unwrap();
        let loaded = Scenario::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.half_extent, 2.5);
        assert_eq!(loaded, scenario);
        assert_eq!(loaded.build().unwrap().state_hash(), before);
    }

    #[test]
    fn startup_options_default_to_3d_stopped_unselected() {
        let opts = StartupOptions::default();
        assert_eq!(opts.start_mode, ViewMode::View3D);
        assert_eq!(opts.select, None);
        assert!(opts.paused);
        assert!(!opts.start_fullscreen);
        assert!(!opts.start_game);
        assert!(!opts.perf_log);
    }

    #[test]
    fn legacy_config_converts_to_scenario_with_same_entity_count() {
        let cfg = SimConfig {
            seed: 5,
            particle_count: 32,
            fixed_dt: 1.0 / 60.0,
        };
        let scenario = scenario_from_config(&cfg);
        assert_eq!(scenario.seed, 5);
        assert_eq!(total_entity_count(&scenario), 32);
        assert!(scenario.validate().is_empty());
    }

    #[test]
    fn scenario_save_load_roundtrip_after_edits() {
        let mut s = scenario_from_config(&SimConfig {
            seed: 42,
            particle_count: 12,
            fixed_dt: 1.0 / 60.0,
        });
        let a = s.add_entity("particle", [0.1, 0.2, 0.3]).unwrap();
        let b = s.add_entity("particle", [-0.2, 0.0, 0.1]).unwrap();
        s.move_entity(a, [0.4, 0.0, -0.2]).unwrap();
        s.set_entity_param(a, "size", 0.07).unwrap();
        s.remove_entity(b).unwrap();
        // Scenario-level settings also round-trip.
        s.seed = 99;
        s.fixed_dt = 1.0 / 120.0;
        // Spawn-rule creation also round-trips as part of the scenario.
        add_spawn_rule(&mut s, "particle");
        s.spawn_rules.last_mut().unwrap().count = 5;
        let before = s.build().unwrap().state_hash();
        let path = std::env::temp_dir().join("engine_app_scenario_roundtrip_test.toml");
        s.save(&path).unwrap();
        let loaded = Scenario::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, s);
        assert_eq!(loaded.seed, 99);
        assert!((loaded.fixed_dt - 1.0 / 120.0).abs() < 1.0e-6);
        assert_eq!(loaded.build().unwrap().state_hash(), before);
    }

    // --- Batch helpers: detached SimulationApp for edit/save/undo/snap tests ---

    fn test_app(scenario: Scenario, save_path: Option<PathBuf>, play: ScenePlayMode) -> SimulationApp {
        let baseline = scenario.clone();
        let sim = scenario.build().expect("test scenario builds");
        let count = sim.view().len() as u32;
        let camera = frame_scenario(&scenario);
        let seed = scenario.seed;
        let (game_runtime, game_config) = if play.is_game() {
            (
                load_game_runtime(save_path.as_deref(), &scenario),
                load_game_config(save_path.as_deref()),
            )
        } else {
            (GameRuntime::Missing { sidecar: None }, None)
        };
        let mut app = SimulationApp {
            mode: AppMode::SceneEditor,
            interaction_mode: InteractionMode::default(),
            scene_play: play,
            game_runtime,
            fullscreen: false,
            bottom_tab: BottomTab::Simulation,
            layout: LayoutSizes::default(),
            right_sections: RightSections::default(),
            data: DataWorkspace::new(&std::path::PathBuf::from("/tmp/opencode/engine-app-test-data")),
            scenario,
            baseline,
            save_path,
            save_as_open: false,
            save_as_path: String::new(),
            pending_guard: None,
            right_tab: RightTab::Mode,
            marquee: None,
            viewport_press: None,
            gizmo_drag: None,
            debug_open: false,
            door_swing: DoorSwingMemory::default(),
            allow_close: false,
            status: String::new(),
            status_error: false,
            sim,
            transport: Transport::new(true),
            speed: 1.0,
            steps_last_frame: 0,
            perf: PerfTracker::new(120),
            perf_pending_sim_ms: 0.0,
            perf_pending_steps: 0,
            last_frame_start: None,
            perf_log: false,
            last_perf_log: Instant::now(),
            fps: 0.0,
            view_mode: ViewMode::View3D,
            camera,
            selected: None,
            viewport_hovered: false,
            viewport_rect: None,
            left_not_in_development_open: false,
            game_config,
            game_config_dirty: false,
            game_config_error: None,
            controls_open: false,
            selected_bucket: None,
            bucket_filters: TypeFilters::default(),
            location_pick_mode: false,
            palette_query: String::new(),
            outliner_query: String::new(),
            sel_meta_for: None,
            sel_name_edit: String::new(),
            sel_tags_edit: String::new(),
            scene_shelf: SceneShelf::default(),
            play_child: None,
            auto_game_triggered: false,
            auto_run_triggered: false,
            viewport_aspect: 1.6,
            transform_session: None,
            transform_scale_factor: 1.0,
            clipboard: None,
            selected_group: None,
            multi_selected: BTreeSet::new(),
            collapsed_groups: BTreeSet::new(),
            group_transform_session: None,
            group_clipboard: None,
            step_history: StepHistory::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            transform_undo_base: None,
            drag_undo_base: None,
            snap: SnapConfig::default(),
            edits: EditLog::new(),
            entities: Vec::new(),
            dragging_entity: None,
            camera_drag_suppressed: false,
            palette_spawn: PaletteSpawn::new(),
            active_palette_kind: None,
            render_state: None,
            adapter_label: String::new(),
            ui_seed: seed,
            ui_particle_count: count,
            instances: Arc::from(Vec::new()),
            part_instances: Arc::from(Vec::new()),
        };
        app.rebuild_frame_data();
        app
    }

    fn game_demo_temp_copy(name: &str) -> PathBuf {
        let dir = std::path::PathBuf::from("/tmp/opencode/engine_app_batch");
        std::fs::create_dir_all(&dir).unwrap();
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../scenarios/game_demo.toml");
        let path = dir.join(name);
        std::fs::copy(&src, &path).unwrap();
        path
    }

    #[test]
    fn scene_editor_edits_save_roundtrip_with_new_asset_kinds() {
        let path = game_demo_temp_copy("game_demo_save_roundtrip.toml");
        let scenario = Scenario::load(&path).unwrap();
        let n0 = scenario.entities.len();
        let mut app = test_app(scenario, Some(path.clone()), ScenePlayMode::Game);
        app.snap.enabled = false;
        // Palette click spawn (origin) + palette drag spawn (cursor), including
        // asset-backed kinds.
        app.spawn_entity("crate", [0.0, 0.0, 0.0]);
        let click_id = n0 as u32;
        app.spawn_entity("wall_curved", [4.25, -2.0, 2.5]);
        let drag_id = (n0 + 1) as u32;
        // Duplicate the spawned crate.
        app.select_single_entity(Some(click_id));
        app.duplicate_selected();
        let dup_id = app.scenario.entities.len() as u32 - 1;
        // Move / rotate / scale via modal transforms on the duplicate.
        app.select_single_entity(Some(dup_id));
        app.start_move_selected(Some([0.0, 0.0, 0.0]));
        app.transform_session.as_mut().unwrap().update_move([1.25, 0.5, -0.75]);
        app.apply_transform_preview();
        app.finish_transform(true);
        app.start_rotate_selected();
        app.transform_session.as_mut().unwrap().update_rotate(45.0);
        app.apply_transform_preview();
        app.finish_transform(true);
        app.start_scale_selected();
        app.transform_session.as_mut().unwrap().update_scale_factor(1.25);
        app.apply_transform_preview();
        app.finish_transform(true);
        // Duplicate places the copy at original + [0.12, 0, 0.12].
        let moved = app.scenario.entities[dup_id as usize].position;
        let rot = app.scenario.entities[dup_id as usize].rotation;
        assert!((moved[0] - 1.37).abs() < 1e-4 && (moved[2] - -0.63).abs() < 1e-4, "moved {moved:?}");
        assert_eq!(rot, [0.0, 45.0, 0.0]);
        // Delete another spawned explicit entity.
        app.spawn_entity("button", [-1.0, -2.0, -3.0]);
        let del_id = app.scenario.entities.len() as u32 - 1;
        app.select_single_entity(Some(del_id));
        app.delete_selected();
        assert_eq!(app.scenario.entities.len(), n0 + 3, "spawned crate + curved wall + duplicate crate");
        // Save -> reload: same entities, kinds/assets, build + step hashes.
        let expected = app.scenario.clone();
        let expected_positions: Vec<([f32; 3], [f32; 3], String)> = expected
            .entities
            .iter()
            .map(|e| (e.position, e.rotation, e.kind.clone()))
            .collect();
        app.save_scenario();
        assert!(!app.status_error, "save failed: {}", app.status);
        assert!(app.status.contains("saved"), "{}", app.status);
        assert_eq!(app.edits.edits().len(), 0);
        assert!(!app.is_dirty());
        let loaded = Scenario::load(&path).unwrap();
        assert_eq!(loaded, expected);
        assert_eq!(loaded.entities.len(), expected_positions.len());
        for (e, (pos, rot, kind)) in loaded.entities.iter().zip(expected_positions.iter()) {
            assert_eq!(e.position, *pos);
            assert_eq!(e.rotation, *rot);
            assert_eq!(e.kind, *kind);
        }
        let kinds = loaded.effective_kinds();
        assert_eq!(kinds.get("wall_curved").and_then(|k| k.effective_asset()), Some("wall_curved"));
        assert_eq!(kinds.get("crate").and_then(|k| k.effective_asset()), Some("crate"));
        // Spawned kinds exist in the saved TOML entities.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("wall_curved"));
        let mut s1 = expected.build().unwrap();
        s1.step_n(10);
        let mut s2 = loaded.build().unwrap();
        s2.step_n(10);
        assert_eq!(s1.state_hash(), s2.state_hash(), "step hash after reload matches");
        // Save keeps the undo stack; undo after save restores pre-edit state.
        let undos = app.undo_stack.len();
        assert!(undos >= 5, "undo entries after edits: {undos}");
        assert!(app.undo_edit());
        assert!(app.is_dirty(), "undo past save marks scene dirty again");
    }

    #[test]
    fn save_as_validates_toml_writes_new_path_and_becomes_current_save_path() {
        let src_path = game_demo_temp_copy("game_demo_save_as_src.toml");
        let scenario = Scenario::load(&src_path).unwrap();
        let mut app = test_app(scenario, Some(src_path.clone()), ScenePlayMode::Simulation);
        app.snap.enabled = false;
        app.spawn_entity("crate", [1.0, 0.0, 2.0]);
        assert!(app.is_dirty());
        assert_eq!(app.undo_stack.len(), 1);
        // Validation: empty path, wrong extension, directory path.
        assert!(!app.save_scenario_as("   "));
        assert!(app.status_error && app.status.contains("empty"), "{}", app.status);
        assert!(!app.save_scenario_as("/tmp/opencode/engine_app_batch/not_toml.txt"));
        assert!(app.status_error && app.status.contains(".toml"), "{}", app.status);
        assert!(!app.save_scenario_as("/tmp"));
        assert!(app.status_error, "{}", app.status);
        assert!(app.is_dirty(), "failed Save As keeps dirty state");
        // Success: writes the new .toml path, reload matches, becomes current path.
        let new_path = std::path::PathBuf::from("/tmp/opencode/engine_app_batch/game_demo_save_as_out.toml");
        let _ = std::fs::remove_file(&new_path);
        assert!(app.save_scenario_as(new_path.to_str().unwrap()));
        assert!(!app.status_error, "{}", app.status);
        assert!(app.status.contains("saved as"), "{}", app.status);
        assert_eq!(app.save_path.as_deref(), Some(new_path.as_path()));
        assert!(!app.save_as_open);
        assert!(!app.is_dirty());
        assert_eq!(app.edits.edits().len(), 0);
        assert_eq!(app.undo_stack.len(), 1, "undo history kept across Save As");
        let original_reload = Scenario::load(&src_path).unwrap();
        assert_eq!(original_reload.entities.len(), app.baseline.entities.len() - 1, "source file untouched");
        let written = Scenario::load(&new_path).unwrap();
        assert_eq!(written, app.scenario);
        assert_eq!(written.entities.len(), app.baseline.entities.len());
        let text = std::fs::read_to_string(&new_path).unwrap();
        assert!(text.contains("[[entities]]"));
        // Subsequent Save writes to the NEW path, not the original.
        app.spawn_entity("crate", [2.0, 0.0, -1.0]);
        assert!(app.is_dirty());
        app.save_scenario();
        assert!(!app.status_error, "{}", app.status);
        let written2 = Scenario::load(&new_path).unwrap();
        assert_eq!(written2, app.scenario);
        assert_eq!(written2.entities.len(), app.baseline.entities.len());
        assert_eq!(
            Scenario::load(&src_path).unwrap().entities.len(),
            original_reload.entities.len(),
            "original path stays untouched after Save"
        );
        // Undo after Save As still reaches the pre-Save-As edit state.
        assert!(app.undo_edit());
    }

    #[test]
    fn unsaved_changes_guard_dirty_clean_cancel_save_discard_close() {
        let path = game_demo_temp_copy("game_demo_guard.toml");
        // Clean switch proceeds without prompt.
        let mut clean = test_app(
            Scenario::load(&path).unwrap(),
            Some(path.clone()),
            ScenePlayMode::Game,
        );
        clean.request_scene_play(ScenePlayMode::Simulation);
        assert_eq!(clean.scene_play, ScenePlayMode::Simulation);
        assert_eq!(clean.pending_guard, None);
        assert!(clean.on_close_requested(), "clean window closes without prompt");

        let scenario = Scenario::load(&path).unwrap();
        let mut app = test_app(scenario, Some(path.clone()), ScenePlayMode::Game);
        app.snap.enabled = false;
        app.spawn_entity("crate", [1.0, -9.0, 1.0]);
        let n = app.scenario.entities.len();
        // Dirty sub-mode switch prompts and keeps current scene until decided.
        app.request_scene_play(ScenePlayMode::Simulation);
        assert_eq!(app.scene_play, ScenePlayMode::Game);
        assert_eq!(
            app.pending_guard,
            Some(PendingGuard::SwitchScene(ScenePlayMode::Simulation))
        );
        // Cancel keeps state + dirty flag.
        app.confirm_guard(GuardChoice::Cancel, None);
        assert_eq!(app.pending_guard, None);
        assert_eq!(app.scene_play, ScenePlayMode::Game);
        assert_eq!(app.scenario.entities.len(), n);
        assert!(app.is_dirty());
        // Save writes the scenario then continues the switch.
        app.request_scene_play(ScenePlayMode::Simulation);
        app.confirm_guard(GuardChoice::Save, None);
        assert_eq!(app.scene_play, ScenePlayMode::Simulation);
        assert!(app.pending_guard.is_none());
        assert_eq!(
            Scenario::load(&path).unwrap().entities.len(),
            n,
            "Save wrote the dirty edit before switching"
        );
        // Switch back to the Game slot: its saved scene is restored clean.
        app.request_scene_play(ScenePlayMode::Game);
        assert_eq!(app.pending_guard, None);
        app.switch_scene_play(ScenePlayMode::Simulation);
        assert_eq!(app.scene_play, ScenePlayMode::Game);
        assert_eq!(app.scenario.entities.len(), n);
        assert!(!app.is_dirty());
        // Dirty again -> Discard continues without writing the file.
        app.spawn_entity("crate", [2.0, -9.0, 2.0]);
        let bytes_before = std::fs::read(&path).unwrap();
        app.request_scene_play(ScenePlayMode::Simulation);
        assert!(app.pending_guard.is_some());
        app.confirm_guard(GuardChoice::Discard, None);
        assert_eq!(app.scene_play, ScenePlayMode::Simulation);
        assert_eq!(std::fs::read(&path).unwrap(), bytes_before);
        // Window close guard: dirty -> prompt, Cancel keeps, Discard allows close.
        app.request_scene_play(ScenePlayMode::Game);
        app.switch_scene_play(ScenePlayMode::Simulation);
        app.spawn_entity("crate", [3.0, -9.0, 3.0]);
        assert!(app.is_dirty());
        assert!(!app.on_close_requested());
        assert_eq!(app.pending_guard, Some(PendingGuard::CloseWindow));
        assert!(!app.allow_close);
        app.confirm_guard(GuardChoice::Cancel, None);
        assert!(app.pending_guard.is_none());
        assert!(!app.allow_close);
        assert!(app.is_dirty());
        assert!(!app.on_close_requested());
        app.confirm_guard(GuardChoice::Discard, None);
        assert!(app.allow_close);
        assert_eq!(app.pending_guard, None);
        assert!(app.on_close_requested());
    }

    #[test]
    fn undo_redo_spawn_move_delete_and_redo_invalidation() {
        let mut app = test_app(
            Scenario::from_toml_str("seed = 3\nhalf_extent = 10.0\n[kinds.crate]\nbehavior = \"physics\"\nshape = \"box\"\nasset = \"crate\"\nparams = { size = { type = \"f32\", default = 0.14, min = 0.05, max = 1.0 } }\n").unwrap(),
            None,
            ScenePlayMode::Simulation,
        );
        app.snap.enabled = false;
        assert!(!app.undo_edit());
        assert!(!app.redo_edit());
        // Spawn.
        app.spawn_entity("crate", [1.0, 0.0, 2.0]);
        let id = 0u32;
        assert_eq!(app.scenario.entities.len(), 1);
        assert_eq!(app.undo_stack.len(), 1);
        // Drag-style move via explicit history capture (same path as viewport drag).
        app.drag_undo_base = Some(app.history_entry());
        app.select_single_entity(Some(id));
        app.move_explicit_entity(id, [2.5, 0.0, -1.5]);
        let base = app.drag_undo_base.take().unwrap();
        app.push_undo(base);
        let moved_pos = app.scenario.entities[0].position;
        assert_eq!(app.undo_stack.len(), 2);
        // Delete.
        app.delete_selected();
        assert!(app.scenario.entities.is_empty());
        assert_eq!(app.undo_stack.len(), 3);
        // Undo delete -> entity back; undo move -> original spawn pos; undo spawn -> empty.
        assert!(app.undo_edit());
        assert_eq!(app.scenario.entities.len(), 1);
        assert_eq!(app.scenario.entities[0].position, moved_pos);
        assert_eq!(app.redo_stack.len(), 1);
        assert!(app.undo_edit());
        assert_eq!(app.scenario.entities[0].position, [1.0, 0.0, 2.0]);
        assert!(app.undo_edit());
        assert!(app.scenario.entities.is_empty());
        // Redo all three.
        assert!(app.redo_edit());
        assert!(app.redo_edit());
        assert_eq!(app.scenario.entities[0].position, moved_pos);
        assert!(app.redo_edit());
        assert!(app.scenario.entities.is_empty());
        // Undo delete again, then a NEW edit clears the redo branch.
        assert!(app.undo_edit());
        assert_eq!(app.redo_stack.len(), 1);
        app.spawn_entity("crate", [0.5, 0.0, 0.5]);
        assert_eq!(app.redo_stack.len(), 0, "new edit invalidates redo");
        assert!(!app.redo_edit());
    }

    #[test]
    fn undo_history_isolated_per_scene_slot_and_cleared_on_revert() {
        let path = game_demo_temp_copy("game_demo_slots.toml");
        let scenario = Scenario::load(&path).unwrap();
        let mut app = test_app(scenario, Some(path.clone()), ScenePlayMode::Game);
        app.snap.enabled = false;
        app.spawn_entity("crate", [1.0, -9.0, 1.0]);
        let game_undos = app.undo_stack.len();
        let game_entities = app.scenario.entities.len();
        assert_eq!(game_undos, 1);
        // Switch Game -> Simulation: fresh Simulation slot has empty history.
        app.scene_play = ScenePlayMode::Simulation;
        app.switch_scene_play(ScenePlayMode::Game);
        assert_eq!(app.undo_stack.len(), 0, "Simulation slot starts fresh");
        assert_ne!(app.scenario.entities.len(), game_entities);
        app.spawn_entity("crate", [0.0, 0.0, 0.0]);
        assert_eq!(app.undo_stack.len(), 1);
        // Switch back to Game: its scenario + undo history are restored.
        app.scene_play = ScenePlayMode::Game;
        app.switch_scene_play(ScenePlayMode::Simulation);
        assert_eq!(app.undo_stack.len(), game_undos, "Game slot history preserved");
        assert_eq!(app.scenario.entities.len(), game_entities);
        // Undo works in the restored Game slot.
        assert!(app.undo_edit());
        assert_eq!(app.scenario.entities.len(), game_entities - 1);
        // Revert clears history consistently.
        app.revert_edits();
        assert_eq!(app.undo_stack.len(), 0);
        assert_eq!(app.redo_stack.len(), 0);
        assert_eq!(app.scenario.entities.len(), app.baseline.entities.len());
        // Game-slot save still works after switching back.
        app.spawn_entity("crate", [2.0, -9.0, 2.0]);
        app.save_scenario();
        assert!(!app.status_error, "{}", app.status);
        let reloaded = Scenario::load(&path).unwrap();
        assert_eq!(reloaded, app.scenario);
    }

    #[test]
    fn snapping_object_grid_angle_and_toggle_off_in_app() {
        let scenario = Scenario::from_toml_str(
            r#"
seed = 5
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[kinds.wall]
behavior = "static"
shape = "box"
asset = "wall"
params = {}

[[entities]]
kind = "wall"
position = [5.0, 0.0, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 1.0, 0.5] }]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        assert_eq!(app.scenario.entities.len(), 1);
        // Grid snap only.
        app.snap = SnapConfig {
            enabled: true,
            object_snap: false,
            grid_snap: true,
            grid_step: 0.5,
            ..SnapConfig::default()
        };
        app.spawn_entity("crate", [0.0, 0.0, 0.0]);
        let id = app.scenario.entities.len() as u32 - 1;
        assert_eq!(id, 1);
        let out = app.snap_entity_position(id, [1.12, -2.2, 0.31], None);
        assert!((out.center[0] - 1.0).abs() < 1e-4, "{:?}", out.center);
        assert!((out.center[1] - -2.0).abs() < 1e-4, "{:?}", out.center);
        assert!((out.center[2] - 0.5).abs() < 1e-4, "{:?}", out.center);
        // Axis lock leaves the locked axis exact.
        let locked = app.snap_entity_position(id, [1.12, -2.2, 0.31], Some(0));
        assert_eq!(locked.center[0], 1.12);
        assert!((locked.center[1] - -2.0).abs() < 1e-4);
        // Object snap: wall#0 box spans x 4..6; crate (half 0.14) proposed at
        // x=5.8 has its right edge 5.94, 0.06 from the wall's right edge x=6.0
        // -> snaps flush (center 6.0 - 0.14 = 5.86).
        app.snap = SnapConfig {
            enabled: true,
            object_snap: true,
            object_distance: 0.4,
            grid_snap: false,
            ..SnapConfig::default()
        };
        let crate_size = app.entity_current_size(id);
        assert!((crate_size - 0.14).abs() < 1e-4, "crate size {crate_size}");
        let proposed = [5.8, 0.0, 0.0];
        let out = app.snap_entity_position(id, proposed, None);
        assert!(out.via_object[0], "expected object snap: {:?}", out);
        assert!(
            (out.center[0] - (6.0 - crate_size)).abs() < 1e-3,
            "center {:?}",
            out.center
        );
        // Toggle off -> exact free placement.
        app.snap.enabled = false;
        let off = app.snap_entity_position(id, proposed, None);
        assert_eq!(
            off.center,
            entity_snap_box(&app.scenario, id, proposed, crate_size).center
        );
        assert_eq!(off.delta, [0.0; 3]);
        // Angle snap through the rotate modal (37 deg -> 30 deg with 15 step).
        app.snap = SnapConfig { enabled: true, angle_snap: true, angle_deg: 15.0, ..SnapConfig::default() };
        app.select_single_entity(Some(id));
        app.start_rotate_selected();
        app.transform_session.as_mut().unwrap().update_rotate(37.0);
        app.apply_transform_preview();
        assert_eq!(app.scenario.entities[id as usize].rotation[1], 30.0);
        app.finish_transform(true);
        assert_eq!(app.undo_stack.len(), 2, "spawn + rotate undo entries");
        app.undo_edit();
        assert_eq!(app.scenario.entities[id as usize].rotation[1], 0.0);
        // Angle snap off preserves free angle (undo cleared selection).
        app.select_single_entity(Some(id));
        app.snap.angle_snap = false;
        app.start_rotate_selected();
        app.transform_session.as_mut().unwrap().update_rotate(37.0);
        app.apply_transform_preview();
        assert!((app.scenario.entities[id as usize].rotation[1] - 37.0).abs() < 1e-4);
        app.finish_transform(false);
    }

    // --- Selection move gizmo tests ---

    #[test]
    fn move_gizmo_geometry_hit_and_axis_param_3d_2d() {
        use eframe::egui;
        let sc = Scenario::default();
        let camera = frame_scenario(&sc);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let aspect = rect.width() / rect.height();
        let center = [0.0, 0.0, 0.0];
        for (view, expected_axes) in [
            (
                ViewMode::View3D,
                vec![TransformAxis::X, TransformAxis::Y, TransformAxis::Z],
            ),
            (ViewMode::View2D, vec![TransformAxis::X, TransformAxis::Z]),
        ] {
            let handles = move_gizmo_handles(&camera, view, aspect, rect, center);
            assert_eq!(
                handles.iter().map(|h| h.axis).collect::<Vec<_>>(),
                expected_axes,
                "{view:?} handles"
            );
            for h in &handles {
                assert!(
                    ((h.tip - h.center).length() - MOVE_GIZMO_LEN_PX).abs() < 1e-3,
                    "{view:?} {:?} length",
                    h.axis
                );
                assert_eq!(move_gizmo_hit(&handles, h.tip), Some(h.axis), "{view:?} tip {:?}", h.axis);
                let mid = h.center + (h.tip - h.center) * 0.6;
                assert_eq!(move_gizmo_hit(&handles, mid), Some(h.axis), "{view:?} mid {:?}", h.axis);
                // Axis parameter round-trips through projection.
                let mut p = center;
                p[h.axis.index()] = 0.5;
                let uv = camera.project(view, aspect, p).expect("axis point visible");
                let got = gizmo_axis_param(&camera, view, aspect, center, h.axis, uv)
                    .expect("axis param");
                assert!((got - 0.5).abs() < 1e-3, "{view:?} {:?}: {got}", h.axis);
            }
            // Center click and clicks away from handles are not gizmo hits.
            assert_eq!(move_gizmo_hit(&handles, handles[0].center), None);
            assert_eq!(
                move_gizmo_hit(&handles, egui::pos2(rect.right() + 40.0, rect.bottom() + 40.0)),
                None
            );
        }
    }

    #[test]
    fn move_gizmo_drag_moves_only_along_axis_click_keeps_selection_and_undo() {
        use eframe::egui;
        use std::cell::Cell;
        use std::rc::Rc;
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [-1.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [3.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        for play in [ScenePlayMode::Simulation, ScenePlayMode::Game] {
            for view in [ViewMode::View3D, ViewMode::View2D] {
                let axes: &[TransformAxis] = if view == ViewMode::View3D {
                    &[TransformAxis::X, TransformAxis::Y, TransformAxis::Z]
                } else {
                    &[TransformAxis::X, TransformAxis::Z]
                };
                for &axis in axes {
                    let mut app = test_app(scenario.clone(), None, play);
                    app.snap.enabled = false;
                    app.view_mode = view;
                    app.camera = frame_scenario(&app.scenario);
                    app.select_single_entity(Some(0));
                    let aspect = 800.0 / 600.0;
                    let ctx = egui::Context::default();
                    let rect_cell = Rc::new(Cell::new(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )));
                    let run = |app: &mut SimulationApp, events: Vec<egui::Event>| {
                        let raw = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(800.0, 600.0),
                            )),
                            events,
                            ..Default::default()
                        };
                        let mut out = ctx.run_ui(raw, |ui| {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(800.0, 600.0),
                                egui::Sense::click_and_drag(),
                            );
                            rect_cell.set(rect);
                            app.viewport_pointer_frame(
                                ui,
                                rect,
                                &response,
                                aspect,
                                InteractionMode::Edit,
                            );
                        });
                        out.textures_delta.clear();
                    };
                    let ev_move = |p: egui::Pos2| egui::Event::PointerMoved(p);
                    let ev_btn = |p: egui::Pos2, pressed: bool| egui::Event::PointerButton {
                        pos: p,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    run(&mut app, vec![]);
                    let rect = rect_cell.get();
                    let center = app.scenario.entities[0].position;
                    let handles =
                        move_gizmo_handles(&app.camera, view, aspect, rect, center);
                    let h = handles
                        .iter()
                        .find(|h| h.axis == axis)
                        .unwrap_or_else(|| panic!("{play:?} {view:?} missing {axis:?} handle"));
                    let press = h.tip;
                    // Click handle without dragging: selection unchanged, no move.
                    run(&mut app, vec![ev_move(press)]);
                    run(&mut app, vec![ev_btn(press, true)]);
                    run(&mut app, vec![ev_btn(press, false)]);
                    assert_eq!(app.selected, Some(0), "handle click keeps selection ({play:?} {view:?} {axis:?})");
                    assert_eq!(app.scenario.entities[0].position, center);
                    assert!(app.undo_stack.is_empty(), "no undo from click");
                    // Drag along the axis.
                    let press_uv = SimulationApp::cursor_uv(rect, press);
                    let t_start =
                        gizmo_axis_param(&app.camera, view, aspect, center, axis, press_uv)
                            .expect("axis param at handle");
                    let delta = 0.35f32;
                    let mut target_world = center;
                    target_world[axis.index()] += t_start + delta;
                    let target_uv = app
                        .camera
                        .project(view, aspect, target_world)
                        .expect("drag target visible");
                    let target = egui::pos2(
                        rect.left() + target_uv[0] * rect.width(),
                        rect.top() + target_uv[1] * rect.height(),
                    );
                    assert!(rect.contains(target), "target {target:?} inside {rect:?}");
                    let mut mid = egui::pos2(0.0, 0.0);
                    mid.x = press.x + (target.x - press.x) * 0.6;
                    mid.y = press.y + (target.y - press.y) * 0.6;
                    run(&mut app, vec![ev_move(press), ev_btn(press, true)]);
                    run(&mut app, vec![ev_move(mid)]);
                    run(&mut app, vec![ev_move(target)]);
                    run(&mut app, vec![ev_btn(target, false)]);
                    let moved = app.scenario.entities[0].position;
                    for a in 0..3 {
                        if a == axis.index() {
                            assert!(
                                (moved[a] - (center[a] + delta)).abs() < 2e-2,
                                "axis {axis:?} moved {moved:?} expected {} ({play:?} {view:?})",
                                center[a] + delta
                            );
                            assert!((moved[a] - center[a]).abs() > 0.1, "axis actually moved");
                        } else {
                            assert_eq!(moved[a], center[a], "other axis {a} untouched ({play:?} {view:?} {axis:?})");
                        }
                    }
                    assert_eq!(app.scenario.entities[1].position, [3.0, 0.0, 0.0], "other entity untouched");
                    assert_eq!(app.selected, Some(0), "selection stays after drag");
                    assert_eq!(app.undo_stack.len(), 1, "one undo entry per gizmo drag");
                    app.undo_edit();
                    assert_eq!(app.scenario.entities[0].position, center, "undo restores position");
                }
            }
        }
    }

    #[test]
    fn move_gizmo_drag_respects_grid_snap_and_world_bounds() {
        use eframe::egui;
        let scenario = Scenario::from_toml_str(
            r#"
seed = 1
half_extent = 2.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        app.view_mode = ViewMode::View2D;
        app.camera = frame_scenario(&app.scenario);
        app.snap = SnapConfig {
            enabled: true,
            object_snap: false,
            grid_snap: true,
            grid_step: 0.5,
            angle_snap: false,
            ..SnapConfig::default()
        };
        app.select_single_entity(Some(0));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let aspect = 800.0 / 600.0;
        let center = [0.0, 0.0, 0.0];
        let handles = move_gizmo_handles(&app.camera, ViewMode::View2D, aspect, rect, center);
        let h = handles.iter().find(|h| h.axis == TransformAxis::X).unwrap();
        let press_uv = SimulationApp::cursor_uv(rect, h.tip);
        let t_start = gizmo_axis_param(&app.camera, ViewMode::View2D, aspect, center, TransformAxis::X, press_uv).unwrap();
        // Raw drag 0.37 along X snaps to the 0.5 grid.
        let target = [t_start + 0.37, 0.0, 0.0];
        let uv = app.camera.project(ViewMode::View2D, aspect, target).unwrap();
        assert!(app.begin_gizmo_drag(TransformAxis::X, h.tip, rect, aspect));
        app.update_gizmo_drag(uv, aspect);
        app.finish_gizmo_drag(true);
        let p = app.scenario.entities[0].position;
        assert!((p[0] - 0.5).abs() < 1e-3, "grid snap to 0.5: {p:?}");
        assert_eq!(p[1], 0.0);
        assert_eq!(p[2], 0.0);
        // World bounds clamp at half_extent - size even with snapping off.
        app.snap.enabled = false;
        let center = p;
        let handles = move_gizmo_handles(&app.camera, ViewMode::View2D, aspect, rect, center);
        let h = handles.iter().find(|h| h.axis == TransformAxis::X).unwrap();
        assert!(app.begin_gizmo_drag(TransformAxis::X, h.tip, rect, aspect));
        app.update_gizmo_drag([1.0, 0.5], aspect);
        app.finish_gizmo_drag(true);
        let bounds = app.scenario.entities[0].position;
        let limit = 2.0 - app.entity_current_size(0);
        assert!((bounds[0] - limit).abs() < 1e-3, "clamped to world bound {limit}: {bounds:?}");
        assert_eq!(bounds[1], 0.0);
        assert_eq!(bounds[2], 0.0);
    }

    #[test]
    fn move_gizmo_drag_moves_group_and_multi_selection_together() {
        let make = |with_group: bool| {
            let scenario = Scenario::from_toml_str(
                r#"
seed = 1
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [-2.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]

[[entities]]
kind = "crate"
position = [3.0, 0.0, 3.0]
"#,
            )
            .unwrap();
            let mut scenario = scenario;
            if with_group {
                scenario.add_group("g".to_owned(), vec![0, 1]).unwrap();
            }
            test_app(scenario, None, ScenePlayMode::Simulation)
        };
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let aspect = 800.0 / 600.0;
        let drag_axis = |app: &mut SimulationApp, axis: TransformAxis, delta: f32| {
            let center = app.gizmo_center().expect("gizmo center");
            let handles = move_gizmo_handles(&app.camera, ViewMode::View2D, aspect, rect, center);
            let h = handles.iter().find(|h| h.axis == axis).unwrap();
            let press_uv = SimulationApp::cursor_uv(rect, h.tip);
            let t_start = gizmo_axis_param(&app.camera, ViewMode::View2D, aspect, center, axis, press_uv).unwrap();
            let mut target = center;
            target[axis.index()] += t_start + delta;
            let uv = app.camera.project(ViewMode::View2D, aspect, target).unwrap();
            assert!(app.begin_gizmo_drag(axis, h.tip, rect, aspect));
            app.update_gizmo_drag(uv, aspect);
            app.finish_gizmo_drag(true);
        };
        // Group selection: both members translate, non-member untouched.
        let mut app = make(true);
        app.snap.enabled = false;
        app.view_mode = ViewMode::View2D;
        app.camera = frame_scenario(&app.scenario);
        app.select_group(0);
        drag_axis(&mut app, TransformAxis::X, 0.6);
        let p = |app: &SimulationApp, id: usize| app.scenario.entities[id].position;
        assert!((p(&app, 0)[0] - -1.4).abs() < 2e-2, "group member 0 {:?}", p(&app, 0));
        assert!((p(&app, 1)[0] - 0.6).abs() < 2e-2, "group member 1 {:?}", p(&app, 1));
        assert_eq!(p(&app, 0)[1], 0.0);
        assert_eq!(p(&app, 1)[2], 0.0);
        assert_eq!(p(&app, 2), [3.0, 0.0, 3.0], "non-member untouched");
        assert_eq!(app.selected_group, Some(0), "group selection preserved");
        assert_eq!(app.undo_stack.len(), 1);
        app.undo_edit();
        assert_eq!(p(&app, 0), [-2.0, 0.0, 0.0]);
        assert_eq!(p(&app, 1), [0.0, 0.0, 0.0]);
        // Multi-selection (selected + multi_selected) also moves together.
        let mut app = make(false);
        app.snap.enabled = false;
        app.view_mode = ViewMode::View2D;
        app.camera = frame_scenario(&app.scenario);
        app.select_single_entity(Some(0));
        app.toggle_multi_entity(1);
        drag_axis(&mut app, TransformAxis::Z, 0.5);
        assert!((p(&app, 0)[2] - 0.5).abs() < 2e-2, "multi member 0 {:?}", p(&app, 0));
        assert!((p(&app, 1)[2] - 0.5).abs() < 2e-2, "multi member 1 {:?}", p(&app, 1));
        assert_eq!(p(&app, 0)[0], -2.0);
        assert_eq!(p(&app, 1)[0], 0.0);
        assert_eq!(p(&app, 2), [3.0, 0.0, 3.0], "unselected untouched");
        assert_eq!(app.selected, Some(0), "multi selection preserved");
        assert!(app.multi_selected.contains(&1));
    }

    // --- Debug window helpers + dedicated tests ---

    fn debug_window_frame(
        app: &mut SimulationApp,
        ctx: &eframe::egui::Context,
        events: Vec<eframe::egui::Event>,
    ) -> Vec<(String, eframe::egui::Rect)> {
        let raw = eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1100.0, 760.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| app.debug_window_ui(ui.ctx()));
        fn walk(shape: &eframe::egui::Shape, out: &mut Vec<(String, eframe::egui::Rect)>) {
            use eframe::egui;
            match shape {
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_owned(),
                    egui::Rect::from_min_size(t.pos, t.galley.size()),
                )),
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            walk(&clipped.shape, &mut texts);
        }
        out.drop_without_applying_deltas();
        texts
    }

    fn debug_window_click(
        app: &mut SimulationApp,
        ctx: &eframe::egui::Context,
        pos: eframe::egui::Pos2,
    ) -> Vec<(String, eframe::egui::Rect)> {
        use eframe::egui;
        let button = |pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let _ = debug_window_frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        let _ = debug_window_frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(true)]);
        debug_window_frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(false)])
    }

    fn debug_text_pos(
        texts: &[(String, eframe::egui::Rect)],
        needle: &str,
        index: usize,
    ) -> eframe::egui::Pos2 {
        texts
            .iter()
            .filter(|(t, _)| t.as_str() == needle)
            .nth(index)
            .map(|(_, r)| r.center())
            .unwrap_or_else(|| panic!("missing Debug window text {needle:?} #{index}"))
    }

    fn debug_has_text(texts: &[(String, eframe::egui::Rect)], needle: &str) -> bool {
        texts.iter().any(|(t, _)| t.as_str() == needle)
    }

    /// Center of the paused egui window's X close button, located from the two
    /// strokes it paints in the title bar's top-right corner.
    fn debug_window_close_center(
        app: &mut SimulationApp,
        ctx: &eframe::egui::Context,
        area: eframe::egui::Rect,
    ) -> eframe::egui::Pos2 {
        use eframe::egui;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 760.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| app.debug_window_ui(ui.ctx()));
        fn collect(shape: &egui::Shape, area: egui::Rect, pts: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::LineSegment { points, .. } => {
                    for p in points {
                        if p.y <= area.min.y + 36.0 && p.x >= area.max.x - 36.0 {
                            pts.push(*p);
                        }
                    }
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect(s, area, pts);
                    }
                }
                _ => {}
            }
        }
        let mut pts = Vec::new();
        for clipped in &out.shapes {
            collect(&clipped.shape, area, &mut pts);
        }
        out.drop_without_applying_deltas();
        assert!(!pts.is_empty(), "no close-button strokes in title bar");
        let sum = pts.iter().fold(egui::Vec2::ZERO, |a, p| a + p.to_vec2());
        (sum / pts.len() as f32).to_pos2()
    }

    #[test]
    fn debug_window_toggles_f3_top_bar_and_resets_on_scene_switch() {
        let scenario = Scenario::default();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        assert!(!app.debug_open);
        // F3 ignored while typing, toggles otherwise, not in Data mode.
        app.debug_toggle_key(true, true);
        assert!(!app.debug_open);
        app.debug_toggle_key(false, false);
        assert!(!app.debug_open);
        app.debug_toggle_key(false, true);
        assert!(app.debug_open);
        app.debug_toggle_key(false, true);
        assert!(!app.debug_open);
        // Top-bar Debug button handler.
        app.toggle_debug();
        assert!(app.debug_open);
        app.mode = AppMode::Data;
        app.debug_toggle_key(false, true);
        assert!(app.debug_open, "F3 ignored outside Scene Editor");
        // Loading/switching a scene slot closes the floating window.
        app.mode = AppMode::SceneEditor;
        let slot = app.snapshot_scene_slot();
        app.install_scene_slot(slot);
        assert!(!app.debug_open, "scene switch closes Debug window");
    }

    #[test]
    fn debug_locations_and_go_focus_camera_in_3d_2d_sim_and_game() {
        let scenario = Scenario::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml"),
        )
        .unwrap();
        assert_eq!(scenario.locations.len(), 9);
        for play in [ScenePlayMode::Simulation, ScenePlayMode::Game] {
            for view in [ViewMode::View3D, ViewMode::View2D] {
                let mut app = test_app(scenario.clone(), None, play);
                app.view_mode = view;
                let list = app.debug_locations();
                assert_eq!(list.len(), scenario.locations.len());
                for (i, loc) in scenario.locations.iter().enumerate() {
                    assert_eq!(list[i].0, loc.name);
                    assert_eq!(list[i].1, loc.position);
                }
                for (i, loc) in scenario.locations.iter().enumerate() {
                    app.camera = frame_scenario(&scenario);
                    let before = app.camera;
                    assert!(app.debug_go_location(i), "{play:?} {view:?} location {i}");
                    assert!(!app.status_error);
                    assert!(app.status.contains(&loc.name), "status {:?}", app.status);
                    match view {
                        ViewMode::View3D => {
                            assert_eq!(app.camera.target, loc.position);
                            assert_eq!(app.camera.distance, before.distance);
                            assert_eq!(app.camera.yaw, before.yaw);
                            assert_eq!(app.camera.pitch, before.pitch);
                            assert_eq!(app.camera.pan_2d, before.pan_2d);
                        }
                        ViewMode::View2D => {
                            assert_eq!(app.camera.pan_2d, [loc.position[0], loc.position[2]]);
                            assert_eq!(app.camera.target, before.target);
                            assert_eq!(app.camera.zoom_2d, before.zoom_2d);
                            assert_eq!(app.camera.distance, before.distance);
                        }
                    }
                }
                // Out-of-range Go is a no-op.
                app.camera = frame_scenario(&scenario);
                let before = app.camera;
                app.set_status("unchanged", false);
                assert!(!app.debug_go_location(scenario.locations.len()));
                assert_eq!(app.camera.target, before.target);
                assert_eq!(app.camera.pan_2d, before.pan_2d);
                assert_eq!(app.status, "unchanged");
            }
        }
        // 2D focus uses XZ only; 3D keeps the full position including Y.
        let mut cam = Camera::default();
        focus_camera_on_location(&mut cam, ViewMode::View3D, [1.0, -4.0, 2.0]);
        assert_eq!(cam.target, [1.0, -4.0, 2.0]);
        focus_camera_on_location(&mut cam, ViewMode::View2D, [1.0, -4.0, 2.0]);
        assert_eq!(cam.pan_2d, [1.0, 2.0]);
    }

    #[test]
    fn debug_info_readouts_track_file_state_entities_validation_sim_and_selection() {
        fn info(app: &SimulationApp, key: &str) -> String {
            let lines = app.debug_info_lines();
            lines
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("missing info row {key:?}: {lines:?}"))
        }
        let scenario = Scenario::from_toml_str(
            r#"
seed = 3
half_extent = 10.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]

[[spawn]]
kind = "crate"
count = 5
distribution = "uniform"
region = { type = "box", min = [-2.0, -1.0, -2.0], max = [2.0, 1.0, 2.0] }
overrides = { size = 0.14 }

[[locations]]
name = "Start"
position = [1.0, 0.0, -2.0]
"#,
        )
        .unwrap();
        assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
        let dir = std::env::temp_dir().join(format!("engine_app_debug_info_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("debug_info.toml");
        scenario.save(&path).unwrap();
        let mut app = test_app(scenario.clone(), Some(path.clone()), ScenePlayMode::Simulation);
        assert_eq!(info(&app, "file"), path.display().to_string());
        assert_eq!(info(&app, "state"), "clean");
        assert_eq!(info(&app, "entities"), "6 (1 explicit + 5 spawned)");
        assert_eq!(info(&app, "locations"), "1");
        assert_eq!(info(&app, "validation"), "ok");
        assert_eq!(info(&app, "tick / time"), "0 / 0.00 s");
        assert_eq!(
            info(&app, "state hash"),
            format!("{:016x}", app.sim.state_hash())
        );
        assert_eq!(info(&app, "selected"), "none");
        // Editing marks dirty and updates counts.
        app.spawn_entity("crate", [2.0, 0.0, 2.0]);
        assert_eq!(info(&app, "state"), "dirty");
        assert_eq!(info(&app, "entities"), "7 (2 explicit + 5 spawned)");
        // Selected entity and group readouts.
        app.select_single_entity(Some(0));
        assert_eq!(info(&app, "selected"), "crate #0");
        app.scenario.add_group("g1".to_owned(), vec![0]).unwrap();
        app.select_group(0);
        assert_eq!(info(&app, "selected"), "group g1");
        // Live simulation tick/time/hash.
        app.sim.step_n(3);
        assert_eq!(
            info(&app, "tick / time"),
            format!("3 / {:.2} s", app.sim.time())
        );
        assert_eq!(
            info(&app, "state hash"),
            format!("{:016x}", app.sim.state_hash())
        );
        // Validation issues reported live.
        app.scenario.half_extent = 0.0;
        let issues = app.scenario.validate().len();
        assert!(issues > 0);
        assert_eq!(info(&app, "validation"), format!("{issues} issue(s)"));
        // No save path shows the in-memory label.
        let pathless = test_app(Scenario::default(), None, ScenePlayMode::Simulation);
        assert_eq!(info(&pathless, "file"), "(in memory)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_window_ui_renders_locations_go_info_camera_close_reopen_and_empty() {
        use eframe::egui;
        let scenario = Scenario::from_toml_str(
            r#"
seed = 2
half_extent = 4.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]

[[locations]]
name = "Alpha"
position = [1.0, 0.0, 2.0]

[[locations]]
name = "Beta"
position = [-2.0, 0.0, -3.0]
"#,
        )
        .unwrap();
        let mut app = test_app(scenario, None, ScenePlayMode::Simulation);
        let ctx = egui::Context::default();
        // Closed by default: no window text.
        let closed = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(!debug_has_text(&closed, "Debug"));
        app.toggle_debug();
        // First pass measures a new egui Window; the second paints it.
        let _ = debug_window_frame(&mut app, &ctx, vec![]);
        let t0 = debug_window_frame(&mut app, &ctx, vec![]);
        for expected in [
            "Debug",
            "LOCATIONS",
            "Alpha  (1.0, 2.0)",
            "Beta  (-2.0, -3.0)",
            "INFO",
            "file",
            "(in memory)",
            "state",
            "clean",
            "entities",
            "1 (1 explicit + 0 spawned)",
            "locations",
            "2",
            "validation",
            "ok",
            "tick / time",
            "0 / 0.00 s",
            "state hash",
            "selected",
            "none",
            "CAMERA",
            "Fit world",
            "Top-down 2D",
        ] {
            assert!(
                debug_has_text(&t0, expected),
                "missing {expected:?} in {:?}",
                t0.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
            );
        }
        assert!(debug_has_text(&t0, &format!("{:016x}", app.sim.state_hash())));
        // Click Go for Alpha -> 3D camera target follows the location.
        let go_alpha = debug_text_pos(&t0, "Go", 0);
        let _ = debug_window_click(&mut app, &ctx, go_alpha);
        assert_eq!(app.view_mode, ViewMode::View3D);
        assert_eq!(app.camera.target, [1.0, 0.0, 2.0]);
        assert!(app.status.contains("Alpha"), "status {:?}", app.status);
        // In 2D, Go for Beta pans to its XZ.
        app.view_mode = ViewMode::View2D;
        let t1 = debug_window_frame(&mut app, &ctx, vec![]);
        let go_beta = debug_text_pos(&t1, "Go", 1);
        let _ = debug_window_click(&mut app, &ctx, go_beta);
        assert_eq!(app.camera.pan_2d, [-2.0, -3.0]);
        assert!(app.status.contains("Beta"), "status {:?}", app.status);
        // Fit world resets camera to the whole world box at max distance.
        let t2 = debug_window_frame(&mut app, &ctx, vec![]);
        let fit_pos = debug_text_pos(&t2, "Fit world", 0);
        let _ = debug_window_click(&mut app, &ctx, fit_pos);
        let fit = fit_world_camera(&app.scenario);
        assert_eq!(app.camera.target, [0.0, 0.0, 0.0]);
        assert_eq!(app.camera.distance, app.camera.max_distance);
        assert!((app.camera.distance - fit.distance).abs() < 1e-4);
        assert_eq!(app.status, "camera → fit world");
        // Top-down 2D switches to the 2D floor plan and frames the world.
        app.view_mode = ViewMode::View3D;
        app.camera.pan_2d = [1.5, -1.5];
        app.camera.zoom_2d = 3.0;
        let t3 = debug_window_frame(&mut app, &ctx, vec![]);
        let top_pos = debug_text_pos(&t3, "Top-down 2D", 0);
        let _ = debug_window_click(&mut app, &ctx, top_pos);
        assert_eq!(app.view_mode, ViewMode::View2D);
        assert_eq!(app.camera.pan_2d, [0.0, 0.0]);
        let mut expected_cam = Camera::default();
        expected_cam.frame_2d_world(app.scenario.half_extent);
        assert!((app.camera.zoom_2d - expected_cam.zoom_2d).abs() < 1e-6);
        assert_eq!(app.status, "view → top-down 2D");
        // Close via the window X button, verify not rendered, reopen via F3.
        let t4 = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(debug_has_text(&t4, "Debug"));
        let title_pos = debug_text_pos(&t4, "Debug", 0);
        let rect = ctx
            .memory(|m| {
                m.layer_ids()
                    .filter_map(|layer| m.area_rect(layer.id))
                    .filter(|r| r.contains(title_pos))
                    .min_by(|a, b| {
                        (a.width() * a.height())
                            .partial_cmp(&(b.width() * b.height()))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
            .expect("Debug window area rect");
        let close_pos = debug_window_close_center(&mut app, &ctx, rect);
        let _ = debug_window_click(&mut app, &ctx, close_pos);
        assert!(!app.debug_open, "close button closes the Debug window");
        let t5 = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(!debug_has_text(&t5, "Debug"), "closed window is not rendered");
        app.debug_toggle_key(false, true);
        assert!(app.debug_open);
        let _ = debug_window_frame(&mut app, &ctx, vec![]);
        let t6 = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(debug_has_text(&t6, "Debug"));
        assert!(debug_has_text(&t6, "Alpha  (1.0, 2.0)"));
        assert!(debug_has_text(&t6, "LOCATIONS"));
        // Hidden in Data mode, returns in Scene Editor.
        app.mode = AppMode::Data;
        let t7 = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(!debug_has_text(&t7, "Debug"));
        app.mode = AppMode::SceneEditor;
        let _ = debug_window_frame(&mut app, &ctx, vec![]);
        let t8 = debug_window_frame(&mut app, &ctx, vec![]);
        assert!(debug_has_text(&t8, "Debug"));
        // Scenario without locations shows the empty message; camera actions still work.
        let empty_scenario = Scenario::from_toml_str(
            r#"
seed = 4
half_extent = 4.0

[kinds.crate]
behavior = "physics"
shape = "box"
asset = "crate"
params = { size = { type = "f32", default = 0.14, min = 0.05, max = 1.0 } }

[[entities]]
kind = "crate"
position = [0.0, 0.0, 0.0]
"#,
        )
        .unwrap();
        let mut empty = test_app(empty_scenario, None, ScenePlayMode::Simulation);
        empty.debug_open = true;
        assert!(empty.debug_locations().is_empty());
        assert!(!empty.debug_go_location(0));
        let ctx2 = egui::Context::default();
        let _ = debug_window_frame(&mut empty, &ctx2, vec![]);
        let te = debug_window_frame(&mut empty, &ctx2, vec![]);
        assert!(debug_has_text(&te, "no locations in scenario"));
        assert!(!debug_has_text(&te, "Go"));
        assert!(debug_has_text(&te, "1 (1 explicit + 0 spawned)"));
        let fit_pos = debug_text_pos(&te, "Fit world", 0);
        let _ = debug_window_click(&mut empty, &ctx2, fit_pos);
        assert_eq!(empty.camera.distance, empty.camera.max_distance);
        assert_eq!(empty.camera.target, [0.0, 0.0, 0.0]);
        assert_eq!(empty.status, "camera → fit world");
    }

    // --- Full-app RawInput click-selection regression (real layout/pointer path) ---

    fn full_app_frame(
        app: &mut SimulationApp,
        ctx: &eframe::egui::Context,
        screen: eframe::egui::Rect,
        events: Vec<eframe::egui::Event>,
    ) {
        use eframe::egui;
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.app_ui(ui));
        out.drop_without_applying_deltas();
    }

    #[test]
    fn full_app_click_selects_first_click_in_sim_and_game_3d_and_2d() {
        use eframe::egui;
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cases = [
            (
                "scenarios/assets_playground.toml",
                None::<&str>,
                ScenePlayMode::Simulation,
            ),
            (
                "scenarios/game_demo.toml",
                Some("scenarios/game_demo.game.toml"),
                ScenePlayMode::Game,
            ),
        ];
        for (scenario_rel, sidecar, play) in cases {
            let scenario = Scenario::load(root.join(scenario_rel)).expect("scenario");
            for view in [ViewMode::View3D, ViewMode::View2D] {
                let mut app = test_app(
                    scenario.clone(),
                    sidecar.map(|p| root.join(p)),
                    play,
                );
                app.view_mode = view;
                app.camera = frame_scenario(&app.scenario);
                app.selected = None;
                app.right_tab = RightTab::Mode;
                app.transport.pause();
                let ctx = egui::Context::default();
                let screen = egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                );
                full_app_frame(&mut app, &ctx, screen, vec![]);
                let rect = app
                    .viewport_rect
                    .expect("viewport laid out in full app");
                let aspect = rect.width() / rect.height();
                // Find a visible explicit entity whose projected center screen
                // point picks an entity (front-most) in this view.
                let mut target = None;
                for e in &app.entities {
                    if !e.explicit {
                        continue;
                    }
                    let Some(uv) = app.camera.project(view, aspect, e.position) else {
                        continue;
                    };
                    if !(0.08..0.92).contains(&uv[0]) || !(0.15..0.92).contains(&uv[1]) {
                        continue;
                    }
                    let pos = rect.left_top()
                        + egui::vec2(uv[0] * rect.width(), uv[1] * rect.height());
                    if let Some((hit, _)) = app.pick_entity_at_pixels(rect, aspect, uv) {
                        target = Some((e.id, hit, pos));
                        break;
                    }
                }
                let (entity_id, hit_id, pos) =
                    target.unwrap_or_else(|| panic!("{play:?} {view:?}: visible entity"));
                // Move, press, release (real egui click sequence).
                full_app_frame(
                    &mut app,
                    &ctx,
                    screen,
                    vec![egui::Event::PointerMoved(pos)],
                );
                full_app_frame(
                    &mut app,
                    &ctx,
                    screen,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    }],
                );
                full_app_frame(
                    &mut app,
                    &ctx,
                    screen,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Default::default(),
                    }],
                );
                assert_eq!(
                    app.selected,
                    Some(hit_id),
                    "{play:?} {view:?}: first click on entity #{entity_id} (hit #{hit_id}) at {pos:?} must select it"
                );
                assert_eq!(
                    app.right_tab,
                    RightTab::Object,
                    "{play:?} {view:?}: new selection switches right panel to Object"
                );
                // Empty-space click inside the viewport deselects.
                let empty = rect.left_top() + egui::vec2(rect.width() * 0.5, rect.height() * 0.97);
                let euv = [
                    ((empty.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                    ((empty.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
                ];
                if app.pick_entity_at_pixels(rect, aspect, euv).is_none() {
                    full_app_frame(
                        &mut app,
                        &ctx,
                        screen,
                        vec![egui::Event::PointerMoved(empty)],
                    );
                    full_app_frame(
                        &mut app,
                        &ctx,
                        screen,
                        vec![egui::Event::PointerButton {
                            pos: empty,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: Default::default(),
                        }],
                    );
                    full_app_frame(
                        &mut app,
                        &ctx,
                        screen,
                        vec![egui::Event::PointerButton {
                            pos: empty,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: Default::default(),
                        }],
                    );
                    assert_eq!(
                        app.selected, None,
                        "{play:?} {view:?}: empty click deselects"
                    );
                }
            }
        }
    }
}
