//! Launch helpers for the separate game play window.
//!
//! In the Scene Editor's Game sub-mode `▶ Run` spawns the same binary with
//! `--play <scenario.toml>`. If the editor has unsaved edits (scenario edits or
//! GAME config edits) the scenario + `.game.toml` sidecar are written to a temp
//! pair under `/tmp/opencode` so the current edits are played; otherwise the
//! saved scenario path is passed directly (its sidecar is derived next to it).

use std::path::{Path, PathBuf};
use std::process::Command;

use engine_core::Scenario;
use engine_game::GameConfig;

use crate::game_mode::{game_sidecar_path, ScenePlayMode};

pub const PLAY_TEMP_DIR: &str = "/tmp/opencode";

/// Linux reports a running binary whose on-disk file was replaced (e.g. by
/// the auto-build watcher) as `".../demo (deleted)"`; strip that suffix.
pub fn normalize_exe_path(raw: &Path) -> PathBuf {
    let text = raw.to_string_lossy();
    match text.strip_suffix(" (deleted)") {
        Some(stripped) => PathBuf::from(stripped),
        None => raw.to_path_buf(),
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Resolve a usable executable for the play window: if `raw` ends in
/// `" (deleted)"` and the stripped (freshly rebuilt) path exists and is
/// executable, use it; else use `raw` if it still exists; else a clear error.
pub fn resolve_play_exe(raw: &Path) -> Result<PathBuf, String> {
    let stripped = normalize_exe_path(raw);
    if stripped != raw && is_executable_file(&stripped) {
        return Ok(stripped);
    }
    if is_executable_file(raw) {
        return Ok(raw.to_path_buf());
    }
    Err(format!(
        "play executable not usable: {} (rebuilt path {} not found or not executable)",
        raw.display(),
        stripped.display()
    ))
}

/// `current_exe()` resolved through [`resolve_play_exe`] (handles a binary
/// replaced by a rebuild while the editor is still running).
pub fn resolve_current_play_exe() -> Result<PathBuf, String> {
    let raw = std::env::current_exe()
        .map_err(|err| format!("cannot resolve current executable: {err}"))?;
    resolve_play_exe(&raw)
}

/// Temp scenario path used when playing unsaved edits.
pub fn play_temp_scene_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("play_scene_{pid}.toml"))
}

/// Command-line arguments (after the exe) for the play window process.
pub fn play_window_args(scenario_path: &Path) -> Vec<String> {
    vec!["--play".to_owned(), scenario_path.display().to_string()]
}

/// Build the command that launches the clean play window for `scenario_path`.
pub fn play_command(exe: &Path, scenario_path: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(play_window_args(scenario_path));
    cmd
}

/// Top-bar transport labels in Game sub-mode: only `▶ Run` (launches the
/// separate play window); no Pause/Stop/Step/Reset inline controls.
pub const GAME_TOP_BAR_LABELS: [&str; 1] = ["▶ Run"];

/// Pure list of top-bar transport labels for each sub-mode/transport state.
pub fn top_bar_transport_labels(play: ScenePlayMode, running: bool) -> Vec<&'static str> {
    match play {
        ScenePlayMode::Game => GAME_TOP_BAR_LABELS.to_vec(),
        ScenePlayMode::Simulation => {
            if running {
                vec!["⏸ Pause", "■ Stop", "Reset"]
            } else {
                vec!["▶ Run", "■ Stop", "Step", "Reset"]
            }
        }
    }
}

/// What `▶ Run` does in each Scene Editor sub-mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunAction {
    /// Simulation keeps the in-editor transport (Run/Pause/Stop/Step/Reset).
    RunInline,
    /// Game launches a separate play window process.
    LaunchPlayWindow,
}

pub fn editor_run_action(play: ScenePlayMode) -> RunAction {
    match play {
        ScenePlayMode::Simulation => RunAction::RunInline,
        ScenePlayMode::Game => RunAction::LaunchPlayWindow,
    }
}

/// Resolve the scenario path handed to the play window. Clean saved scenes use
/// their saved path; unsaved scenario or game-config edits (or no saved path)
/// are written as a temp scenario + sidecar pair under `temp_dir`.
pub fn resolve_play_scenario(
    scenario: &Scenario,
    save_path: Option<&Path>,
    game_config: Option<&GameConfig>,
    dirty: bool,
    temp_dir: &Path,
) -> Result<PathBuf, String> {
    if !dirty {
        if let Some(path) = save_path {
            // Absolute path so the spawned play window works regardless of its
            // working directory; sidecar is derived from the same path.
            let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            return Ok(abs);
        }
    }
    std::fs::create_dir_all(temp_dir)
        .map_err(|err| format!("cannot create {}: {err}", temp_dir.display()))?;
    let scenario_path = play_temp_scene_path(temp_dir, std::process::id());
    let toml = scenario
        .to_toml_string()
        .map_err(|err| format!("scenario serialize failed: {err}"))?;
    std::fs::write(&scenario_path, toml)
        .map_err(|err| format!("cannot write {}: {err}", scenario_path.display()))?;
    let sidecar = game_sidecar_path(&scenario_path);
    match game_config {
        Some(config) => {
            let text = config
                .to_toml_string()
                .map_err(|err| format!("game config serialize failed: {err}"))?;
            std::fs::write(&sidecar, text)
                .map_err(|err| format!("cannot write {}: {err}", sidecar.display()))?;
        }
        None => {
            // Do not let a stale sidecar from an earlier launch leak in.
            let _ = std::fs::remove_file(&sidecar);
        }
    }
    Ok(scenario_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "engine_app_play_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn play_window_args_and_command_match_flag_and_scene() {
        let path = Path::new("/tmp/opencode/scene.toml");
        assert_eq!(
            play_window_args(path),
            vec!["--play".to_owned(), "/tmp/opencode/scene.toml".to_owned()]
        );
        let cmd = play_command(Path::new("/opt/demo"), path);
        assert_eq!(cmd.get_program(), "/opt/demo");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["--play", "/tmp/opencode/scene.toml"]);
    }

    #[test]
    fn run_action_launches_play_window_only_in_game_submode() {
        assert_eq!(editor_run_action(ScenePlayMode::Simulation), RunAction::RunInline);
        assert_eq!(
            editor_run_action(ScenePlayMode::Game),
            RunAction::LaunchPlayWindow
        );
    }

    #[test]
    fn game_top_bar_transport_is_run_only() {
        for running in [false, true] {
            let labels = top_bar_transport_labels(ScenePlayMode::Game, running);
            assert_eq!(labels, vec!["▶ Run"]);
            assert!(!labels
                .iter()
                .any(|l| l.contains("Stop") || l.contains("Pause") || l.contains("Step") || l.contains("Reset")));
        }
        // Simulation keeps the full inline transport.
        assert_eq!(
            top_bar_transport_labels(ScenePlayMode::Simulation, false),
            vec!["▶ Run", "■ Stop", "Step", "Reset"]
        );
        assert_eq!(
            top_bar_transport_labels(ScenePlayMode::Simulation, true),
            vec!["⏸ Pause", "■ Stop", "Reset"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn play_command_real_spawn_delivers_play_args_and_child_runs_then_kills() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("spawn");
        let script = dir.join("fake_demo.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.out\"\nsleep 2\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        let scenario = dir.join("scene.toml");
        let mut cmd = play_command(&script, &scenario);
        let mut child = cmd.spawn().expect("spawn fake play window");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            child.try_wait().unwrap().is_none(),
            "play child should still be running"
        );
        let _ = child.kill();
        let status = child.wait().unwrap();
        assert!(!status.success());
        let out = std::fs::read_to_string(format!("{}.out", script.display())).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines, vec!["--play", scenario.to_str().unwrap()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_scene_uses_saved_path_and_dirty_scene_writes_temp_pair() {
        let dir = temp_dir("pair");
        let saved = dir.join("saved.toml");
        let mut scenario = Scenario::default();
        scenario.seed = 11;
        scenario.save(&saved).unwrap();
        let config = GameConfig::from_toml_str(
            "[controls]\nmove_impulse = 1.5\njump_impulse = 2.5\nmove_plane = \"xz\"\n[objective]\ntype = \"reach_zone\"\ncenter = [0.0, 0.0, 0.0]\nradius = 0.5\nmax_steps = 90\n",
        )
        .unwrap();
        let play_dir = dir.join("temp");
        // Clean: saved path is passed through directly.
        let p = resolve_play_scenario(&scenario, Some(&saved), Some(&config), false, &play_dir)
            .unwrap();
        assert_eq!(p, saved);
        assert!(!play_dir.exists());
        // Dirty: temp scenario + sidecar pair written with current edits.
        scenario.seed = 4242;
        let p = resolve_play_scenario(&scenario, Some(&saved), Some(&config), true, &play_dir)
            .unwrap();
        assert_eq!(p, play_temp_scene_path(&play_dir, std::process::id()));
        let loaded = Scenario::load(&p).unwrap();
        assert_eq!(loaded.seed, 4242);
        let sidecar = game_sidecar_path(&p);
        assert!(sidecar.is_file());
        let loaded_cfg = GameConfig::load(&sidecar).unwrap();
        assert_eq!(loaded_cfg.controls.move_impulse, 1.5);
        assert_eq!(loaded_cfg.objective.unwrap().max_steps, 90);
        // No saved path forces temp even when "clean".
        let p2 = resolve_play_scenario(&scenario, None, None, false, &play_dir).unwrap();
        assert!(p2.starts_with(&play_dir));
        // No config removes a stale sidecar next to the temp scene.
        assert!(!game_sidecar_path(&p2).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn exe_path_strips_deleted_and_resolves_existing() {
        let dir = temp_dir("exe");
        let real = dir.join("demo");
        std::fs::write(&real, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = std::fs::metadata(&real).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o755);
        }
        std::fs::set_permissions(&real, perms).unwrap();
        // Normal existing path is kept unchanged.
        assert_eq!(resolve_play_exe(&real).unwrap(), real);
        // Deleted-suffix path resolves to the rebuilt on-disk binary.
        let deleted = PathBuf::from(format!("{} (deleted)", real.display()));
        assert_eq!(normalize_exe_path(&deleted), real);
        assert_eq!(resolve_play_exe(&deleted).unwrap(), real);
        // Missing binary -> clear error mentioning the path.
        let gone = dir.join("gone (deleted)");
        let err = resolve_play_exe(&gone).unwrap_err();
        assert!(err.contains("not usable") && err.contains("gone"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_uses_stripped_exe_with_dirty_temp_pair_and_kills() {
        let dir = temp_dir("deletedspawn");
        let real = dir.join("demo");
        std::fs::write(&real, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nsleep 2\n").unwrap();
        let mut perms = std::fs::metadata(&real).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o755);
        }
        std::fs::set_permissions(&real, perms).unwrap();
        let raw_deleted = PathBuf::from(format!("{} (deleted)", real.display()));
        let exe = resolve_play_exe(&raw_deleted).unwrap();
        // Dirty editor edits -> temp scenario + sidecar pair.
        let mut scenario = Scenario::default();
        scenario.seed = 123;
        let cfg = GameConfig::from_toml_str("[controls]\nmove_impulse = 2.0\n").unwrap();
        let play_dir = dir.join("temp");
        let play_scene = resolve_play_scenario(&scenario, None, Some(&cfg), true, &play_dir).unwrap();
        assert!(play_scene.starts_with(&play_dir));
        assert!(game_sidecar_path(&play_scene).is_file());
        let mut cmd = play_command(&exe, &play_scene);
        let mut child = cmd.spawn().expect("spawn via stripped exe");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none());
        let _ = child.kill();
        let _ = child.wait();
        let args = std::fs::read_to_string(format!("{}.args", real.display())).unwrap();
        let lines: Vec<&str> = args.lines().collect();
        assert_eq!(lines[0], "--play");
        assert_eq!(lines[1], play_scene.to_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

}
