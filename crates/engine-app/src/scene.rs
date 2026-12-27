//! Per-sub-mode scenes: Simulation and Game each own a scene path and live
//! state (`SceneSlot`), kept on a small shelf so switching `Simulation <-> Game`
//! swaps scenes instead of sharing one.
//!
//! Defaults: Simulation -> `scenarios/assets_playground.toml`, Game ->
//! `scenarios/game_demo.toml` (+ its `.game.toml` sidecar). An explicit
//! scenario path passed at launch loads that scene in the initial sub-mode.
//! Unsaved edits stay in each sub-mode's in-memory slot while switching.

use std::path::{Path, PathBuf};

use engine_core::Scenario;
use engine_game::GameConfig;

use crate::editor::EditLog;
use crate::game_mode::{load_game_config, load_game_runtime, GameRuntime, ScenePlayMode};
use crate::transport::{StepHistory, Transport};
use engine_core::Simulation;

pub const DEFAULT_SIMULATION_SCENARIO_PATH: &str = "scenarios/assets_playground.toml";
pub const DEFAULT_GAME_SCENARIO_PATH: &str = "scenarios/game_demo.toml";

const EMBEDDED_SIMULATION_SCENARIO: &str =
    include_str!("../../../scenarios/assets_playground.toml");
const EMBEDDED_GAME_SCENARIO: &str = include_str!("../../../scenarios/game_demo.toml");

pub fn default_scenario_path(play: ScenePlayMode) -> &'static str {
    match play {
        ScenePlayMode::Simulation => DEFAULT_SIMULATION_SCENARIO_PATH,
        ScenePlayMode::Game => DEFAULT_GAME_SCENARIO_PATH,
    }
}

pub fn embedded_default_scenario(play: ScenePlayMode) -> &'static str {
    match play {
        ScenePlayMode::Simulation => EMBEDDED_SIMULATION_SCENARIO,
        ScenePlayMode::Game => EMBEDDED_GAME_SCENARIO,
    }
}

/// Resolve a scenario path: existing path relative to cwd wins, else the
/// repository root relative to this crate (so `cargo test` from the crate dir
/// still finds `scenarios/...`); missing explicit paths stay as given.
pub fn resolve_scenario_path(path: &str) -> PathBuf {
    let direct = PathBuf::from(path);
    if direct.exists() {
        return direct;
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path);
    if repo.exists() {
        return repo;
    }
    direct
}

/// Load the initial scene: an explicit path wins, else the sub-mode default.
/// On a load/parse error falls back to the sub-mode's embedded default scenario.
pub fn load_initial_scene(
    play: ScenePlayMode,
    explicit: Option<&str>,
) -> (Scenario, Option<PathBuf>) {
    let path = explicit.unwrap_or_else(|| default_scenario_path(play));
    let resolved = resolve_scenario_path(path);
    let save_path = Some(resolved.clone());
    match Scenario::load(&resolved) {
        Ok(scenario) => (scenario, save_path),
        Err(err) => {
            eprintln!(
                "cannot load {}: {err}; using embedded default scenario for {:?}",
                resolved.display(),
                play
            );
            let scenario = Scenario::from_toml_str(embedded_default_scenario(play))
                .unwrap_or_else(|err| {
                    eprintln!("invalid embedded default scenario: {err}");
                    Scenario::default()
                });
            (scenario, save_path)
        }
    }
}

/// One undo/redo state: scenario snapshot + matching audit log.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub scenario: Scenario,
    pub edits: EditLog,
}

/// All live editor state for one sub-mode's scene.
#[derive(Clone)]
pub struct SceneSlot {
    pub scenario: Scenario,
    pub save_path: Option<PathBuf>,
    pub baseline: Scenario,
    pub sim: Simulation,
    pub transport: Transport,
    pub edits: EditLog,
    /// Per-scene undo/redo stacks (isolated per sub-mode slot).
    pub undo_stack: Vec<HistoryEntry>,
    pub redo_stack: Vec<HistoryEntry>,
    pub selected: Option<u32>,
    pub step_history: StepHistory,
    pub game_runtime: GameRuntime,
    pub game_config: Option<(PathBuf, GameConfig)>,
    pub game_config_dirty: bool,
    pub game_config_error: Option<String>,
}

impl SceneSlot {
    /// Build a slot for `play` from an already-loaded scenario. Game slots load
    /// the sidecar runtime/config; Simulation slots carry no game runtime.
    pub fn from_scenario(
        play: ScenePlayMode,
        scenario: Scenario,
        save_path: Option<PathBuf>,
    ) -> Self {
        let baseline = scenario.clone();
        let sim = scenario.build().unwrap_or_else(|_| {
            Scenario::default()
                .build()
                .expect("empty default scenario builds")
        });
        let (game_runtime, game_config) = if play.is_game() {
            (
                load_game_runtime(save_path.as_deref(), &scenario),
                load_game_config(save_path.as_deref()),
            )
        } else {
            (GameRuntime::Missing { sidecar: None }, None)
        };
        Self {
            scenario,
            save_path,
            baseline,
            sim,
            transport: Transport::new(true),
            edits: EditLog::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            selected: None,
            step_history: StepHistory::default(),
            game_runtime,
            game_config,
            game_config_dirty: false,
            game_config_error: None,
        }
    }

    /// Load the sub-mode's default scene and wrap it in a slot.
    pub fn fresh(play: ScenePlayMode) -> Self {
        let (scenario, save_path) = load_initial_scene(play, None);
        Self::from_scenario(play, scenario, save_path)
    }
}

/// Stashed slots for the sub-mode that is not currently active.
#[derive(Clone, Default)]
pub struct SceneShelf {
    simulation: Option<SceneSlot>,
    game: Option<SceneSlot>,
}

impl SceneShelf {
    pub fn stash(&mut self, play: ScenePlayMode, slot: SceneSlot) {
        match play {
            ScenePlayMode::Simulation => self.simulation = Some(slot),
            ScenePlayMode::Game => self.game = Some(slot),
        }
    }

    /// Take the stashed slot for `play`, or load that sub-mode's default scene.
    pub fn take_or_fresh(&mut self, play: ScenePlayMode) -> SceneSlot {
        let slot = match play {
            ScenePlayMode::Simulation => self.simulation.take(),
            ScenePlayMode::Game => self.game.take(),
        };
        slot.unwrap_or_else(|| SceneSlot::fresh(play))
    }

    #[allow(dead_code)]
    pub fn is_stashed(&self, play: ScenePlayMode) -> bool {
        match play {
            ScenePlayMode::Simulation => self.simulation.is_some(),
            ScenePlayMode::Game => self.game.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scenes_differ_per_submode_and_game_sidecar_loads() {
        assert_eq!(
            default_scenario_path(ScenePlayMode::Simulation),
            "scenarios/assets_playground.toml"
        );
        assert_eq!(
            default_scenario_path(ScenePlayMode::Game),
            "scenarios/game_demo.toml"
        );
        let sim = SceneSlot::fresh(ScenePlayMode::Simulation);
        assert!(
            sim.save_path
                .as_deref()
                .is_some_and(|p| p.ends_with("scenarios/assets_playground.toml"))
        );
        assert_eq!(sim.scenario.entities.len(), 41, "assets_playground entities");
        assert_eq!(sim.scenario.kinds.len(), 41, "assets_playground kinds");
        assert!(sim.scenario.kinds.contains_key("crate"));
        assert!(sim.scenario.kinds.contains_key("wall_tall"));
        assert!(!sim.scenario.kinds.contains_key("bouncy"));
        assert!(!sim.scenario.kinds.contains_key("player"));
        assert!(matches!(sim.game_runtime, GameRuntime::Missing { sidecar: None }));
        assert!(sim.game_config.is_none());
        assert_eq!(
            format!("{:016x}", sim.scenario.build().unwrap().state_hash()),
            "6725f436f394183b"
        );

        let game = SceneSlot::fresh(ScenePlayMode::Game);
        assert!(
            game.save_path
                .as_deref()
                .is_some_and(|p| p.ends_with("scenarios/game_demo.toml"))
        );
        assert!(game.scenario.kinds.contains_key("player"));
        assert!(game.game_runtime.is_loaded());
        assert!(game.game_config.is_some());
        // Different scenes: physics demo kinds differ from the game demo kinds.
        assert!(game.scenario.kinds.contains_key("player"));
        assert!(!sim.scenario.kinds.contains_key("player"));
        assert_ne!(
            sim.scenario.kinds.keys().collect::<Vec<_>>(),
            game.scenario.kinds.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn explicit_path_loads_that_scene_in_current_submode() {
        let dir = std::env::temp_dir().join(format!("engine_app_scene_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("custom.toml");
        let mut custom = Scenario::default();
        custom.seed = 777;
        custom.save(&path).unwrap();
        let (scenario, save_path) =
            load_initial_scene(ScenePlayMode::Game, Some(path.to_str().unwrap()));
        assert_eq!(scenario.seed, 777);
        assert_eq!(save_path.as_deref(), Some(path.as_path()));
        // Explicit scenario in Game without sidecar -> "no game config".
        let slot = SceneSlot::from_scenario(ScenePlayMode::Game, scenario, save_path);
        assert!(matches!(slot.game_runtime, GameRuntime::Missing { .. }));
        assert_eq!(slot.game_runtime.label(), "no game config");
        assert!(slot.game_config.is_none());
        // Nonexistent explicit path falls back to embedded default, keeps path.
        let missing = dir.join("missing.toml");
        let (scenario, save_path) =
            load_initial_scene(ScenePlayMode::Simulation, Some(missing.to_str().unwrap()));
        assert!(scenario.kinds.contains_key("crate"), "fallback assets_playground");
        assert_eq!(scenario.entities.len(), 41);
        assert_eq!(save_path.as_deref(), Some(missing.as_path()));
        // physics_demo stays loadable via an explicit Simulation path.
        let (physics, physics_path) =
            load_initial_scene(ScenePlayMode::Simulation, Some("scenarios/physics_demo.toml"));
        assert!(physics.kinds.contains_key("bouncy"));
        assert_eq!(
            physics.entities.len()
                + physics
                    .spawn_rules
                    .iter()
                    .map(|r| r.count as usize)
                    .sum::<usize>(),
            21
        );
        assert!(
            physics_path
                .as_deref()
                .is_some_and(|p| p.ends_with("scenarios/physics_demo.toml")),
            "physics_demo path: {physics_path:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_preserves_each_submodes_scene_and_unsaved_edits() {
        let mut shelf = SceneShelf::default();
        let mut sim = SceneSlot::fresh(ScenePlayMode::Simulation);
        sim.scenario.seed = 999;
        sim.edits.record(crate::editor::EntityEdit::Setting {
            name: "seed".to_owned(),
        });
        shelf.stash(ScenePlayMode::Simulation, sim);
        assert!(shelf.is_stashed(ScenePlayMode::Simulation));
        assert!(!shelf.is_stashed(ScenePlayMode::Game));

        // Entering Game for the first time loads the default game scene.
        let game = shelf.take_or_fresh(ScenePlayMode::Game);
        assert!(game.scenario.kinds.contains_key("player"));
        assert!(
            game.save_path
                .as_deref()
                .is_some_and(|p| p.ends_with("scenarios/game_demo.toml"))
        );
        assert!(game.game_runtime.is_loaded());
        let mut game = game;
        game.scenario.seed = 123;
        shelf.stash(ScenePlayMode::Game, game);

        // Back to Simulation: previous scene + unsaved edit are restored.
        let sim_back = shelf.take_or_fresh(ScenePlayMode::Simulation);
        assert_eq!(sim_back.scenario.seed, 999);
        assert!(sim_back.edits.edits().len() == 1);
        assert!(matches!(
            sim_back.game_runtime,
            GameRuntime::Missing { sidecar: None }
        ));
        shelf.stash(ScenePlayMode::Simulation, sim_back);

        // Back to Game: its own edited scene is restored, not re-defaulted.
        let game_back = shelf.take_or_fresh(ScenePlayMode::Game);
        assert_eq!(game_back.scenario.seed, 123);
        assert!(game_back.game_runtime.is_loaded());
    }
}
