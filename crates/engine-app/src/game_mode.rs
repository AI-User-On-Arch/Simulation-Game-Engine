//! Scene play mode (`Simulation | Game`) helpers: sidecar config path, input
//! mapping from egui keys, and runtime session state.

use std::path::{Path, PathBuf};

use engine_core::Scenario;
use engine_game::{ControlKeys, ControlsConfig, GameConfig, GameInput, GameSession, GameStatus};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScenePlayMode {
    #[default]
    Simulation,
    Game,
}

impl ScenePlayMode {
    #[allow(dead_code)]
    pub fn toggle(self) -> Self {
        match self {
            Self::Simulation => Self::Game,
            Self::Game => Self::Simulation,
        }
    }

    pub fn is_game(self) -> bool {
        self == Self::Game
    }
}

/// Sidecar path for a scenario: `foo.toml` -> `foo.game.toml` in the same dir.
pub fn game_sidecar_path(scenario_path: &Path) -> PathBuf {
    let stem = scenario_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("scenario");
    let name = format!("{stem}.game.toml");
    match scenario_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Runtime state for the scene Game mode.
#[derive(Clone, Debug)]
pub enum GameRuntime {
    Missing {
        #[allow(dead_code)]
        sidecar: Option<PathBuf>,
    },
    Loaded(GameSession),
    Error(String),
}

impl GameRuntime {
    pub fn label(&self) -> String {
        match self {
            Self::Missing { .. } => "no game config".to_owned(),
            Self::Error(err) => format!("game config error: {err}"),
            Self::Loaded(_) => String::new(),
        }
    }

    #[allow(dead_code)]
    pub fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded(_))
    }
}

/// Load the game sidecar for `scenario_path` against `scenario`.
pub fn load_game_runtime(
    scenario_path: Option<&Path>,
    scenario: &Scenario,
) -> GameRuntime {
    let Some(path) = scenario_path else {
        return GameRuntime::Missing { sidecar: None };
    };
    let sidecar = game_sidecar_path(path);
    if !sidecar.is_file() {
        return GameRuntime::Missing {
            sidecar: Some(sidecar),
        };
    }
    match GameSession::load(&sidecar, scenario) {
        Ok(session) => GameRuntime::Loaded(session),
        Err(err) => GameRuntime::Error(err.to_string()),
    }
}

/// Load the parsed sidecar config (for the editable GAME panel section):
/// returns `(sidecar_path, config)` when the file exists and parses.
pub fn load_game_config(scenario_path: Option<&Path>) -> Option<(PathBuf, GameConfig)> {
    let path = scenario_path?;
    let sidecar = game_sidecar_path(path);
    let config = GameConfig::load(&sidecar).ok()?;
    Some((sidecar, config))
}

/// Compact bottom-strip HUD line for Game mode; the bool flags whether the
/// game config was loaded (true = normal text, false = warning/accent).
pub fn game_hud_line(
    runtime: &GameRuntime,
    sim_tick: u64,
    running: bool,
    paused: bool,
) -> (String, bool) {
    match runtime {
        GameRuntime::Loaded(session) => {
            let text = match session.status() {
                GameStatus::Won => format!("Won in {} ticks", session.ticks()),
                GameStatus::Lost => format!("Lost at {} ticks", session.ticks()),
                GameStatus::Running => {
                    let state = if running {
                        "running"
                    } else if paused {
                        "paused"
                    } else {
                        "stopped"
                    };
                    format!("tick {sim_tick} · {state}")
                }
            };
            (text, true)
        }
        other => (other.label(), false),
    }
}

/// Read-only summary rows for a game config (used by tests and hints).
pub fn format_game_config_lines(config: &GameConfig) -> Vec<(String, String)> {
    let c = &config.controls;
    let target = match (&c.target, &c.kind) {
        (_, Some(kind)) => format!("kind {kind}"),
        (Some(t), None) => format!("entity #{t}"),
        (None, None) => "—".to_owned(),
    };
    let k = &c.keys;
    let mut rows = vec![
        ("target".to_owned(), target),
        (
            "keys".to_owned(),
            format!(
                "left {} · right {} · forward {} · back {} · jump {}",
                k.left, k.right, k.forward, k.back, k.jump
            ),
        ),
        (
            "impulses".to_owned(),
            format!("move {:.2} · jump {:.2}", c.move_impulse, c.jump_impulse),
        ),
        ("plane".to_owned(), c.move_plane.as_str().to_owned()),
    ];
    match &config.objective {
        Some(obj) => {
            let limit = if obj.has_max_steps() {
                format!("max_steps {}", obj.max_steps)
            } else {
                "no step limit".to_owned()
            };
            rows.push((
                "objective".to_owned(),
                format!(
                    "{} · center [{:.2}, {:.2}, {:.2}] · radius {:.2} · {}",
                    obj.kind.as_str(),
                    obj.center[0],
                    obj.center[1],
                    obj.center[2],
                    obj.radius,
                    limit
                ),
            ));
        }
        None => rows.push((
            "objective".to_owned(),
            "none".to_owned(),
        )),
    }
    rows
}

/// Convert an egui key into the engine-game key name vocabulary ("KeyA", "Space", ...).
pub fn egui_key_name(key: eframe::egui::Key) -> Option<&'static str> {
    use eframe::egui::Key;
    Some(match key {
        Key::A => "KeyA",
        Key::B => "KeyB",
        Key::C => "KeyC",
        Key::D => "KeyD",
        Key::E => "KeyE",
        Key::F => "KeyF",
        Key::G => "KeyG",
        Key::H => "KeyH",
        Key::I => "KeyI",
        Key::J => "KeyJ",
        Key::K => "KeyK",
        Key::L => "KeyL",
        Key::M => "KeyM",
        Key::N => "KeyN",
        Key::O => "KeyO",
        Key::P => "KeyP",
        Key::Q => "KeyQ",
        Key::R => "KeyR",
        Key::S => "KeyS",
        Key::T => "KeyT",
        Key::U => "KeyU",
        Key::V => "KeyV",
        Key::W => "KeyW",
        Key::X => "KeyX",
        Key::Y => "KeyY",
        Key::Z => "KeyZ",
        Key::Num0 => "Digit0",
        Key::Num1 => "Digit1",
        Key::Num2 => "Digit2",
        Key::Num3 => "Digit3",
        Key::Num4 => "Digit4",
        Key::Num5 => "Digit5",
        Key::Num6 => "Digit6",
        Key::Num7 => "Digit7",
        Key::Num8 => "Digit8",
        Key::Num9 => "Digit9",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::Escape => "Escape",
        Key::ShiftLeft => "ShiftLeft",
        Key::ShiftRight => "ShiftRight",
        _ => return None,
    })
}

/// Inverse of [`egui_key_name`] for configured key bindings ("KeyA", "Space", ...).
pub fn egui_key_from_name(name: &str) -> Option<eframe::egui::Key> {
    use eframe::egui::Key;
    if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()) {
        return egui_key_from_name_letters(&format!("Key{}", name.to_ascii_uppercase()));
    }
    Some(match name {
        "0" | "Digit0" => Key::Num0,
        "1" | "Digit1" => Key::Num1,
        "2" | "Digit2" => Key::Num2,
        "3" | "Digit3" => Key::Num3,
        "4" | "Digit4" => Key::Num4,
        "5" | "Digit5" => Key::Num5,
        "6" | "Digit6" => Key::Num6,
        "7" | "Digit7" => Key::Num7,
        "8" | "Digit8" => Key::Num8,
        "9" | "Digit9" => Key::Num9,
        _ => return egui_key_from_name_letters(name),
    })
}

fn egui_key_from_name_letters(name: &str) -> Option<eframe::egui::Key> {
    use eframe::egui::Key;
    Some(match name {
        "KeyA" => Key::A,
        "KeyB" => Key::B,
        "KeyC" => Key::C,
        "KeyD" => Key::D,
        "KeyE" => Key::E,
        "KeyF" => Key::F,
        "KeyG" => Key::G,
        "KeyH" => Key::H,
        "KeyI" => Key::I,
        "KeyJ" => Key::J,
        "KeyK" => Key::K,
        "KeyL" => Key::L,
        "KeyM" => Key::M,
        "KeyN" => Key::N,
        "KeyO" => Key::O,
        "KeyP" => Key::P,
        "KeyQ" => Key::Q,
        "KeyR" => Key::R,
        "KeyS" => Key::S,
        "KeyT" => Key::T,
        "KeyU" => Key::U,
        "KeyV" => Key::V,
        "KeyW" => Key::W,
        "KeyX" => Key::X,
        "KeyY" => Key::Y,
        "KeyZ" => Key::Z,
        "Digit0" => Key::Num0,
        "Digit1" => Key::Num1,
        "Digit2" => Key::Num2,
        "Digit3" => Key::Num3,
        "Digit4" => Key::Num4,
        "Digit5" => Key::Num5,
        "Digit6" => Key::Num6,
        "Digit7" => Key::Num7,
        "Digit8" => Key::Num8,
        "Digit9" => Key::Num9,
        "Space" => Key::Space,
        "Enter" => Key::Enter,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "Escape" => Key::Escape,
        "Shift" | "ShiftLeft" => Key::ShiftLeft,
        "ShiftRight" => Key::ShiftRight,
        _ => return None,
    })
}

/// Friendly key label from a config binding (`KeyE` -> `E`, `Digit5`/`5` ->
/// `5`, `Space` -> `Space`).
pub fn key_label(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("Key") {
        rest.to_owned()
    } else if let Some(rest) = raw.strip_prefix("Digit") {
        rest.to_owned()
    } else if matches!(raw, "ShiftLeft" | "ShiftRight" | "Shift") {
        "Shift".to_owned()
    } else {
        raw.to_owned()
    }
}

/// Controls-menu rows derived from the live game config bindings.
pub fn control_binding_rows(controls: &ControlsConfig) -> Vec<(String, String)> {
    let keys = &controls.keys;
    vec![
        ("Move forward".to_owned(), key_label(&keys.forward)),
        ("Move back".to_owned(), key_label(&keys.back)),
        ("Move left".to_owned(), key_label(&keys.left)),
        ("Move right".to_owned(), key_label(&keys.right)),
        ("Jump".to_owned(), key_label(&keys.jump)),
        ("Run".to_owned(), key_label(&controls.run_key)),
        ("Grab / place".to_owned(), key_label(&controls.grab_key)),
        ("Launch".to_owned(), key_label(&controls.throw_key)),
        ("Restart".to_owned(), "R".to_owned()),
        ("Controls".to_owned(), "F1".to_owned()),
        ("Close".to_owned(), "Esc".to_owned()),
    ]
}

/// Compact HUD controls line from the configured bindings.
pub fn play_controls_note(controls: &ControlsConfig) -> String {
    let keys = &controls.keys;
    format!(
        "move {}/{}/{}/{} · jump {} · {} run · {} grab/place · {} launch · R restart · Esc close · F1 controls",
        key_label(&keys.forward),
        key_label(&keys.left),
        key_label(&keys.back),
        key_label(&keys.right),
        key_label(&keys.jump),
        key_label(&controls.run_key),
        key_label(&controls.grab_key),
        key_label(&controls.throw_key),
    )
}

/// Ground-plane movement axes `(away, right)` (xz) for an orbit camera `yaw`
/// (radians, same convention as `engine_render::Camera::yaw`): `away` is the
/// direction away from the camera (W), `right` is screen-right (D). At
/// `yaw == 0` the old world axes are kept as fallback (`away = +Z`,
/// `right = +X`).
pub fn move_axes_for_yaw(yaw: f32) -> ([f32; 2], [f32; 2]) {
    if yaw.abs() < 1.0e-6 {
        return ([0.0, 1.0], [1.0, 0.0]);
    }
    let (s, c) = yaw.sin_cos();
    // away = -eye_dir_xz = (-cos, -sin); right = cross(away, up) = (sin, -cos).
    ([-c, -s], [s, -c])
}

/// Continuous world-space desired movement direction on XZ from logical input
/// and camera yaw (W away, S toward, A left, D right; normalized diagonal;
/// `None` when no direction is held). Uses the same axes as the 8-way input
/// mapping so facing matches what engine-game applies; at yaw 0 it falls back
/// to old +X/+Z world axes.
pub fn camera_relative_desired_dir(
    camera_yaw: f32,
    input: GameInput,
) -> Option<[f32; 2]> {
    let f = (input.forward as i32 - input.back as i32) as f32;
    let r = (input.right as i32 - input.left as i32) as f32;
    if f == 0.0 && r == 0.0 {
        return None;
    }
    let (away, right) = move_axes_for_yaw(camera_yaw);
    let mut x = f * away[0] + r * right[0];
    let mut z = f * away[1] + r * right[1];
    let len = (x * x + z * z).sqrt();
    if len > 1e-6 {
        x /= len;
        z /= len;
    }
    Some([x, z])
}

/// Map held WASD keys + jump to a world-axis `GameInput` using the camera yaw:
/// W = away from camera, S = toward, A = screen-left, D = screen-right,
/// projected on the XZ move plane and snapped to the nearest 8-way direction
/// (engine-game's logical input is axis-based; diagonals are normalized there).
/// Jump is preserved unchanged (latch handled by the caller).
#[allow(dead_code)]
pub fn camera_relative_game_input(
    keys: &ControlKeys,
    held: impl IntoIterator<Item = eframe::egui::Key>,
    camera_yaw: f32,
) -> GameInput {
    let logical = game_input_from_egui(keys, held);
    let f = (logical.forward as i32 - logical.back as i32) as f32;
    let r = (logical.right as i32 - logical.left as i32) as f32;
    if f == 0.0 && r == 0.0 {
        return GameInput {
            jump: logical.jump,
            ..GameInput::NONE
        };
    }
    let (away, right) = move_axes_for_yaw(camera_yaw);
    let mut vx = f * away[0] + r * right[0];
    let mut vz = f * away[1] + r * right[1];
    let len = (vx * vx + vz * vz).sqrt();
    if len > 1.0e-6 {
        vx /= len;
        vz /= len;
    }
    // Snap to the nearest 8-way world direction (threshold ~sin 22.5 deg).
    const DIAG: f32 = 0.382_683_4;
    let sx = if vx > DIAG {
        1
    } else if vx < -DIAG {
        -1
    } else {
        0
    };
    let sz = if vz > DIAG {
        1
    } else if vz < -DIAG {
        -1
    } else {
        0
    };
    GameInput {
        left: sx < 0,
        right: sx > 0,
        forward: sz > 0,
        back: sz < 0,
        jump: logical.jump,
        grab: logical.grab,
        throw: logical.throw,
        run: logical.run,
    }
}

/// ControlsConfig-aware variant (includes grab/throw keys).
pub fn camera_relative_game_input_controls(
    controls: &ControlsConfig,
    held: impl IntoIterator<Item = eframe::egui::Key>,
    camera_yaw: f32,
) -> GameInput {
    let logical = game_input_from_controls(controls, held);
    let f = (logical.forward as i32 - logical.back as i32) as f32;
    let r = (logical.right as i32 - logical.left as i32) as f32;
    if f == 0.0 && r == 0.0 {
        return GameInput {
            jump: logical.jump,
            grab: logical.grab,
            throw: logical.throw,
            run: logical.run,
            ..GameInput::NONE
        };
    }
    let (away, right) = move_axes_for_yaw(camera_yaw);
    let mut vx = f * away[0] + r * right[0];
    let mut vz = f * away[1] + r * right[1];
    let len = (vx * vx + vz * vz).sqrt();
    if len > 1.0e-6 {
        vx /= len;
        vz /= len;
    }
    const DIAG: f32 = 0.382_683_4;
    let sx = if vx > DIAG { 1 } else if vx < -DIAG { -1 } else { 0 };
    let sz = if vz > DIAG { 1 } else if vz < -DIAG { -1 } else { 0 };
    GameInput {
        left: sx < 0,
        right: sx > 0,
        forward: sz > 0,
        back: sz < 0,
        jump: logical.jump,
        grab: logical.grab,
        throw: logical.throw,
        run: logical.run,
    }
}

/// Raw egui keys -> GameInput through ControlsConfig (movement + jump +
/// grab/throw via ControlsConfig::input_from_keys).
pub fn game_input_from_controls(
    controls: &ControlsConfig,
    held: impl IntoIterator<Item = eframe::egui::Key>,
) -> GameInput {
    let names: Vec<&'static str> = held.into_iter().filter_map(egui_key_name).collect();
    controls.input_from_keys(names)
}

/// Map held egui keys to a logical GameInput using the configured key bindings.
pub fn game_input_from_egui(
    keys: &ControlKeys,
    held: impl IntoIterator<Item = eframe::egui::Key>,
) -> GameInput {
    let names: Vec<&'static str> = held.into_iter().filter_map(egui_key_name).collect();
    keys.input_from_keys(names)
}

/// Game uses the same editor interaction rule as Simulation: the Edit/View
/// toggle controls pointer behavior in both sub-modes (never forced View).
pub fn effective_interaction(
    _play: ScenePlayMode,
    mode: crate::interaction::InteractionMode,
) -> crate::interaction::InteractionMode {
    mode
}

/// Four-panel Scene Editor layout (outliner, center viewport, right panel,
/// bottom strip) is shown identically in Simulation and Game; only Fullscreen
/// hides the panels.
pub fn editor_panels_visible(fullscreen: bool, _play: ScenePlayMode) -> bool {
    !fullscreen
}

/// The GAME right-panel section appears in Game sub-mode (in addition to the
/// standard sections), and never replaces the other panels.
pub fn game_section_present(play: ScenePlayMode) -> bool {
    play.is_game()
}

/// Input is applied only in Game mode while the transport is Running.
pub fn applies_game_input(mode: ScenePlayMode, running: bool) -> bool {
    mode.is_game() && running
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Key;
    use engine_core::{Distribution, Region, Scenario, SpawnRule};
    use engine_game::{GameConfig, GameInput, MovePlane};

    fn scenario_with_particle() -> Scenario {
        let mut s = Scenario::default();
        s.spawn_rules.push(SpawnRule {
            kind: "particle".into(),
            count: 2,
            region: Region::Box {
                min: [-0.4, -0.4, -0.4],
                max: [0.4, 0.4, 0.4],
            },
            distribution: Distribution::Uniform,
            overrides: Default::default(),
        });
        s
    }

    #[test]
    fn sidecar_path_and_runtime_load_presence_and_absence() {
        assert_eq!(
            game_sidecar_path(Path::new("scenarios/game_demo.toml")),
            PathBuf::from("scenarios/game_demo.game.toml")
        );
        assert_eq!(
            game_sidecar_path(Path::new("foo.toml")),
            PathBuf::from("foo.game.toml")
        );
        let scenario = scenario_with_particle();
        let missing = load_game_runtime(None, &scenario);
        assert!(matches!(missing, GameRuntime::Missing { sidecar: None }));
        assert_eq!(missing.label(), "no game config");
        assert!(!missing.is_loaded());

        let dir = std::env::temp_dir().join(format!("engine_app_game_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scenario_path = dir.join("scene.toml");
        let missing_file = load_game_runtime(Some(&scenario_path), &scenario);
        assert!(matches!(missing_file, GameRuntime::Missing { sidecar: Some(_) }));
        assert_eq!(missing_file.label(), "no game config");

        let sidecar = game_sidecar_path(&scenario_path);
        std::fs::write(
            &sidecar,
            "[controls]\nkind = \"particle\"\nmove_impulse = 1.5\njump_impulse = 2.5\nmove_plane = \"xz\"\n",
        )
        .unwrap();
        let loaded = load_game_runtime(Some(&scenario_path), &scenario);
        assert!(loaded.is_loaded());
        assert_eq!(loaded.label(), "");

        std::fs::write(&sidecar, "[controls]\nkind = \"missing_kind\"\n").unwrap();
        let bad = load_game_runtime(Some(&scenario_path), &scenario);
        assert!(matches!(bad, GameRuntime::Error(_)));
        assert!(bad.label().starts_with("game config error"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_and_config_keys_map_to_game_input() {
        let keys = ControlKeys::default();
        let held = [Key::W, Key::A, Key::S, Key::D, Key::Space];
        let input = game_input_from_egui(&keys, held);
        assert_eq!(
            input,
            GameInput {
                left: true,
                right: true,
                forward: true,
                back: true,
                jump: true,
                ..GameInput::NONE
            }
        );
        assert_eq!(
            game_input_from_egui(&keys, [Key::W, Key::Space]),
            GameInput {
                forward: true,
                jump: true,
                ..GameInput::NONE
            }
        );
        assert_eq!(
            game_input_from_egui(&keys, [Key::Q, Key::Z]),
            GameInput::NONE
        );
        // Custom binding from config.
        let mut custom = ControlKeys::default();
        custom.left = "ArrowLeft".into();
        let input = game_input_from_egui(&custom, [Key::ArrowLeft]);
        assert!(input.left);
        assert!(!input.right);
    }

    #[test]
    fn input_applies_only_running_in_game_mode() {
        assert!(applies_game_input(ScenePlayMode::Game, true));
        assert!(!applies_game_input(ScenePlayMode::Game, false));
        assert!(!applies_game_input(ScenePlayMode::Simulation, true));
        assert!(!applies_game_input(ScenePlayMode::Simulation, false));
        assert_eq!(ScenePlayMode::Simulation.toggle(), ScenePlayMode::Game);
        assert_eq!(ScenePlayMode::Game.toggle(), ScenePlayMode::Simulation);
    }

    #[test]
    fn game_keeps_same_editor_interaction_and_panels() {
        use crate::interaction::InteractionMode;
        for play in [ScenePlayMode::Simulation, ScenePlayMode::Game] {
            assert_eq!(
                effective_interaction(play, InteractionMode::Edit),
                InteractionMode::Edit
            );
            assert_eq!(
                effective_interaction(play, InteractionMode::View),
                InteractionMode::View
            );
            assert!(editor_panels_visible(false, play));
            assert!(!editor_panels_visible(true, play));
        }
        assert!(!game_section_present(ScenePlayMode::Simulation));
        assert!(game_section_present(ScenePlayMode::Game));
    }

    #[test]
    fn game_hud_and_config_summary_lines() {
        let scenario = scenario_with_particle();
        let missing = GameRuntime::Missing { sidecar: None };
        assert_eq!(
            game_hud_line(&missing, 7, false, false),
            ("no game config".to_owned(), false)
        );
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\nmove_impulse = 1.5\njump_impulse = 2.5\nmove_plane = \"xz\"\n[objective]\ntype = \"reach_zone\"\ncenter = [-1.0, -1.5, 0.8]\nradius = 0.45\nmax_steps = 120\n",
        )
        .unwrap();
        let rows = format_game_config_lines(&config);
        let text = rows
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("|");
        for needle in [
            "target=kind particle",
            "keys=left KeyA · right KeyD · forward KeyW · back KeyS · jump Space",
            "impulses=move 1.50 · jump 2.50",
            "plane=xz",
            "objective=reach_zone · center [-1.00, -1.50, 0.80] · radius 0.45 · max_steps 120",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in {text}");
        }
        let mut session = GameSession::new(config, &scenario).unwrap();
        let mut runtime = GameRuntime::Loaded(session.clone());
        assert_eq!(
            game_hud_line(&runtime, 3, true, false),
            ("tick 3 · running".to_owned(), true)
        );
        assert_eq!(
            game_hud_line(&runtime, 3, false, true),
            ("tick 3 · paused".to_owned(), true)
        );
        assert_eq!(
            game_hud_line(&runtime, 3, false, false),
            ("tick 3 · stopped".to_owned(), true)
        );
        // Advance to Lost (objective far away, max_steps 120).
        let mut sim = scenario.build().unwrap();
        for _ in 0..130 {
            let _ = session.advance(&mut sim, GameInput::NONE);
            if session.status() != engine_game::GameStatus::Running {
                break;
            }
        }
        assert_eq!(session.status(), engine_game::GameStatus::Lost);
        runtime = GameRuntime::Loaded(session);
        let (line, loaded) = game_hud_line(&runtime, 120, false, true);
        assert!(line.starts_with("Lost at "), "line={line}");
        assert!(loaded);
    }

    #[test]
    fn no_objective_session_never_wins_or_loses_and_input_keeps_applying() {
        let scenario = scenario_with_particle();
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\nmove_impulse = 2.0\njump_impulse = 3.0\n",
        )
        .unwrap();
        assert!(config.objective.is_none());
        let mut session = GameSession::new(config, &scenario).unwrap();
        assert!(session.objective().is_none());
        let mut sim = scenario.build().unwrap();
        let fwd = GameInput {
            forward: true,
            ..GameInput::NONE
        };
        let mut moved_steps = 0;
        for _ in 0..250 {
            let step = session.advance(&mut sim, fwd).unwrap();
            assert_eq!(step.status, engine_game::GameStatus::Running);
            if step
                .actions
                .iter()
                .any(|a| matches!(a, engine_core::EntityAction::SetVelocity { .. }))
            {
                moved_steps += 1;
            }
        }
        assert_eq!(session.status(), engine_game::GameStatus::Running);
        assert_eq!(moved_steps, 250, "input must keep applying with no objective");
        let (hud, loaded) = game_hud_line(&GameRuntime::Loaded(session), 250, true, false);
        assert_eq!(hud, "tick 250 · running");
        assert!(loaded);
        let rows = format_game_config_lines(
            &GameConfig::from_toml_str("[controls]\nkind = \"particle\"\n").unwrap(),
        );
        assert!(rows.iter().any(|(k, v)| k == "objective" && v == "none"));
    }

    #[test]
    fn objective_present_session_reports_running_tick_and_goal() {
        let scenario = scenario_with_particle();
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\n[objective]\ntype = \"reach_zone\"\ncenter = [5.0, 0.0, 0.0]\nradius = 0.2\n",
        )
        .unwrap();
        let session = GameSession::new(config, &scenario).unwrap();
        assert!(session.objective().is_some());
        let (hud, loaded) = game_hud_line(&GameRuntime::Loaded(session), 12, true, false);
        assert_eq!(hud, "tick 12 · running");
        assert!(loaded);
    }

    #[test]
    fn optional_objective_without_max_steps_never_loses() {
        let scenario = scenario_with_particle();
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\nmove_impulse = 1.5\n[objective]\ntype = \"reach_zone\"\ncenter = [5.0, 0.0, 0.0]\nradius = 0.2\n",
        )
        .unwrap();
        let obj = config.objective.as_ref().unwrap();
        assert!(!obj.has_max_steps());
        assert_eq!(obj.max_steps, engine_game::NO_MAX_STEPS);
        let text = format_game_config_lines(&config)
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<String>();
        assert!(text.contains("no step limit"), "{text}");
        let mut session = GameSession::new(config, &scenario).unwrap();
        let mut sim = scenario.build().unwrap();
        for _ in 0..150 {
            let _ = session.advance(&mut sim, GameInput::NONE);
        }
        assert_eq!(session.status(), engine_game::GameStatus::Running);
        let (hud, loaded) = game_hud_line(&GameRuntime::Loaded(session), 150, true, false);
        assert_eq!(hud, "tick 150 · running");
        assert!(loaded);
    }

    #[test]
    fn load_game_config_reads_existing_sidecar_only() {
        let dir = std::env::temp_dir().join(format!("engine_app_gcfg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scenario_path = dir.join("scene.toml");
        assert!(load_game_config(None).is_none());
        assert!(load_game_config(Some(&scenario_path)).is_none());
        let sidecar = game_sidecar_path(&scenario_path);
        std::fs::write(
            &sidecar,
            "[controls]\nkind = \"ball\"\nmove_impulse = 2.0\n[objective]\ntype = \"reach_zone\"\ncenter = [0.5, 0.0, 0.0]\nradius = 1.0\nmax_steps = 60\n",
        )
        .unwrap();
        let (path, config) = load_game_config(Some(&scenario_path)).expect("sidecar parses");
        assert_eq!(path, sidecar);
        assert_eq!(config.controls.kind.as_deref(), Some("ball"));
        assert_eq!(config.controls.move_impulse, 2.0);
        let obj = config.objective.expect("objective");
        assert_eq!(obj.center, [0.5, 0.0, 0.0]);
        assert_eq!(obj.radius, 1.0);
        assert_eq!(obj.max_steps, 60);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripted_input_reaches_won_and_reset_returns_running_plus_objective_configured() {
        // Player at origin, objective inside initial position -> first advance wins.
        let mut scenario = Scenario::default();
        scenario.entities.push(engine_core::EntityDef {
            kind: "ball".into(),
            position: [0.0, 0.0, 0.0],
            velocity: Some([0.0, 0.0, 0.0]),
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
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"ball\"\nmove_impulse = 1.5\njump_impulse = 2.5\n[objective]\ntype = \"reach_zone\"\ncenter = [0.0, 0.0, 0.0]\nradius = 0.5\nmax_steps = 120\n",
        )
        .unwrap();
        let mut session = GameSession::new(config, &scenario).unwrap();
        assert!(session.objective().is_some());
        let mut sim = scenario.build().unwrap();
        let input = game_input_from_egui(&ControlKeys::default(), [Key::W]);
        let step = session.advance(&mut sim, input).unwrap();
        assert_eq!(step.status, engine_game::GameStatus::Won);
        assert!(session.ticks() >= 1);
        // After Won, further advance is a no-op and the sim is frozen.
        let hash = sim.state_hash();
        let noop = session.advance(&mut sim, GameInput::NONE).unwrap();
        assert!(noop.actions.is_empty());
        assert_eq!(sim.state_hash(), hash);
        // Reset returns Running tick 0.
        session.reset();
        assert_eq!(session.status(), engine_game::GameStatus::Running);
        assert_eq!(session.ticks(), 0);
    }

    #[test]
    fn app_game_loop_held_keys_drive_continuous_control_every_step() {
        let scenario = scenario_with_particle();
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\nmove_impulse = 2.0\njump_impulse = 3.0\n",
        )
        .unwrap();
        let mut session = GameSession::new(config, &scenario).unwrap();
        let mut sim = scenario.build().unwrap();
        let keys = ControlKeys::default();
        // Same path as the app's fixed-step loop: held egui keys each step.
        let held_input = game_input_from_egui(&keys, [Key::W]);
        let mut set_velocity_steps = 0;
        for _ in 0..5 {
            let step = session.advance(&mut sim, held_input).unwrap();
            if step.actions.iter().any(|a| {
                matches!(a, engine_core::EntityAction::SetVelocity { .. })
            }) {
                set_velocity_steps += 1;
            }
            let v = sim.view()[0].velocity;
            assert!(v[2] > 0.0, "held forward should keep +Z velocity, got {v:?}");
        }
        assert_eq!(
            set_velocity_steps, 5,
            "continuous control must apply SetVelocity on every held step"
        );
        assert_eq!(session.status(), engine_game::GameStatus::Running);
    }

    #[test]
    fn game_session_apply_loop_moves_entity_through_public_api() {
        let scenario = scenario_with_particle();
        let config = GameConfig::from_toml_str(
            "[controls]\nkind = \"particle\"\nmove_impulse = 2.0\njump_impulse = 3.0\n",
        )
        .unwrap();
        assert_eq!(config.controls.move_plane, MovePlane::Xz);
        let mut session = GameSession::new(config, &scenario).unwrap();
        let mut sim = scenario.build().unwrap();
        let before = sim.view()[0].velocity;
        let input = game_input_from_egui(&ControlKeys::default(), [Key::W]);
        let actions = session.apply_input(&mut sim, input).unwrap();
        assert_eq!(actions.len(), 1);
        let after = sim.view()[0].velocity;
        // Forward on XZ adds +Z (walking impulse scaled by dt inside Impulse action).
        assert!(after[2] > before[2]);
        // No input: continuous control brakes horizontal velocity within one step.
        let brake = session.apply_input(&mut sim, GameInput::NONE).unwrap();
        assert_eq!(brake.len(), 1);
        assert!(matches!(brake[0], engine_core::EntityAction::SetVelocity { .. }));
        let braked = sim.view()[0].velocity;
        assert!(braked[0].abs() < 1e-6 && braked[2].abs() < 1e-6);
        // Subsequent no-input steps emit no actions and leave state unchanged.
        let h = sim.state_hash();
        assert!(session.apply_input(&mut sim, GameInput::NONE).unwrap().is_empty());
        assert_eq!(sim.state_hash(), h);
    }
}
