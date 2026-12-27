//! Run with `cargo run -p demo` (optionally pass a scenario TOML path,
//! `--2d`, `--select <entity-id>`, `--paused`, `--fullscreen` (viewport-only
//! Scene Editor; F11/Esc toggles), `--game` (start Scene Editor in Game
//! sub-mode with the game default `scenarios/game_demo.toml` + sidecar; an
//! explicit path loads that scene in the current sub-mode), `--play <scene.toml>`
//! (clean game play window: viewport + HUD, WASD/Space play, R restart, Esc
//! closes), `--data` to open
//! the Data workspace, `--data-dir <path>` for the runs/datasets root, `--perf`
//! to log a rolling performance summary to stderr every ~2 s, or
//! `--smoke-save` for a headless scenario save round-trip check).
//! Data mode only organizes already-collected runs/datasets; collection is
//! done outside the GUI (`headless record` / `engine-data`).

use std::path::PathBuf;

use engine_core::Scenario;

const USAGE: &str = "usage: demo [scenario.toml] [--game] [--play <scenario.toml>] [--controls] [--2d] [--paused] [--select <id>] [--data] [--data-dir <path>] [--perf]";
use engine_render::ViewMode;

#[derive(Default)]
struct Cli {
    startup: engine_app::StartupOptions,
    scenario_path: Option<String>,
    play_path: Option<String>,
    data_dir_explicit: Option<PathBuf>,
    smoke_save: bool,
    controls_open: bool,
    /// Hidden/internal real-window playtest replay file (`--auto-inputs`).
    auto_inputs: Option<String>,
    /// Hidden/internal live key-command FIFO for the play window (`--input-fifo`).
    input_fifo: Option<String>,
    help: bool,
}

fn parse_cli(args: impl IntoIterator<Item = String>) -> Cli {
    let mut cli = Cli::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--2d" => cli.startup.start_mode = ViewMode::View2D,
            "--paused" => cli.startup.paused = true,
            "--data" => cli.startup.start_data = true,
            "--fullscreen" => cli.startup.start_fullscreen = true,
            "--game" => cli.startup.start_game = true,
            "--play" => {
                if let Some(value) = args.next() {
                    cli.play_path = Some(value);
                }
            }
            "--auto-inputs" => {
                if let Some(value) = args.next() {
                    cli.auto_inputs = Some(value);
                }
            }
            "--input-fifo" => {
                if let Some(value) = args.next() {
                    cli.input_fifo = Some(value);
                }
            }
            "--perf" => cli.startup.perf_log = true,
            "--smoke-save" => cli.smoke_save = true,
            "--controls" => cli.controls_open = true,
            "--help" | "-h" => cli.help = true,
            "--data-dir" => {
                if let Some(value) = args.next() {
                    cli.data_dir_explicit = Some(PathBuf::from(value));
                }
            }
            "--select" => {
                cli.startup.select = args.next().and_then(|v| v.parse::<u32>().ok());
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--select=") {
                    cli.startup.select = value.parse::<u32>().ok();
                } else if let Some(value) = arg.strip_prefix("--data-dir=") {
                    cli.data_dir_explicit = Some(PathBuf::from(value));
                } else if let Some(value) = arg.strip_prefix("--play=") {
                    cli.play_path = Some(value.to_owned());
                } else if let Some(value) = arg.strip_prefix("--auto-inputs=") {
                    cli.auto_inputs = Some(value.to_owned());
                } else if let Some(value) = arg.strip_prefix("--input-fifo=") {
                    cli.input_fifo = Some(value.to_owned());
                } else {
                    cli.scenario_path = Some(arg);
                }
            }
        }
    }
    cli
}

fn main() -> eframe::Result {
    let Cli {
        mut startup,
        scenario_path,
        play_path,
        data_dir_explicit,
        smoke_save,
        controls_open,
        auto_inputs,
        input_fifo,
        help,
    } = parse_cli(std::env::args().skip(1));
    if help {
        println!("{USAGE}");
        return Ok(());
    }
    startup.data_dir =
        engine_app::resolve_data_dir(data_dir_explicit, std::path::Path::new("."));
    if let Some(path) = play_path {
        let (scenario, save_path) =
            engine_app::load_initial_scene(engine_app::ScenePlayMode::Game, Some(&path));
        let script = match auto_inputs {
            Some(file) => match engine_app::AutoInputScript::load(std::path::Path::new(&file)) {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("auto-inputs error: {e}");
                    std::process::exit(2);
                }
            },
            None => None,
        };
        return engine_app::run_play_window_with_inputs(
            scenario,
            save_path,
            controls_open,
            script,
            input_fifo.map(PathBuf::from),
        );
    }
    let play = engine_app::resolve_open_play(scenario_path.as_deref(), startup.start_game);
    // SimulationApp derives its sub-mode from start_game; mirror the resolved
    // play mode so explicit sidecar-backed scenarios open in Game.
    startup.start_game = play == engine_app::ScenePlayMode::Game;
    let (mut scenario, save_path) =
        engine_app::load_initial_scene(play, scenario_path.as_deref());
    let path = save_path.unwrap_or_else(|| PathBuf::from(engine_app::default_scenario_path(play)));
    if smoke_save {
        // Headless load -> edit -> save -> reload -> build check (same code path as editor ops).
        let before_len = scenario.entities.len() + scenario.spawn_rules.iter().map(|r| r.count as usize).sum::<usize>();
        let idx = scenario
            .add_entity("particle", [0.0, 0.0, 0.0])
            .expect("add explicit entity");
        scenario
            .move_entity(idx, [0.15, 0.2, -0.1])
            .expect("move explicit entity");
        scenario
            .set_entity_param(idx, "size", 0.07)
            .expect("set entity param");
        let before_hash = scenario.build().expect("build before save").state_hash();
        scenario.save(&path).expect("save scenario");
        let reloaded = Scenario::load(&path).expect("reload scenario");
        let after_hash = reloaded.build().expect("build after reload").state_hash();
        println!(
            "smoke-save: {} -> {} entities, hash {:016x} -> {:016x} (match={})",
            before_len,
            reloaded.entities.len() + reloaded.spawn_rules.iter().map(|r| r.count as usize).sum::<usize>(),
            before_hash,
            after_hash,
            before_hash == after_hash
        );
        if before_hash != after_hash {
            std::process::exit(1);
        }
        return Ok(());
    }
    engine_app::run_scenario(scenario, Some(PathBuf::from(path)), startup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        parse_cli(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn input_fifo_flag_parses_separate_and_inline_and_stays_hidden() {
        let cli = parse(&["--play", "scenarios/game_demo.toml", "--input-fifo", "/tmp/opencode/play.fifo"]);
        assert_eq!(cli.input_fifo.as_deref(), Some("/tmp/opencode/play.fifo"));
        let cli = parse(&["--play=scenarios/game_demo.toml", "--input-fifo=/tmp/opencode/p.fifo"]);
        assert_eq!(cli.input_fifo.as_deref(), Some("/tmp/opencode/p.fifo"));
        let cli = parse(&["--play", "scenarios/game_demo.toml"]);
        assert!(cli.input_fifo.is_none());
        assert!(!USAGE.contains("input-fifo"));
    }

    #[test]
    fn auto_inputs_flag_parses_separate_and_inline_and_stays_hidden() {
        let cli = parse(&["--play", "scenarios/game_demo.toml", "--auto-inputs", "/tmp/opencode/in.jsonl"]);
        assert_eq!(cli.auto_inputs.as_deref(), Some("/tmp/opencode/in.jsonl"));
        assert_eq!(cli.play_path.as_deref(), Some("scenarios/game_demo.toml"));
        let cli = parse(&["--play=scenarios/game_demo.toml", "--auto-inputs=/tmp/opencode/a b.jsonl"]);
        assert_eq!(cli.auto_inputs.as_deref(), Some("/tmp/opencode/a b.jsonl"));
        let cli = parse(&["--play", "scenarios/game_demo.toml"]);
        assert!(cli.auto_inputs.is_none());
        // Hidden internal flag: not shown in the public usage line.
        assert!(!USAGE.contains("auto-inputs"));
    }

    #[test]
    fn play_flag_parses_separate_and_inline_forms() {
        let cli = parse(&["--play", "scenarios/game_demo.toml"]);
        assert_eq!(cli.play_path.as_deref(), Some("scenarios/game_demo.toml"));
        assert!(cli.scenario_path.is_none());
        assert!(!cli.startup.start_game);

        let cli = parse(&["--play=scenarios/game_demo.toml"]);
        assert_eq!(cli.play_path.as_deref(), Some("scenarios/game_demo.toml"));
        assert!(cli.scenario_path.is_none());

        // Path with spaces survives as one argument.
        let cli = parse(&["--play", "/tmp/opencode/my scene.toml"]);
        assert_eq!(cli.play_path.as_deref(), Some("/tmp/opencode/my scene.toml"));
    }

    #[test]
    fn game_flag_keeps_explicit_scenario_and_other_flags_parse() {
        let cli = parse(&["--game"]);
        assert!(cli.startup.start_game);
        assert!(cli.scenario_path.is_none());
        assert!(cli.play_path.is_none());

        let cli = parse(&["--game", "scenarios/custom.toml", "--paused"]);
        assert!(cli.startup.start_game);
        assert!(cli.startup.paused);
        assert_eq!(cli.scenario_path.as_deref(), Some("scenarios/custom.toml"));

        let cli = parse(&["scenarios/demo.toml", "--2d", "--select", "3"]);
        assert_eq!(cli.scenario_path.as_deref(), Some("scenarios/demo.toml"));
        assert_eq!(cli.startup.select, Some(3));
        assert_eq!(cli.startup.start_mode, ViewMode::View2D);
    }
}
