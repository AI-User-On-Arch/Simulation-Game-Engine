//! Headless batch runner.
//!
//! Scenario subcommands:
//!   headless schema                         print the scenario TOML schema
//!   headless check <scenario.toml>          validate a scenario (non-zero exit if invalid)
//!   headless run <scenario.toml> [--steps N]  build + step a scenario, print state hash
//!
//! Legacy env runner: `headless [--seed N] [--steps N] ...` (see USAGE).

use std::process::ExitCode;
use std::time::Instant;

use engine_core::DeterministicRng;
use engine_env::{Action, EngineEnv, EnvConfig};

mod assets_cmd;
mod data_cmd;
mod play_cmd;
mod scenario_set;

struct Args {
    seed: u64,
    steps: u64,
    particles: u32,
    episode_steps: Option<u64>,
    max_steps_per_action: u32,
    policy: String,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            seed: 42,
            steps: 1_000,
            particles: 256,
            episode_steps: None,
            max_steps_per_action: 8,
            policy: "none".to_string(),
        }
    }
}

const USAGE: &str = "\
usage: headless schema
       headless check <scenario.toml> [--json]
       headless run <scenario.toml> [--steps N] [--seed N] [--set path=value]... [--no-asserts]
       headless record <scenario.toml> --out <dir> [--steps N] [--sample K] [--seed N] [--source kind] [--tag k=v]...
                       [--notes text] [--run-id id] [--action-script <file.jsonl>] [--no-asserts]
                       [--set path=value]...
       headless runs <dir> [--experiment <id>] [--source k] [--type game|simulation]
                    [--tag k=v]... [--scenario s] [--seed N]
                    [--game-status won|lost|running] [--objective-only] [--min-ticks N] [--max-ticks N] [--json]
       headless runs show <dir> <run_id> [--samples N] [--json]
       headless runs <dir> --run <run_id> [--samples N] [--json]
       headless experiments <store_dir>
       headless dataset create <dir> --name n --kind k
                    (--from-run id... | --from-experiment id | --from-source kind
                     | --from-type game|simulation | --from-tag k=v...
                     | --from-scenario substr | --from-seed N | --from-game-status won|lost|running
                     [--objective-only] [--min-ticks N] [--max-ticks N])...
                    [--tag k=v]... [--notes t]
       headless dataset add-run <dir> --name n [--run id]... [--split s] [--start N --end M]
                    [--from-source kind] [--from-type game|simulation] [--from-tag k=v]...
                    [--from-scenario substr] [--from-seed N]
                    [--from-game-status won|lost|running] [--objective-only] [--min-ticks N] [--max-ticks N]
       headless dataset export <dir> --name n [--version N] [--split train|val|test] [--run id]
                    [--source kind] [--type game|simulation] [--tag k=v]... [--scenario substr] [--seed N]
                    [--game-status won|lost|running] [--objective-only] [--min-ticks N] [--max-ticks N]
                    [--start-step N] [--end-step M] --out <file.jsonl|.csv>
       headless dataset show <dir> --name n [--version N] [--json]
       headless dataset diff <dir> --name n --from v1 --to v2 [--json]
       headless dataset list|remove-run|split|slice|set ... (details: dataset --help)
       headless stats <dir> --all
       headless stats <dir> (--run <run_id> | --dataset <name> [--version N] | --experiment <id>)
                    [--timeseries]
       headless sweep <experiment.toml> --out <store_dir> [--json]
       headless assets <repo_or_assets_dir> [--verify] [--json] [--scenario <path>]...
       headless verify <store> --run <id> [--replay [--action-script <file>] [--scenario <file>]]
       headless verify <store> --dataset <name> [--version N]
       headless verify <store> --all [--json]
       headless analysis export <store> --name <dataset> [--version N] [--deterministic] [--json]
       headless analysis list <store> [--name <dataset>] [--json]
                             (export writes only analysis/<name>/v<N>/manifest.json reference)
       headless play <scenario.toml> [--game <sidecar>] [--steps N] [--seed N] [--out <dir>] [--inputs <file>]
                    [--sample K] [--source kind] [--tag k=v]... [--notes text] [--require-win] [--no-asserts]
                    [--set path=value]...
       headless [--seed N] [--steps N] [--particles N] [--episode-steps N]
                [--max-steps-per-action N] [--policy POLICY]

POLICY (action per env step):
  none          advance 1 fixed sim step (default)
  hold          advance 0 fixed sim steps (pause)
  pulse         alternate 1 and max-steps-per-action
  cycle         advance step % (max + 1)
  seeded        deterministic pseudo-random advance in 0..=max, seeded from --seed
  list:a,b,c    repeat the given advance counts cyclically

--set path=value (run|record|play, repeatable): override scenario fields in memory before
validation/build (seed, fixed_dt, half_extent, gravity, damping, restitution, friction,
substeps; kinds.<kind>[.params].<param>[.default|min|max|unit|type]; entities.<i>.<field>).
Applied in order before --seed. Invalid path/value exits 1.

--episode-steps defaults to --steps. Prints one compact JSON summary line.";

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = Args::default();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < raw.len() {
        let flag = raw[i].as_str();
        if flag == "--help" || flag == "-h" {
            return Ok(None);
        }
        let value = raw
            .get(i + 1)
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let parse_u64 = |s: &str| s.parse::<u64>().map_err(|e| format!("{flag}: {e}"));
        match flag {
            "--seed" => args.seed = parse_u64(value)?,
            "--steps" => args.steps = parse_u64(value)?,
            "--particles" => args.particles = parse_u64(value)? as u32,
            "--episode-steps" => args.episode_steps = Some(parse_u64(value)?),
            "--max-steps-per-action" => args.max_steps_per_action = parse_u64(value)? as u32,
            "--policy" => args.policy = value.clone(),
            _ => return Err(format!("unknown argument: {flag}")),
        }
        i += 2;
    }
    Ok(Some(args))
}

enum Policy {
    Fixed(Action),
    Pulse { max: u32 },
    Cycle { max: u32 },
    Seeded { rng: DeterministicRng, max: u32 },
    List { values: Vec<u32> },
}

impl Policy {
    fn parse(name: &str, seed: u64, max: u32) -> Result<Self, String> {
        match name {
            "none" | "step" => Ok(Policy::Fixed(Action::STEP)),
            "hold" => Ok(Policy::Fixed(Action::HOLD)),
            "pulse" => Ok(Policy::Pulse { max }),
            "cycle" => Ok(Policy::Cycle { max }),
            "seeded" => Ok(Policy::Seeded {
                rng: DeterministicRng::new(seed ^ 0xA5A5_5A5A_0000_0001),
                max,
            }),
            other if other.starts_with("list:") => {
                let values = other["list:".len()..]
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| {
                        s.trim()
                            .parse::<u32>()
                            .map_err(|e| format!("bad list value '{s}': {e}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if values.is_empty() {
                    return Err("policy list is empty".to_string());
                }
                Ok(Policy::List { values })
            }
            other => Err(format!("unknown policy: {other}")),
        }
    }

    fn action(&mut self, step_index: u64) -> Action {
        match self {
            Policy::Fixed(a) => *a,
            Policy::Pulse { max } => {
                if step_index % 2 == 0 {
                    Action::STEP
                } else {
                    Action::new(*max)
                }
            }
            Policy::Cycle { max } => {
                Action::new((step_index % (*max as u64 + 1)) as u32)
            }
            Policy::Seeded { rng, max } => {
                Action::new((rng.next_u64() % (*max as u64 + 1)) as u32)
            }
            Policy::List { values } => {
                Action::new(values[(step_index as usize) % values.len()])
            }
        }
    }
}

fn run(args: Args) -> Result<String, String> {
    let mut policy = Policy::parse(&args.policy, args.seed, args.max_steps_per_action)?;
    let config = EnvConfig {
        seed: args.seed,
        particle_count: args.particles,
        fixed_dt: 1.0 / 60.0,
        episode_steps: args.episode_steps.unwrap_or(args.steps.max(1)),
        max_steps_per_action: args.max_steps_per_action,
    };

    let started = Instant::now();
    let mut env = EngineEnv::new(config);
    for i in 0..args.steps {
        let action = policy.action(i);
        env.step(action);
    }
    let final_hash = env.state_hash();
    let checksum = env.observation_checksum();
    let wall_ms = started.elapsed().as_secs_f64() * 1_000.0;

    let json = format!(
        concat!(
            "{{\"seed\":{},\"steps\":{},\"particle_count\":{},\"policy\":\"{}\",",
            "\"episode_steps\":{},\"episode_step\":{},\"done\":{},\"sim_tick\":{},",
            "\"final_state_hash\":\"{:016x}\",\"final_state_hash_u64\":{},",
            "\"observation_checksum\":\"{:016x}\",\"observation_checksum_u64\":{},",
            "\"obs_dim\":{},\"wall_ms\":{:.3}}}"
        ),
        args.seed,
        args.steps,
        env.config().particle_count,
        args.policy,
        env.config().episode_steps,
        env.episode_step(),
        env.is_done(),
        env.sim().tick(),
        final_hash,
        final_hash,
        checksum,
        checksum,
        env.observation_dim(),
        wall_ms,
    );
    Ok(json)
}

fn scenario_cmd(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("schema") => {
            print!("{}", engine_core::scenario::schema());
            ExitCode::SUCCESS
        }
        Some("check") => {
            let Some(path) = args.get(1) else {
                eprintln!("error: check requires <scenario.toml>");
                return ExitCode::from(2);
            };
            if path.starts_with("--") {
                eprintln!("error: check requires <scenario.toml> before flags (got {path})");
                return ExitCode::from(2);
            }
            let mut json_out = false;
            for extra in &args[2..] {
                match extra.as_str() {
                    "--json" => json_out = true,
                    other => {
                        eprintln!("error: unknown check argument: {other}");
                        return ExitCode::from(2);
                    }
                }
            }
            match engine_core::Scenario::load(path) {
                Err(err) => {
                    if json_out {
                        let payload = serde_json::json!({
                            "ok": false,
                            "path": path,
                            "entity_count": serde_json::Value::Null,
                            "issues": [{"path": path, "message": err.to_string()}],
                        });
                        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                    } else {
                        println!("INVALID {path}: {err}");
                    }
                    ExitCode::from(1)
                }
                Ok(scenario) => {
                    let total: u64 = scenario.entities.len() as u64
                        + scenario.spawn_rules.iter().map(|r| r.count as u64).sum::<u64>();
                    let issues = scenario.validate();
                    if issues.is_empty() {
                        if json_out {
                            let payload = serde_json::json!({
                                "ok": true,
                                "path": path,
                                "entity_count": total,
                                "issues": [],
                            });
                            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                        } else {
                            println!("OK {path}: {total} entities");
                        }
                        ExitCode::SUCCESS
                    } else {
                        if json_out {
                            let list: Vec<serde_json::Value> = issues
                                .iter()
                                .map(|i| serde_json::json!({"path": i.path, "message": i.message}))
                                .collect();
                            let payload = serde_json::json!({
                                "ok": false,
                                "path": path,
                                "entity_count": total,
                                "issues": list,
                            });
                            println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                        } else {
                            println!("INVALID {path}: {} issue(s)", issues.len());
                            for issue in &issues {
                                println!("  - {issue}");
                            }
                        }
                        ExitCode::from(1)
                    }
                }
            }
        }
        Some("run") => {
            let Some(path) = args.get(1) else {
                eprintln!("error: run requires <scenario.toml>");
                return ExitCode::from(2);
            };
            let mut steps: u64 = 60;
            let mut no_asserts = false;
            let mut seed_override: Option<u64> = None;
            let mut set_specs: Vec<String> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--steps" => {
                        let Some(v) = args.get(i + 1).and_then(|v| v.parse::<u64>().ok()) else {
                            eprintln!("error: --steps requires a non-negative integer");
                            return ExitCode::from(2);
                        };
                        steps = v;
                        i += 2;
                    }
                    "--seed" => {
                        let Some(v) = args.get(i + 1).and_then(|v| v.parse::<u64>().ok()) else {
                            eprintln!("error: --seed requires a non-negative integer");
                            return ExitCode::from(2);
                        };
                        seed_override = Some(v);
                        i += 2;
                    }
                    "--no-asserts" => {
                        no_asserts = true;
                        i += 1;
                    }
                    "--set" => {
                        let Some(v) = args.get(i + 1) else {
                            eprintln!("error: --set requires <path>=<value>");
                            return ExitCode::from(2);
                        };
                        set_specs.push(v.clone());
                        i += 2;
                    }
                    other => {
                        eprintln!("error: unknown run argument: {other}");
                        return ExitCode::from(2);
                    }
                }
            }
            let mut scenario = match engine_core::Scenario::load(path) {
                Ok(s) => s,
                Err(err) => {
                    println!("INVALID {path}: {err}");
                    return ExitCode::from(1);
                }
            };
            if let Err(err) = scenario_set::apply_set_specs(&mut scenario, &set_specs) {
                println!("INVALID {path}: {err}");
                return ExitCode::from(1);
            }
            if let Some(seed) = seed_override {
                scenario.seed = seed;
            }
            let issues = scenario.validate();
            if !issues.is_empty() {
                println!("INVALID {path}: {} issue(s)", issues.len());
                for issue in &issues {
                    println!("  - {issue}");
                }
                return ExitCode::from(1);
            }
            let started = Instant::now();
            let mut sim = match scenario.build() {
                Ok(sim) => sim,
                Err(err) => {
                    println!("INVALID {path}: {err}");
                    return ExitCode::from(1);
                }
            };
            let initial_hash = sim.state_hash();
            sim.step_n(steps.min(u32::MAX as u64) as u32);
            let hash = sim.state_hash();
            let wall_ms = started.elapsed().as_secs_f64() * 1_000.0;

            // Evaluate declarative [[asserts]] (if any) after stepping. Assertions are
            // checked at their own declared `step` on a fresh deterministic build of the
            // scenario (engine-core semantics): steps beyond --steps are stepped to and
            // reported via final_tick / steps_run, not treated as "not reached".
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
            println!(
                "{{\"scenario\":\"{}\",\"seed\":{},\"steps\":{},\"entities\":{},\"sim_tick\":{},\"initial_state_hash\":\"{:016x}\",\"final_state_hash\":\"{:016x}\",\"final_state_hash_u64\":{},\"asserts_checked\":{},\"asserts_failed\":{},\"asserts_passed\":{},\"asserts_skipped\":{},\"wall_ms\":{:.3}}}",
                path.escape_default(),
                scenario.seed,
                steps,
                sim.view().len(),
                sim.tick(),
                initial_hash,
                hash,
                hash,
                checked,
                failed,
                passed,
                skipped,
                wall_ms,
            );
            match eval {
                None => ExitCode::SUCCESS,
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
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
            }
        }
        _ => ExitCode::from(2),
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        raw.first().map(String::as_str),
        Some("schema" | "check" | "run")
    ) {
        return scenario_cmd(&raw);
    }
    if matches!(
        raw.first().map(String::as_str),
        Some("record" | "experiments" | "runs" | "dataset" | "stats" | "sweep" | "verify" | "analysis")
    ) && matches!(raw.get(1).map(String::as_str), Some("-h" | "--help"))
    {
        println!("{}", data_cmd::DATA_USAGE);
        return ExitCode::SUCCESS;
    }
    if matches!(
        raw.first().map(String::as_str),
        Some("record" | "experiments" | "runs" | "dataset" | "stats" | "sweep" | "verify" | "analysis")
    ) {
        return data_cmd::data_cmd(&raw);
    }
    if raw.first().map(String::as_str) == Some("assets") {
        if matches!(raw.get(1).map(String::as_str), Some("-h" | "--help")) {
            println!("{}", assets_cmd::USAGE);
            return ExitCode::SUCCESS;
        }
        return assets_cmd::assets_cmd(&raw[1..]);
    }
    if raw.first().map(String::as_str) == Some("play") {
        if matches!(raw.get(1).map(String::as_str), Some("-h" | "--help")) {
            println!("{}", play_cmd::PLAY_USAGE);
            return ExitCode::SUCCESS;
        }
        return play_cmd::play_cmd(&raw);
    }
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
