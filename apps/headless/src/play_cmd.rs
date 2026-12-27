//! Scripted play: run a scenario with an engine-game control sidecar and a
//! JSONL input timeline, recording the derived entity actions as a normal run.
//!
//! Input timeline format (JSONL, blank/`#` lines ignored):
//! ```json
//! {"step": 0, "right": true}
//! {"step": 10, "right": false, "jump": true}
//! ```
//! Semantics: at fixed step `s` the latest entry with `step <= s` is active
//! (state is held until a later entry changes it; entries at the same step keep
//! the last line in file order). No entries active => `GameInput::NONE` (no
//! actions). Actions for step `s` are applied before step `s` executes (step 0
//! before the first step) through `engine_game::GameSession` (rising-edge jump).

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use engine_core::{Scenario, Simulation};
use engine_data::{
    ActionRecord, ActionScriptEntry, DATA_FILE, EventRecord, GameRunMeta, MANIFEST_FILE, Record,
    RecorderConfig, RunSource, RunStore, fnv1a64, hex64, record_in_memory_with_actions_game,
};
use engine_game::{GameConfig, GameInput, GameSession, GameStatus};

pub const PLAY_USAGE: &str = "\
usage: headless play <scenario.toml> [--game <sidecar.game.toml>] [--steps N] [--seed N]
                     [--out <store_dir>] [--inputs <file.jsonl>] [--sample K] [--source kind]
                     [--tag k=v]... [--notes text] [--no-asserts] [--require-win]
                     [--set path=value]...

Reports the engine-game objective status: JSON fields game_status (Running/Won/Lost),
ticks, objective (bool) and a `game: ...` summary line. --require-win exits 1 unless
the game status is Won.";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {msg}\n\n{PLAY_USAGE}");
    ExitCode::from(2)
}

#[derive(Clone, Copy, Debug)]
struct InputLine {
    step: u64,
    input: GameInput,
}

/// Parse the JSONL input timeline, validating syntax and fields (line-numbered errors).
fn parse_inputs(source: &str) -> Result<Vec<InputLine>, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Raw {
        step: u64,
        #[serde(default)]
        left: bool,
        #[serde(default)]
        right: bool,
        #[serde(default)]
        forward: bool,
        #[serde(default)]
        back: bool,
        #[serde(default)]
        jump: bool,
        #[serde(default)]
        grab: bool,
        #[serde(default)]
        throw: bool,
    }
    let mut out = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let raw: Raw = serde_json::from_str(t)
            .map_err(|e| format!("inputs line {}: {e}", i + 1))?;
        out.push(InputLine {
            step: raw.step,
            input: GameInput::new(raw.left, raw.right, raw.forward, raw.back, raw.jump)
                .with_grab_throw(raw.grab, raw.throw),
        });
    }
    Ok(out)
}

fn default_sidecar(scenario_path: &str) -> String {
    match scenario_path.strip_suffix(".toml") {
        Some(stem) => format!("{stem}.game.toml"),
        None => format!("{scenario_path}.game.toml"),
    }
}

pub fn play_cmd(args: &[String]) -> ExitCode {
    let flags: Vec<String> = args[1..].to_vec();
    let allowed = [
        "--game", "--steps", "--seed", "--out", "--inputs", "--sample", "--source",
        "--tag", "--notes", "--no-asserts", "--require-win", "--set",
    ];
    let is_bool_flag = |a: &str| a == "--no-asserts" || a == "--require-win";
    let mut i = 0;
    while i < flags.len() {
        let a = flags[i].as_str();
        if a.starts_with("--") {
            if !allowed.contains(&a) {
                return fail(format!("unknown play argument: {a}"));
            }
            i += if is_bool_flag(a) { 1 } else { 2 };
        } else {
            i += 1;
        }
    }
    let mut positional: Vec<String> = Vec::new();
    let mut j = 0;
    while j < flags.len() {
        let a = flags[j].as_str();
        if a.starts_with("--") {
            j += if is_bool_flag(a) { 1 } else { 2 };
        } else {
            positional.push(flags[j].clone());
            j += 1;
        }
    }
    let Some(scenario_path) = positional.first() else {
        return fail("play requires <scenario.toml>");
    };
    if positional.len() > 1 {
        return fail(format!("unexpected argument: {}", positional[1]));
    }
    let parse_one = |key: &str| -> Result<Option<String>, String> {
        let mut found = None;
        let mut k = 0;
        while k < flags.len() {
            if flags[k] == key {
                let v = flags.get(k + 1).ok_or_else(|| format!("missing value for {key}"))?;
                found = Some(v.clone());
                k += 2;
            } else {
                k += 1;
            }
        }
        Ok(found)
    };
    let game_arg = match parse_one("--game") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let out_dir = match parse_one("--out") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let inputs_path = match parse_one("--inputs") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let steps: u64 = match parse_one("--steps") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) => n,
            Err(_) => return fail(format!("--steps: invalid integer '{v}'")),
        },
        Ok(None) => 60,
        Err(e) => return fail(e),
    };
    let sample: u32 = match parse_one("--sample") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) if n >= 1 => n,
            _ => return fail(format!("--sample: invalid K '{v}' (expected integer >= 1)")),
        },
        Ok(None) => 1,
        Err(e) => return fail(e),
    };
    let source = match parse_one("--source") {
        Ok(Some(v)) => match RunSource::parse(&v) {
            Some(s) => s,
            None => {
                return fail(format!(
                    "--source: unknown kind '{v}' (experiment|sweep|policy|human_demo|manual|other)"
                ));
            }
        },
        Ok(None) => RunSource::Policy,
        Err(e) => return fail(e),
    };
    // Repeatable --tag k=v (malformed tags are a bad flag value => exit 2).
    let mut tags: Vec<String> = Vec::new();
    let mut k = 0;
    while k < flags.len() {
        if flags[k] == "--tag" {
            let v = flags
                .get(k + 1)
                .ok_or_else(|| "missing value for --tag".to_string());
            let v = match v {
                Ok(v) => v.clone(),
                Err(e) => return fail(e),
            };
            match v.split_once('=') {
                Some((key, _)) if !key.is_empty() => tags.push(v),
                _ => return fail(format!("--tag: expected key=value, got '{v}'")),
            }
            k += 2;
        } else {
            k += 1;
        }
    }
    let notes = match parse_one("--notes") {
        Ok(v) => v.unwrap_or_default(),
        Err(e) => return fail(e),
    };
    let set_specs = match crate::scenario_set::option_values(&flags, "--set") {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let seed_override: Option<u64> = match parse_one("--seed") {
        Ok(Some(v)) => match v.parse() {
            Ok(n) => Some(n),
            Err(_) => return fail(format!("--seed: invalid integer '{v}'")),
        },
        Ok(None) => None,
        Err(e) => return fail(e),
    };
    let no_asserts = flags.iter().any(|f| f == "--no-asserts");
    let require_win = flags.iter().any(|f| f == "--require-win");

    // Resolve game config: explicit --game, else default sidecar next to the scenario.
    let game_path = match game_arg {
        Some(p) => p,
        None => {
            let p = default_sidecar(scenario_path);
            if !Path::new(&p).is_file() {
                println!(
                    "PLAY FAILED: game config not found: {p} (pass --game <sidecar.game.toml>)"
                );
                return ExitCode::from(1);
            }
            p
        }
    };

    let mut scenario = match Scenario::load(scenario_path) {
        Ok(s) => s,
        Err(err) => {
            println!("PLAY FAILED: scenario {scenario_path}: {err}");
            return ExitCode::from(1);
        }
    };
    if let Err(err) = crate::scenario_set::apply_set_specs(&mut scenario, &set_specs) {
        println!("PLAY FAILED: {err}");
        return ExitCode::from(1);
    }
    if let Some(seed) = seed_override {
        scenario.seed = seed;
    }
    let issues = scenario.validate();
    if !issues.is_empty() {
        println!("PLAY FAILED: scenario {scenario_path}: {} issue(s)", issues.len());
        for issue in &issues {
            println!("  - {issue}");
        }
        return ExitCode::from(1);
    }
    let game_config = match GameConfig::load(&game_path) {
        Ok(c) => c,
        Err(err) => {
            println!("PLAY FAILED: game config {game_path}: {err}");
            return ExitCode::from(1);
        }
    };
    let has_objective = game_config.objective.is_some();

    // Input timeline (optional; no inputs => GameInput::NONE every step).
    let mut entries: Vec<InputLine> = Vec::new();
    if let Some(path) = &inputs_path {
        let source = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                println!("PLAY FAILED: cannot read inputs {path}: {e}");
                return ExitCode::from(1);
            }
        };
        match parse_inputs(&source) {
            Ok(v) => entries = v,
            Err(e) => {
                println!("PLAY FAILED: {path}: {e}");
                return ExitCode::from(1);
            }
        }
    }
    let input_count = entries.len();
    entries.sort_by_key(|e| e.step); // stable: same-step entries keep file order

    // Drive the live GameSession::advance path (same as the app) and capture
    // records directly from that simulation so stateful carry/throw effects are
    // included in data.jsonl and hashes. Input timeline entry <= step-1 applies
    // before fixed step `step` (step 0 record is the pre-step snapshot).
    let mut play_sim: Simulation = match scenario.build() {
        Ok(s) => s,
        Err(err) => {
            println!("PLAY FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    let mut play_session = match GameSession::new(game_config.clone(), &scenario) {
        Ok(s) => s,
        Err(err) => {
            println!("PLAY FAILED: game config {game_path}: {err}");
            return ExitCode::from(1);
        }
    };
    let sample_every = sample.max(1);
    let initial_hash = hex64(play_sim.state_hash());
    let entity_count = play_sim.view().len();
    let mut records: Vec<Record> = Vec::new();
    let mut script: Vec<ActionScriptEntry> = Vec::new();
    let mut pending_events: Vec<EventRecord> = Vec::new();
    let mut pending_dropped: u64 = 0;
    let mut pending_actions: Vec<ActionRecord> = Vec::new();
    if 0 % sample_every as u64 == 0 {
        records.push(Record::capture_full(&play_sim, 0, Vec::new(), 0, Vec::new()));
    }
    let mut idx = 0usize;
    let mut current = GameInput::NONE;
    for fixed_step in 1..=steps {
        let input_step = fixed_step - 1;
        while idx < entries.len() && entries[idx].step <= input_step {
            current = entries[idx].input;
            idx += 1;
        }
        if play_session.status() == GameStatus::Running {
            match play_session.advance(&mut play_sim, current) {
                Ok(out) => {
                    for action in out.actions {
                        let rec = ActionRecord::from_entity_action(&action);
                        script.push(ActionScriptEntry {
                            step: fixed_step,
                            action: rec.clone(),
                        });
                        pending_actions.push(rec);
                    }
                }
                Err(err) => {
                    println!("PLAY FAILED: {err}");
                    return ExitCode::from(1);
                }
            }
        } else {
            // Objective already ended (Won/Lost): keep advancing the recorded
            // simulation for full steps/samples without any further game actions.
            play_sim.step();
        }
        for ev in play_sim.take_events() {
            pending_events.push(EventRecord::from_contact(&ev));
        }
        pending_dropped += play_sim.events_dropped() as u64;
        if fixed_step % sample_every as u64 == 0 {
            records.push(Record::capture_full(
                &play_sim,
                fixed_step,
                std::mem::take(&mut pending_events),
                std::mem::take(&mut pending_dropped),
                std::mem::take(&mut pending_actions),
            ));
        }
    }
    let final_hash = hex64(play_sim.state_hash());
    let game_status = play_session.status();
    let game_ticks = play_session.ticks();
    let game_status_str = match game_status {
        GameStatus::Running => "Running",
        GameStatus::Won => "Won",
        GameStatus::Lost => "Lost",
    };
    let game_meta = Some(GameRunMeta {
        objective: has_objective,
        status: game_status_str.to_string(),
        ticks: game_ticks,
    });
    let config = RecorderConfig {
        steps,
        sample_every,
        source,
        tags,
        notes,
        scenario_path: scenario_path.clone(),
        created_at: None,
        run_id: None,
    };
    // Use the recorder only to derive the deterministic manifest metadata
    // (run id, scenario hash, action-script hash), then replace state/data with
    // the actual live simulation records above.
    let started = Instant::now();
    let (mut manifest, _scratch_records, _scratch_data) = match record_in_memory_with_actions_game(
        &scenario,
        &config,
        &script,
        game_meta,
    ) {
        Ok(v) => v,
        Err(err) => {
            println!("PLAY FAILED: {err}");
            return ExitCode::from(1);
        }
    };
    let mut buf: Vec<u8> = Vec::new();
    for rec in &records {
        if let Err(err) = serde_json::to_writer(&mut buf, rec) {
            println!("PLAY FAILED: {err}");
            return ExitCode::from(1);
        }
        buf.push(b'\n');
    }
    let data_hash = hex64(fnv1a64(&buf));
    let data_jsonl = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) => {
            println!("PLAY FAILED: record JSON not UTF-8: {err}");
            return ExitCode::from(1);
        }
    };
    manifest.initial_state_hash = initial_hash;
    manifest.final_state_hash = final_hash;
    manifest.entity_count = entity_count;
    manifest.sample_count = records.len() as u64;
    manifest.data_hash = data_hash;
    let mut actions_by_kind: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut events_by_kind: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for rec in &records {
        for ev in &rec.events {
            *events_by_kind.entry(ev.kind.clone()).or_insert(0) += 1;
        }
        for act in &rec.actions {
            *actions_by_kind.entry(act.kind().to_string()).or_insert(0) += 1;
        }
    }
    let events_total: u64 = events_by_kind.values().sum();
    let actions_total: u64 = actions_by_kind.values().sum();
    manifest.events_total = (events_total > 0).then_some(events_total);
    manifest.events_by_kind = events_by_kind;
    manifest.actions_total = (actions_total > 0).then_some(actions_total);
    manifest.actions_by_kind = actions_by_kind;
    let run_dir = out_dir.as_ref().map(|dir| RunStore::new(dir).run_dir(&manifest.run_id));
    if let Some(dir) = &run_dir {
        if let Err(err) = std::fs::create_dir_all(dir) {
            println!("PLAY FAILED: cannot create run dir {}: {err}", dir.display());
            return ExitCode::from(1);
        }
        if let Err(err) = std::fs::write(dir.join(MANIFEST_FILE), match manifest.to_toml_string() {
            Ok(t) => t,
            Err(err) => {
                println!("PLAY FAILED: cannot serialize manifest: {err}");
                return ExitCode::from(1);
            }
        }) {
            println!("PLAY FAILED: cannot write manifest: {err}");
            return ExitCode::from(1);
        }
        if let Err(err) = std::fs::write(dir.join(DATA_FILE), data_jsonl.as_bytes()) {
            println!("PLAY FAILED: cannot write data: {err}");
            return ExitCode::from(1);
        }
    }
    let wall_ms = started.elapsed().as_secs_f64() * 1_000.0;
    let actions_applied: usize = records.iter().map(|r| r.actions.len()).sum();
    let run = engine_data::RecordedRun { manifest, records, data_jsonl, dir: run_dir.unwrap_or_default() };
    let eval = if no_asserts || scenario.asserts.is_empty() {
        None
    } else {
        Some(scenario.evaluate_asserts())
    };
    let (checked, failed, passed, skipped) = match &eval {
        None => (0usize, 0usize, true, no_asserts),
        Some(Ok(r)) => (r.checked, r.failed, r.passed, false),
        Some(Err(_)) => (scenario.asserts.len(), scenario.asserts.len(), false, false),
    };
    let m = &run.manifest;
    let summary = serde_json::json!({
        "run_id": m.run_id,
        "dir": out_dir.as_deref(),
        "scenario": scenario_path,
        "game": game_path,
        "seed": m.seed,
        "steps": m.steps,
        "sample_every": m.sample_every,
        "samples": m.sample_count,
        "entity_count": m.entity_count,
        "actions_applied": actions_applied,
        "inputs": input_count,
        "final_state_hash": m.final_state_hash,
        "data_hash": m.data_hash,
        "asserts_checked": checked,
        "asserts_failed": failed,
        "asserts_passed": passed,
        "asserts_skipped": skipped,
        "game_status": game_status_str,
        "ticks": game_ticks,
        "objective": has_objective,
        "wall_ms": (wall_ms * 1000.0).round() / 1000.0,
    });
    println!("{summary}");
    if has_objective {
        println!("game: {game_status_str} at tick {game_ticks}");
    } else {
        println!("game: no objective");
    }
    match eval {
        None => finish_play(require_win, has_objective, game_status, game_status_str, game_ticks),
        Some(Err(err)) => {
            println!("assert evaluation error: {err}");
            ExitCode::from(1)
        }
        Some(Ok(report)) => {
            for out in &report.results {
                println!(
                    "assert[{}] {} step={} {} {} expected={} actual={}",
                    out.index,
                    if out.passed { "PASS" } else { "FAIL" },
                    out.step,
                    out.target,
                    out.op.as_str(),
                    out.expected,
                    out.actual,
                );
            }
            println!(
                "asserts: {}/{} passed, {} failed (evaluated to tick {}, {} step(s) run)",
                report.checked.saturating_sub(report.failed),
                report.checked,
                report.failed,
                report.final_tick,
                report.steps_run,
            );
            if report.passed {
                finish_play(require_win, has_objective, game_status, game_status_str, game_ticks)
            } else {
                ExitCode::from(1)
            }
        }
    }
}

fn finish_play(
    require_win: bool,
    has_objective: bool,
    status: GameStatus,
    status_str: &str,
    ticks: u64,
) -> ExitCode {
    if require_win && status != GameStatus::Won {
        if has_objective {
            println!("game: --require-win failed: {status_str} at tick {ticks} (expected Won)");
        } else {
            println!("game: --require-win failed: no objective (expected Won)");
        }
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
