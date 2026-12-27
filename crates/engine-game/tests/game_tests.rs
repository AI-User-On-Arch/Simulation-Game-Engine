use std::path::PathBuf;

use engine_core::Scenario;
use engine_game::{
    ControlKeys, ControlMode, GameConfig, GameInput, GameSession, MovePlane, map_continuous_input,
    map_continuous_input_with_surface, map_game_input,
};

fn demo_scenario_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.toml")
}

fn demo_config_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios/game_demo.game.toml")
}

fn demo_scenario() -> Scenario {
    Scenario::load(demo_scenario_path()).expect("game_demo.toml loads")
}

/// Test-local sidecar with the demo controls + an objective (the real
/// scenarios/game_demo.game.toml is objective-free free-roam).
fn demo_objective_config_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/game_demo_objective.game.toml")
}

fn expect_err(r: Result<impl std::fmt::Debug, engine_game::GameError>) -> engine_game::GameError {
    match r {
        Ok(v) => panic!("expected error, got {v:?}"),
        Err(e) => e,
    }
}

#[test]
fn config_parse_defaults_sidecar_and_validation_errors() {
    // Minimal config gets documented defaults (impulses, xz plane, WASD + Space).
    let cfg = GameConfig::from_toml_str("[controls]\ntarget = 0\n").unwrap();
    assert_eq!(cfg.controls.move_impulse, 1.5);
    assert_eq!(cfg.controls.jump_impulse, 2.5);
    assert_eq!(cfg.controls.move_plane, MovePlane::Xz);
    assert_eq!(cfg.controls.control_mode, ControlMode::Continuous);
    assert_eq!(cfg.controls.keys, ControlKeys::default());
    assert_eq!(cfg.controls.keys.left, "KeyA");
    assert_eq!(cfg.controls.keys.right, "KeyD");
    assert_eq!(cfg.controls.keys.forward, "KeyW");
    assert_eq!(cfg.controls.keys.back, "KeyS");
    assert_eq!(cfg.controls.keys.jump, "Space");

    let scenario = demo_scenario();
    let sidecar = GameConfig::load(demo_config_path()).unwrap();
    sidecar.validate(&scenario).expect("sidecar validates");
    assert_eq!(sidecar.controls.kind.as_deref(), Some("player"));
    assert_eq!(sidecar.resolve_target(&scenario).unwrap(), 0);
    assert_eq!(sidecar.controls.move_impulse, 2.0);
    assert_eq!(sidecar.controls.jump_impulse, 4.7);
    assert!(sidecar.objective.is_none(), "game_demo sidecar has no objective (free roam)");
    assert_eq!(sidecar.controls.move_plane, MovePlane::Xz);

    // target selector + defaults also validate against the demo.
    let tcfg = GameConfig::from_toml_str("[controls]\ntarget = 5\n").unwrap();
    assert_eq!(tcfg.resolve_target(&scenario).unwrap(), 5);
    assert!(tcfg.validate(&scenario).is_ok());

    let cases = [
        ("[controls]\n", "controls", "target"),
        (
            "[controls]\ntarget = 0\nkind = \"player\"\n",
            "controls.kind",
            "only one",
        ),
        ("[controls]\ntarget = 999\n", "controls.target", "out of range"),
        (
            "[controls]\nkind = \"nope\"\n",
            "controls.kind",
            "unknown kind 'nope'",
        ),
        ("[controls]\ntarget = 0\nmove_impulse = 0.0\n", "controls.move_impulse", "positive"),
        ("[controls]\ntarget = 0\nmove_impulse = -1.0\n", "controls.move_impulse", "positive"),
        ("[controls]\ntarget = 0\njump_impulse = 0.0\n", "controls.jump_impulse", "positive"),
        ("[controls]\ntarget = 0\nmove_plane = \"yz\"\n", "controls.move_plane", "xz, xy"),
        ("[controls]\ntarget = 0\n[controls.keys]\nleft = \" \"\n", "controls.keys.left", "non-empty"),
        ("[controls]\ntarget = 0\n[controls.keys]\njump = \"\"\n", "controls.keys.jump", "non-empty"),
    ];
    for (toml, path, needle) in cases {
        let cfg = GameConfig::from_toml_str(toml).unwrap();
        let err = expect_err(cfg.validate(&scenario));
        assert_eq!(err.path, path, "toml:\n{toml}\nerr: {err}");
        assert!(err.message.contains(needle), "toml:\n{toml}\nerr: {err}");
    }
    // Whitespace-only key slash empty check path; unknown keys rejected at parse.
    let err = GameConfig::from_toml_str("[controls]\ntarget = 0\nbogus = 1\n").unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");
    let err = GameConfig::from_toml_str("[controls]\ntarget = 0\n[controls.keys]\nnope = \"KeyQ\"\n").unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");
    let err = GameConfig::from_toml_str("[controls]\ntarget = 0\ncontrol_mode = \"bogus\"\n").unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");
    let impulse_cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\ncontrol_mode = \"impulse\"\n",
    )
    .unwrap();
    assert_eq!(impulse_cfg.controls.control_mode, ControlMode::Impulse);
    assert!(GameConfig::from_toml_str(&impulse_cfg.to_toml_string().unwrap()).is_ok());

    // Kind exists in kinds table but no entity/spawn uses it -> field-path error.
    let sc_unused = Scenario::from_toml_str(
        "seed = 1\n[kinds.blob]\nbehavior = \"physics\"\nparams = { size = { type = \"f32\", default = 0.1, min = 0.005, max = 0.25 }, speed = { type = \"f32\", default = 0.0, min = 0.0, max = 10.0 } }\n[[entities]]\nkind = \"particle\"\nposition = [0.0, 0.0, 0.0]\n",
    )
    .unwrap();
    assert!(sc_unused.validate().is_empty(), "{:?}", sc_unused.validate());
    let cfg = GameConfig::from_toml_str("[controls]\nkind = \"blob\"\n").unwrap();
    let err = expect_err(cfg.validate(&sc_unused));
    assert_eq!(err.path, "controls.kind");
    assert!(err.message.contains("not used"), "{err}");

    // Config TOML round-trip preserves explicit keys/plane.
    let text = sidecar.to_toml_string().unwrap();
    assert!(text.contains("[controls]"), "{text}");
    assert!(text.contains("kind = \"player\""), "{text}");
    assert_eq!(GameConfig::from_toml_str(&text).unwrap(), sidecar);
}

#[test]
fn input_mapping_covers_each_key_diagonal_plane_and_jump() {
    let controls = GameConfig::from_toml_str("[controls]\ntarget = 0\n")
        .unwrap()
        .controls;
    let t = 0u32;
    let actions = |input| map_game_input(&controls, t, input);

    let one = |input| {
        let a = actions(input);
        assert_eq!(a.len(), 1, "{a:?}");
        match a[0] {
            engine_core::EntityAction::Impulse { entity, delta } => {
                assert_eq!(entity, 0);
                delta
            }
            other => panic!("expected impulse, got {other:?}"),
        }
    };
    assert_eq!(one(GameInput::new(false, true, false, false, false)), [1.5, 0.0, 0.0]);
    assert_eq!(one(GameInput::new(true, false, false, false, false)), [-1.5, 0.0, 0.0]);
    assert_eq!(one(GameInput::new(false, false, true, false, false)), [0.0, 0.0, 1.5]);
    assert_eq!(one(GameInput::new(false, false, false, true, false)), [0.0, 0.0, -1.5]);
    assert_eq!(one(GameInput::new(false, false, false, false, true)), [0.0, 2.5, 0.0]);

    // Diagonals normalized to unit length before scaling by move_impulse.
    let diag = one(GameInput::new(false, true, true, false, false));
    let expected = 1.5 / 2.0_f32.sqrt();
    assert!((diag[0] - expected).abs() < 1.0e-5, "{diag:?}");
    assert_eq!(diag[1], 0.0);
    assert!((diag[2] - expected).abs() < 1.0e-5, "{diag:?}");
    let mag = (diag[0] * diag[0] + diag[1] * diag[1] + diag[2] * diag[2]).sqrt();
    assert!((mag - 1.5).abs() < 1.0e-5, "diagonal magnitude: {mag}");

    // Opposing keys cancel -> empty; no input -> empty.
    assert!(actions(GameInput::new(true, true, false, false, false)).is_empty());
    assert!(actions(GameInput::NONE).is_empty());

    // Movement + jump produce movement first, jump second.
    let both = actions(GameInput::new(false, true, false, false, true));
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(matches!(both[0], engine_core::EntityAction::Impulse { delta, .. } if delta == [1.5, 0.0, 0.0]));
    assert!(matches!(both[1], engine_core::EntityAction::Impulse { delta, .. } if delta == [0.0, 2.5, 0.0]));

    // xy plane: forward is +Y.
    let xy = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_plane = \"xy\"\nmove_impulse = 2.0\n",
    )
    .unwrap()
    .controls;
    let fwd = map_game_input(&xy, 3, GameInput::new(false, false, true, false, false));
    assert_eq!(fwd.len(), 1);
    assert!(matches!(fwd[0], engine_core::EntityAction::Impulse { entity: 3, delta } if delta == [0.0, 2.0, 0.0]));
    let dxy = map_game_input(&xy, 3, GameInput::new(false, true, true, false, false));
    match dxy[0] {
        engine_core::EntityAction::Impulse { delta, .. } => {
            let e = 2.0 / 2.0_f32.sqrt();
            assert!((delta[0] - e).abs() < 1.0e-5 && (delta[1] - e).abs() < 1.0e-5 && delta[2] == 0.0);
        }
        _ => panic!("impulse expected"),
    }

    // Raw key names map to logical input through the bindings.
    let keys = &controls.keys;
    let input = keys.input_from_keys(["KeyD", "KeyW", "Space", "KeyQ"]);
    assert!(input.right && input.forward && input.jump);
    assert!(!input.left && !input.back);
    assert_eq!(
        keys.input_from_keys(["KeyA"]),
        GameInput::new(true, false, false, false, false)
    );
    let custom = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\n[controls.keys]\nleft = \"ArrowLeft\"\nright = \"ArrowRight\"\n",
    )
    .unwrap()
    .controls;
    assert_eq!(custom.keys.left, "ArrowLeft");
    assert_eq!(custom.keys.forward, "KeyW");
    assert!(custom.keys.input_from_keys(["ArrowLeft"]).left);
    assert!(!custom.keys.input_from_keys(["KeyA"]).left);
}

#[test]
fn session_rising_edge_jump_no_input_and_deterministic_trajectory() {
    // Demo scenario + sidecar: baseline run/hash and asserts.
    let scenario = demo_scenario();
    let report = scenario.evaluate_asserts().expect("demo asserts evaluate");
    assert!(report.passed, "game_demo asserts failed: {report:?}");
    assert_eq!(report.final_state_hash_hex(), "ecec1bdbd3331244");
    assert_eq!(scenario.build().unwrap().state_hash(), 0x2c5201b4deb745b6);

    // Session resolves kind "player" to entity 0.
    let session_for = || {
        GameSession::new(
            GameConfig::load(demo_config_path()).unwrap(),
            &demo_scenario(),
        )
        .unwrap()
    };
    let mut sim = scenario.build().unwrap();
    let mut session = session_for();
    assert_eq!(session.target(), 0);
    assert_eq!(session.controls().move_impulse, 2.0);

    // No input: no actions and state hash unchanged.
    let h0 = sim.state_hash();
    let none_actions = session.apply_input(&mut sim, GameInput::NONE).unwrap();
    assert!(none_actions.is_empty());
    assert_eq!(sim.state_hash(), h0);

    // Rising-edge grounded jump: first press applies +4.7 Y, holding does not
    // repeat, releasing re-arms, reset re-arms even if jump was held.
    for _ in 0..30 {
        sim.step();
    }
    let jump = GameInput::new(false, false, false, false, true);
    let vy0 = sim.view()[0].velocity[1];
    let acts = session.apply_input(&mut sim, jump).unwrap();
    assert_eq!(acts.len(), 1);
    assert!(matches!(
        acts[0],
        engine_core::EntityAction::Impulse { entity: 0, delta } if delta == [0.0, 4.7, 0.0]
    ));
    let v1 = sim.view()[0].velocity[1];
    assert!((v1 - (vy0 + 4.7)).abs() < 1.0e-5, "jump impulse applied directly: {v1} vs {vy0}");
    assert!(session.apply_input(&mut sim, jump).unwrap().is_empty(), "held jump must not repeat");
    assert!(session.apply_input(&mut sim, GameInput::NONE).unwrap().is_empty());
    for _ in 0..120 {
        sim.step();
    }
    let again = session.apply_input(&mut sim, jump).unwrap();
    assert_eq!(again.len(), 1, "released -> pressed after landing triggers jump again");
    for _ in 0..260 {
        sim.step();
    }
    session.reset();
    let after_reset = session.apply_input(&mut sim, jump).unwrap();
    assert_eq!(after_reset.len(), 1, "reset clears jump-held latch");

    // Deterministic input script on two independent sims/sessions.
    let script = |step: u64| -> GameInput {
        match step {
            0..=9 => GameInput::new(false, true, true, false, false), // right + forward diagonal
            10..=14 => GameInput::new(false, true, true, false, true), // diagonal + jump rising edge
            15..=24 => GameInput::new(false, false, true, false, true), // forward, jump held
            25..=29 => GameInput::new(true, false, false, true, false), // left + back
            30..=34 => GameInput::new(false, false, false, false, false),
            35..=39 => GameInput::new(false, true, false, false, true), // right + jump again
            _ => GameInput::NONE,
        }
    };
    let mut sim_a = scenario.build().unwrap();
    let mut sim_b = scenario.build().unwrap();
    let mut session_a = session_for();
    let mut session_b = session_for();
    let mut sim_idle = scenario.build().unwrap();
    let mut session_idle = session_for();
    for _ in 0..30 {
        sim_a.step();
        sim_b.step();
        sim_idle.step();
    }
    let initial = sim_a.state_hash();
    let idle_initial = sim_idle.state_hash();
    assert_eq!(initial, idle_initial);
    for step in 0..40u64 {
        let acts_a = session_a.apply_input(&mut sim_a, script(step)).unwrap();
        let acts_b = session_b.apply_input(&mut sim_b, script(step)).unwrap();
        assert_eq!(acts_a, acts_b, "actions diverged at step {step}");
        assert_eq!(
            session_idle.apply_input(&mut sim_idle, GameInput::NONE).unwrap().len(),
            0
        );
        sim_a.step();
        sim_b.step();
        sim_idle.step();
        assert_eq!(sim_a.state_hash(), sim_b.state_hash(), "hash diverged at step {step}");
    }
    let final_a = sim_a.state_hash();
    assert_ne!(final_a, initial, "inputs should change trajectory");
    assert_ne!(final_a, sim_idle.state_hash(), "input script vs idle should differ");
    assert_ne!(
        sim_a.view()[0].position,
        sim_idle.view()[0].position,
        "player position should differ with inputs"
    );
    // Releasing after movement emits one brake SetVelocity; then no input is a no-op.
    let brake = session_a.apply_input(&mut sim_a, GameInput::NONE).unwrap();
    assert_eq!(brake.len(), 1);
    assert!(matches!(brake[0], engine_core::EntityAction::SetVelocity { .. }));
    let before = sim_a.state_hash();
    assert!(session_a.apply_input(&mut sim_a, GameInput::NONE).unwrap().is_empty());
    assert_eq!(sim_a.state_hash(), before);
}

#[test]
fn objective_config_validation_and_defaults() {
    use engine_game::{NO_MAX_STEPS, ObjectiveConfig, ObjectiveKind};
    let scenario = demo_scenario();
    let demo_sidecar = GameConfig::load(demo_config_path()).unwrap();
    assert!(demo_sidecar.objective.is_none(), "real game_demo sidecar has no objective");
    let sidecar = GameConfig::load(demo_objective_config_path()).unwrap();
    let obj = sidecar.objective.as_ref().expect("fixture sidecar has objective");
    assert_eq!(obj.kind, ObjectiveKind::ReachZone);
    assert_eq!(obj.center, [9.0, -15.76, -5.0]);
    assert_eq!(obj.radius, 0.5);
    assert_eq!(obj.max_steps, NO_MAX_STEPS, "omitted max_steps means no limit");
    assert!(!obj.has_max_steps());
    assert_eq!(obj.max_steps_limit(), None);
    assert!(sidecar.validate(&scenario).is_ok());

    // Objective without max_steps: omitted from TOML, round-trips as no limit.
    let unlimited = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\n[objective]\ncenter = [0.0, -1.5, 0.0]\nradius = 0.5\n",
    )
    .unwrap();
    let uobj = unlimited.objective.as_ref().unwrap();
    assert_eq!(uobj.max_steps, NO_MAX_STEPS);
    assert!(!uobj.has_max_steps());
    assert!(uobj.validate().is_ok());
    let utext = unlimited.to_toml_string().unwrap();
    assert!(!utext.contains("max_steps"), "{utext}");
    assert_eq!(GameConfig::from_toml_str(&utext).unwrap(), unlimited);

    // `type` defaults to reach_zone; explicit max_steps values round-trip.
    let cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\n[objective]\ncenter = [0.0, -1.5, 0.0]\nradius = 0.5\nmax_steps = 10\n",
    )
    .unwrap();
    assert_eq!(cfg.objective.as_ref().unwrap().kind, ObjectiveKind::ReachZone);
    assert_eq!(cfg.objective.as_ref().unwrap().max_steps, 10);
    assert!(cfg.objective.as_ref().unwrap().has_max_steps());
    let text = cfg.to_toml_string().unwrap();
    assert!(text.contains("[objective]"), "{text}");
    assert!(text.contains("max_steps = 10"), "{text}");
    assert_eq!(GameConfig::from_toml_str(&text).unwrap(), cfg);

    // Invalid objective fields report field paths.
    let err = expect_err(
        GameConfig::from_toml_str(
            "[controls]\ntarget = 0\n[objective]\ntype = \"escape\"\ncenter = [0.0, 0.0, 0.0]\nradius = 0.5\nmax_steps = 10\n",
        )
        .unwrap()
        .validate(&scenario),
    );
    assert_eq!(err.path, "objective.type");
    assert!(err.message.contains("escape") && err.message.contains("reach_zone"), "{err}");

    assert_eq!(
        expect_err(
            ObjectiveConfig {
                kind: ObjectiveKind::ReachZone,
                center: [0.0, f32::NAN, 0.0],
                radius: 0.5,
                max_steps: 10,
            }
            .validate()
        )
        .path,
        "objective.center[1]"
    );
    for bad_radius in [0.0_f32, -1.0] {
        let err = expect_err(
            ObjectiveConfig {
                radius: bad_radius,
                ..ObjectiveConfig::default()
            }
            .validate(),
        );
        assert_eq!(err.path, "objective.radius");
        assert!(err.message.contains("positive"), "{err}");
    }
    let err = expect_err(
        ObjectiveConfig {
            max_steps: 0,
            ..ObjectiveConfig::default()
        }
        .validate(),
    );
    assert_eq!(err.path, "objective.max_steps");
    // TOML-level validation for zero radius/max_steps through GameConfig.
    let err = expect_err(
        GameConfig::from_toml_str(
            "[controls]\ntarget = 0\n[objective]\nradius = 0.0\nmax_steps = 10\n",
        )
        .unwrap()
        .validate(&scenario),
    );
    assert_eq!(err.path, "objective.radius");
    let err = expect_err(
        GameConfig::from_toml_str(
            "[controls]\ntarget = 0\n[objective]\nradius = 0.5\nmax_steps = 0\n",
        )
        .unwrap()
        .validate(&scenario),
    );
    assert_eq!(err.path, "objective.max_steps");
    // Unknown keys rejected at parse time.
    let err = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\n[objective]\nradius = 0.5\nbogus = 1\n",
    )
    .unwrap_err();
    assert!(err.to_string().contains("bogus"), "{err}");
}

#[test]
fn objective_no_limit_stays_running_and_explicit_limit_loses_and_play_wins() {
    use engine_game::{GameStatus, NO_MAX_STEPS};
    let scenario = demo_scenario();
    // Real game_demo sidecar: no objective at all -> free roam, always Running.
    let free_cfg = GameConfig::load(demo_config_path()).unwrap();
    let mut sim_free = scenario.build().unwrap();
    let mut free_ses = GameSession::new(free_cfg, &scenario).unwrap();
    assert!(free_ses.objective().is_none(), "game_demo objective is None");
    for step in 1..=300u64 {
        let out = free_ses.advance(&mut sim_free, GameInput::new(false, true, true, false, true)).unwrap();
        assert_eq!(out.status, GameStatus::Running, "free-roam status at {step}");
        assert_eq!(out.ticks, step);
    }
    assert_eq!(free_ses.status(), GameStatus::Running);

    // Test-local fixture with objective and no max_steps: no input never loses.
    let config = GameConfig::load(demo_objective_config_path()).unwrap();
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config.clone(), &scenario).unwrap();
    assert_eq!(session.status(), GameStatus::Running);
    assert_eq!(session.ticks(), 0);
    let obj = session.objective().expect("objective present").clone();
    assert_eq!(obj.max_steps, NO_MAX_STEPS);
    assert_eq!(obj.max_steps_limit(), None);
    for step in 1..=300u64 {
        let out = session.advance(&mut sim, GameInput::NONE).unwrap();
        assert!(out.actions.is_empty());
        assert_eq!(out.ticks, step);
        assert_eq!(out.status, GameStatus::Running, "no-limit status at step {step}");
    }
    assert_eq!(session.status(), GameStatus::Running);
    assert_eq!(session.ticks(), 300);

    // Explicit max_steps still loses at ticks >= max_steps.
    let capped = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\n[objective]\ncenter = [9.0, -15.76, -5.0]\nradius = 0.5\nmax_steps = 10\n",
    )
    .unwrap();
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(capped, &scenario).unwrap();
    for step in 1..=10u64 {
        let out = session.advance(&mut sim, GameInput::NONE).unwrap();
        let expected = if step == 10 { GameStatus::Lost } else { GameStatus::Running };
        assert_eq!(out.status, expected, "capped status at step {step}");
    }
    assert_eq!(session.status(), GameStatus::Lost);
    assert_eq!(session.ticks(), 10);
    let hash_lost = sim.state_hash();
    let after = session
        .advance(&mut sim, GameInput::new(false, true, false, false, false))
        .unwrap();
    assert!(after.actions.is_empty(), "no actions after game over");
    assert_eq!(after.status, GameStatus::Lost);
    assert_eq!(after.ticks, 10);
    assert_eq!(sim.state_hash(), hash_lost, "no stepping after Lost");

    // Explicit small max_steps still lets a same-tick reach win on the final tick.
    let last_tick_win = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\n[objective]\ncenter = [6.0, -15.76, -8.0]\nradius = 0.5\nmax_steps = 1\n",
    )
    .unwrap();
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(last_tick_win, &scenario).unwrap();
    let out = session.advance(&mut sim, GameInput::NONE).unwrap();
    assert_eq!(out.status, GameStatus::Won, "Won takes priority on final tick");

    // Scripted winning route (continuous input): hold right+forward along the
    // diagonal (+X,+Z) from [6, -8] to the goal zone at [9, -15.76, -5].
    let route = |_step: u64| -> GameInput {
        GameInput::new(false, true, true, false, false)
    };
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config.clone(), &scenario).unwrap();
    let mut won_at = None;
    let mut first_actions = Vec::new();
    let mut last_state = String::new();
    for step in 0..400u64 {
        let input = route(step);
        let out = session.advance(&mut sim, input).unwrap();
        if step == 0 {
            first_actions = out.actions;
        }
        if out.status == GameStatus::Won {
            won_at = Some(out.ticks);
            break;
        }
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        last_state = format!("step {} pos {:?} status {:?}", step, p.position, out.status);
        assert_eq!(out.status, GameStatus::Running, "unexpected status at {last_state}");
    }
    let won_at = won_at.unwrap_or_else(|| panic!("scripted route should reach goal; {last_state}"));
    assert_eq!(first_actions.len(), 1, "diagonal input maps to continuous movement");
    let diag = 2.0 / 2.0_f32.sqrt();
    assert!(matches!(
        first_actions[0],
        engine_core::EntityAction::SetVelocity { entity: 0, velocity }
            if (velocity[0] - diag).abs() < 1.0e-5
                && (velocity[1]).abs() < 1.0e-5
                && (velocity[2] - diag).abs() < 1.0e-5
    ));
    assert!(won_at > 1 && won_at <= 400, "won_at={won_at}");
    assert_eq!(session.status(), GameStatus::Won);
    assert_eq!(session.ticks(), won_at);
    let player = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    let dx = player.position[0] - obj.center[0];
    let dy = player.position[1] - obj.center[1];
    let dz = player.position[2] - obj.center[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    assert!(dist <= obj.radius + 1.0e-5, "player not inside zone at win: {player:?}");

    // Deterministic: replay the same script gives the same win tick/hash.
    let mut sim2 = scenario.build().unwrap();
    let mut session2 = GameSession::new(config, &scenario).unwrap();
    let mut won2 = None;
    for step in 0..400u64 {
        let out = session2.advance(&mut sim2, route(step)).unwrap();
        if out.status == GameStatus::Won {
            won2 = Some(out.ticks);
            break;
        }
    }
    assert_eq!(won2, Some(won_at));
    assert_eq!(sim2.state_hash(), sim.state_hash());
    assert_eq!(won_at, 116, "objective fixture win tick");
    assert_eq!(sim.state_hash(), 0x4454a552ac26a238, "objective fixture win-tick hash");

    // After Won: further advances are no-ops (no actions, no stepping).
    let hash_won = sim.state_hash();
    let post = session
        .advance(&mut sim, GameInput::new(false, true, false, false, true))
        .unwrap();
    assert!(post.actions.is_empty());
    assert_eq!(post.status, GameStatus::Won);
    assert_eq!(post.ticks, won_at);
    assert_eq!(sim.state_hash(), hash_won);
    // reset() clears status/ticks and re-arms inputs.
    session.reset();
    assert_eq!(session.status(), GameStatus::Running);
    assert_eq!(session.ticks(), 0);
}

#[test]
fn continuous_control_tracks_caps_normalizes_and_stops_on_release() {
    use engine_core::EntityAction;
    // Pure continuous mapping: diagonal normalized, perpendicular component kept,
    // target speed capped safely below MAX_ENTITY_SPEED.
    let controls = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 1.5\njump_impulse = 2.5\n",
    )
    .unwrap()
    .controls;
    let diag = GameInput::new(false, true, true, false, false);
    let acts = map_continuous_input(&controls, 0, [0.0, 0.0, 0.0], diag);
    assert_eq!(acts.len(), 1);
    match acts[0] {
        EntityAction::SetVelocity { entity: 0, velocity } => {
            let e = 1.5 / 2.0_f32.sqrt();
            assert!((velocity[0] - e).abs() < 1.0e-5);
            assert!((velocity[1]).abs() < 1.0e-6);
            assert!((velocity[2] - e).abs() < 1.0e-5);
        }
        other => panic!("expected SetVelocity, got {other:?}"),
    }
    // High perpendicular velocity shrinks horizontal budget so total speed <= 0.9*MAX.
    let fast_fall = map_continuous_input(&controls, 0, [0.0, 9.5, 0.0], diag);
    match fast_fall[0] {
        EntityAction::SetVelocity { velocity, .. } => {
            let speed = (velocity[0] * velocity[0]
                + velocity[1] * velocity[1]
                + velocity[2] * velocity[2])
                .sqrt();
            assert!(speed <= 9.5 + 1.0e-4, "safe speed cap: {speed}");
            assert_eq!(velocity[0].abs(), 0.0);
            assert_eq!(velocity[2].abs(), 0.0);
            assert_eq!(velocity[1], 9.5, "perpendicular velocity preserved");
        }
        _ => panic!("expected SetVelocity"),
    }
    // No direction -> no actions; jump is an upward impulse when safe.
    assert!(map_continuous_input(&controls, 0, [0.0; 3], GameInput::NONE).is_empty());
    let jump_acts = map_continuous_input(
        &controls,
        0,
        [0.0; 3],
        GameInput::new(false, false, false, false, true),
    );
    assert_eq!(jump_acts.len(), 1);
    assert!(matches!(jump_acts[0], EntityAction::Impulse { delta, .. } if delta == [0.0, 2.5, 0.0]));
    // xy plane movement keeps z and moves along +Y for forward.
    let xy = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_plane = \"xy\"\nmove_impulse = 2.0\n",
    )
    .unwrap()
    .controls;
    let xy_act = map_continuous_input(&xy, 0, [0.0, 0.0, 0.7], GameInput::new(false, false, true, false, false));
    assert!(matches!(
        xy_act[0],
        EntityAction::SetVelocity { velocity, .. } if velocity == [0.0, 2.0, 0.7]
    ));

    // Session on a floor-touching player: held keys drive capped velocity every
    // step (no errors, no runaway), release lets floor friction stop the player.
    let scenario_src = r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.15
restitution = 0.2
friction = 0.5
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.12, min = 0.05, max = 0.2 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.15, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.88, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.12 }
"#;
    let scenario = Scenario::from_toml_str(scenario_src).unwrap();
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    let cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 1.5\njump_impulse = 2.5\n",
    )
    .unwrap();
    assert_eq!(cfg.controls.control_mode, ControlMode::Continuous);
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(cfg, &scenario).unwrap();
    let mut max_horizontal = 0.0_f32;
    for step in 0..12 {
        let out = session.advance(&mut sim, diag).unwrap();
        assert_eq!(out.status, engine_game::GameStatus::Running);
        assert_eq!(out.actions.len(), 1, "step {step}");
        assert!(matches!(
            out.actions[0],
            EntityAction::SetVelocity { entity: 0, .. }
        ));
        let p = sim.view()[0];
        let h = (p.velocity[0] * p.velocity[0] + p.velocity[2] * p.velocity[2]).sqrt();
        max_horizontal = max_horizontal.max(h);
        assert!(h <= 1.5 + 1.0e-4, "horizontal speed capped: {h}");
        assert!(p.speed <= 9.0 + 1.0e-3, "total speed within limits: {p:?}");
    }
    assert!(max_horizontal > 0.2, "player actually moved under continuous input: {max_horizontal}");
    let before_release = {
        let p = sim.view()[0];
        (p.velocity[0] * p.velocity[0] + p.velocity[2] * p.velocity[2]).sqrt()
    };
    for i in 0..12 {
        let out = session.advance(&mut sim, GameInput::NONE).unwrap();
        if i == 0 {
            assert_eq!(out.actions.len(), 1, "release emits one brake SetVelocity");
            assert!(matches!(out.actions[0], EntityAction::SetVelocity { .. }));
        } else {
            assert!(out.actions.is_empty(), "no actions after braking at step {i}");
        }
    }
    let after_release = {
        let p = sim.view()[0];
        (p.velocity[0] * p.velocity[0] + p.velocity[2] * p.velocity[2]).sqrt()
    };
    assert!(
        after_release < before_release * 0.25,
        "release should stop player via floor friction: before={before_release} after={after_release}"
    );

    // Jump edge-trigger in continuous session: press once -> impulse; held ->
    // no repeat; release + press -> impulse again.
    let jump = GameInput::new(false, false, false, false, true);
    let out1 = session.apply_input(&mut sim, jump).unwrap();
    assert_eq!(out1.len(), 1);
    assert!(matches!(out1[0], EntityAction::Impulse { delta, .. } if delta == [0.0, 2.5, 0.0]));
    let out2 = session.apply_input(&mut sim, jump).unwrap();
    assert!(out2.is_empty(), "held jump must not repeat");
    let _ = session.apply_input(&mut sim, GameInput::NONE).unwrap();
    for _ in 0..120 {
        sim.step();
    }
    let out3 = session.apply_input(&mut sim, jump).unwrap();
    assert_eq!(out3.len(), 1, "jump edge works again after landing");

    // Legacy impulse mode still behaves edge-triggered.
    let imp_cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\ncontrol_mode = \"impulse\"\n",
    )
    .unwrap();
    let mut sim_i = scenario.build().unwrap();
    let mut sess_i = GameSession::new(imp_cfg, &scenario).unwrap();
    let out_a = sess_i.advance(&mut sim_i, diag).unwrap();
    assert_eq!(out_a.actions.len(), 1);
    assert!(matches!(out_a.actions[0], EntityAction::Impulse { .. }));
    let out_b = sess_i.advance(&mut sim_i, diag).unwrap();
    assert!(out_b.actions.is_empty(), "impulse mode holds do not repeat");
}

#[test]
fn continuous_jump_fires_with_wasd_taps_and_release_edges() {
    use engine_core::EntityAction;
    use engine_game::GameStatus;
    let sc = Scenario::from_toml_str(r#"
seed = 3
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.35
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.01, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.6, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 2.0\njump_impulse = 2.5\n",
    )
    .unwrap();

    // Direct mapping: jump rides with diagonal movement and is not rejected;
    // high-speed movement shrinks plane speed to reserve room for the jump.
    let controls = &cfg.controls;
    let acts = map_continuous_input(controls, 0, [0.0; 3], GameInput::new(false, true, true, false, true));
    assert_eq!(acts.len(), 2, "{acts:?}");
    assert!(matches!(acts[0], EntityAction::SetVelocity { .. }));
    assert!(matches!(acts[1], EntityAction::Impulse { delta, .. } if delta == [0.0, 2.5, 0.0]));
    let fast_cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 9.0\njump_impulse = 2.5\n",
    )
    .unwrap();
    let fast = map_continuous_input(&fast_cfg.controls, 0, [0.0; 3], GameInput::new(false, true, false, false, true));
    assert_eq!(fast.len(), 2, "jump must still fire at max move speed: {fast:?}");
    let (vx, vy) = match (&fast[0], &fast[1]) {
        (EntityAction::SetVelocity { velocity, .. }, EntityAction::Impulse { delta, .. }) => {
            (velocity[0], velocity[1] + delta[1])
        }
        other => panic!("expected SetVelocity + Impulse: {other:?}"),
    };
    assert!(vx > 0.0, "movement is preserved (scaled): {vx}");
    assert!((vx * vx + vy * vy).sqrt() <= 10.0 + 1.0e-4, "post-jump speed within cap");
    assert!((vy - 2.5).abs() < 1.0e-5, "jump vertical velocity {vy}");

    let settle = |sim: &mut engine_core::Simulation| {
        let mut s = GameSession::new(cfg.clone(), &sc).unwrap();
        for _ in 0..60 {
            s.advance(sim, GameInput::NONE).unwrap();
        }
    };
    let player = |sim: &engine_core::Simulation| sim.view().into_iter().find(|p| p.id == 0).unwrap();

    // Pattern 1: hold W, tap jump once -> SetVelocity + Impulse, player rises;
    // holding jump afterwards does not repeat; release + press fires again.
    let mut sim = sc.build().unwrap();
    settle(&mut sim);
    let rest_y = player(&sim).position[1];
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    for step in 0..80u64 {
        let input = match step {
            20 => GameInput::new(false, false, true, false, true),
            21..=40 => GameInput::new(false, false, true, false, true), // held after press
            55 => GameInput::new(false, false, true, false, true), // release occurred at 41..54
            _ => GameInput::new(false, false, true, false, false),
        };
        let out = ses.advance(&mut sim, input).unwrap();
        assert_eq!(out.status, GameStatus::Running);
        let impulses = out.actions.iter().filter(|a| matches!(a, EntityAction::Impulse { .. })).count();
        if step == 20 || step == 55 {
            assert_eq!(impulses, 1, "jump edge must fire at step {step}: {:?}", out.actions);
            assert!(out.actions.iter().any(|a| matches!(a, EntityAction::SetVelocity { .. })), "movement retained");
        } else {
            assert_eq!(impulses, 0, "no jump impulse without a fresh press at step {step}: {:?}", out.actions);
        }
        if step == 35 {
            assert!(player(&sim).position[1] > rest_y + 0.1, "player should be airborne after jump: {:?}", player(&sim));
        }
    }

    // Pattern 2: diagonal W+D + jump taps every 6 steps while moving; every
    // press fires exactly one impulse, deterministic across two runs.
    let tap_script = |step: u64| -> GameInput {
        let jump = step >= 10 && (step - 10) % 40 == 0;
        GameInput::new(false, true, true, false, jump)
    };
    let mut sim_a = sc.build().unwrap();
    let mut sim_b = sc.build().unwrap();
    settle(&mut sim_a);
    settle(&mut sim_b);
    let mut ses_a = GameSession::new(cfg.clone(), &sc).unwrap();
    let mut ses_b = GameSession::new(cfg.clone(), &sc).unwrap();
    let mut taps = 0;
    for step in 0..100u64 {
        let input = tap_script(step);
        let out_a = ses_a.advance(&mut sim_a, input).unwrap();
        let out_b = ses_b.advance(&mut sim_b, input).unwrap();
        assert_eq!(out_a.actions, out_b.actions, "deterministic actions at step {step}");
        assert_eq!(sim_a.state_hash(), sim_b.state_hash(), "deterministic hash at step {step}");
        let impulses = out_a.actions.iter().filter(|a| matches!(a, EntityAction::Impulse { .. })).count();
        if step >= 10 && (step - 10) % 40 == 0 {
            assert_eq!(impulses, 1, "tap jump must fire at step {step}");
            assert!(out_a.actions.iter().any(|a| matches!(a, EntityAction::SetVelocity { .. })));
            taps += 1;
        } else {
            assert_eq!(impulses, 0, "held/released jump must not repeat at step {step}");
        }
    }
    assert_eq!(taps, 3, "3 grounded jump taps across 100 steps");
    let moved = player(&sim_a).position;
    assert!(moved[0] > 0.3 && moved[2] > 0.3, "diagonal movement progressed: {moved:?}");
}

#[test]
fn continuous_player_slides_and_detaches_after_wall_and_bound_hits() {
    let sc = Scenario::from_toml_str(r#"
seed = 5
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.35
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.25, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 } }
[kinds.wall]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.45, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.6, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "wall"
position = [0.9, -1.55, 0.0]
params = { size = 0.45 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 2.0\njump_impulse = 2.5\n",
    )
    .unwrap();
    let right = GameInput::new(false, true, false, false, false);
    let left = GameInput::new(true, false, false, false, false);
    let forward = GameInput::new(false, false, true, false, false);
    let player = |sim: &engine_core::Simulation| sim.view().into_iter().find(|p| p.id == 0).unwrap();

    // Hit static obstacle then slide forward along it: must move tangentially.
    let mut sim = sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    for _ in 0..60 {
        ses.advance(&mut sim, GameInput::NONE).unwrap();
    }
    for _ in 0..90 {
        ses.advance(&mut sim, right).unwrap();
    }
    let hit = player(&sim);
    assert!((hit.position[0] - 0.21).abs() < 0.03, "wall contact x: {hit:?}");
    let z0 = hit.position[2];
    for _ in 0..35 {
        ses.advance(&mut sim, forward).unwrap();
    }
    let slid = player(&sim);
    assert!(slid.position[2] > z0 + 0.5, "player must slide along wall: {slid:?}");
    assert!(slid.position[0] <= 0.24, "slides at wall clearance: {slid:?}");

    // After hitting, release then press opposite: detach and move freely.
    for _ in 0..10 {
        ses.advance(&mut sim, GameInput::NONE).unwrap();
    }
    let x_before = player(&sim).position[0];
    for _ in 0..40 {
        ses.advance(&mut sim, left).unwrap();
    }
    let away = player(&sim);
    assert!(away.position[0] < x_before - 0.4, "must detach after wall hit: before={x_before} after={away:?}");
    assert!(away.speed < 10.0, "finite velocity after detach: {away:?}");

    // Hit the world boundary wall, then reverse: must leave the boundary.
    let mut sim2 = sc.build().unwrap();
    let mut ses2 = GameSession::new(cfg, &sc).unwrap();
    for _ in 0..60 {
        ses2.advance(&mut sim2, GameInput::NONE).unwrap();
    }
    for _ in 0..90 {
        ses2.advance(&mut sim2, left).unwrap();
    }
    let bound_hit = player(&sim2);
    assert!(bound_hit.position[0] <= -1.74, "world bound contact: {bound_hit:?}");
    for _ in 0..30 {
        ses2.advance(&mut sim2, right).unwrap();
    }
    let bound_away = player(&sim2);
    assert!(bound_away.position[0] > -1.5, "must detach from world boundary: {bound_away:?}");
}

#[test]
fn stairs_scenario_forward_climbs_steps_and_wins_at_tick_121() {
    use engine_game::GameStatus;
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios");
    let scenario = Scenario::load(base.join("stairs_test.toml")).unwrap();
    let config = GameConfig::load(base.join("stairs_test.game.toml")).unwrap();
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    config.validate(&scenario).unwrap();
    let forward = GameInput::new(false, false, true, false, false);
    let run = || {
        let mut sim = scenario.build().unwrap();
        let mut session = GameSession::new(config.clone(), &scenario).unwrap();
        let mut max_y = f32::NEG_INFINITY;
        let mut won_at = None;
        for _ in 0..300u64 {
            let out = session.advance(&mut sim, forward).unwrap();
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            max_y = max_y.max(p.position[1]);
            if out.status == GameStatus::Won {
                won_at = Some(out.ticks);
                break;
            }
            assert_eq!(out.status, GameStatus::Running);
        }
        (won_at, max_y, sim.state_hash(), session.status())
    };
    let (won_at, max_y, hash, status) = run();
    assert_eq!(won_at, Some(121), "continuous forward climb should win at tick 121");
    assert_eq!(hash, 0x6c5beecd13a9572e, "stairs forward win hash");
    assert_eq!(status, GameStatus::Won);
    assert!(max_y > -3.1, "player should reach near stair top (rise ~1.2): max_y={max_y}");
    // Deterministic replay.
    let (won_at2, max_y2, hash2, status2) = run();
    assert_eq!(won_at2, won_at);
    assert_eq!(max_y2, max_y);
    assert_eq!(hash2, hash);
    assert_eq!(status2, GameStatus::Won);
}

#[test]
fn jump_requires_ground_has_height_and_release_stops_without_air_jumps() {
    use engine_core::EntityAction;
    use engine_game::GameStatus;
    let sc = Scenario::from_toml_str(r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 2.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.2
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.01, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.7, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 2.0\njump_impulse = 4.7\n",
    )
    .unwrap();
    let fwd = GameInput::new(false, false, true, false, false);
    let jump = GameInput::new(false, false, false, false, true);
    let player = |sim: &engine_core::Simulation| sim.view()[0];
    let settle = |sim: &mut engine_core::Simulation| {
        for _ in 0..60 { sim.step(); }
    };

    // Stop-on-release: moving forward then release stops horizontal motion within one step.
    let mut sim = sc.build().unwrap();
    settle(&mut sim);
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    for _ in 0..20 { ses.advance(&mut sim, fwd).unwrap(); }
    let moving = player(&sim);
    let h_before = (moving.velocity[0] * moving.velocity[0] + moving.velocity[2] * moving.velocity[2]).sqrt();
    assert!(h_before > 1.0, "moving before release: {moving:?}");
    let out = ses.advance(&mut sim, GameInput::NONE).unwrap();
    assert_eq!(out.actions.len(), 1, "one brake action on release: {:?}", out.actions);
    let stopped = player(&sim);
    let h_after = (stopped.velocity[0] * stopped.velocity[0] + stopped.velocity[2] * stopped.velocity[2]).sqrt();
    assert!(h_after <= 1.0e-4, "release stops horizontal in 1 step: {stopped:?}");
    let drift = ((stopped.position[0] - moving.position[0]).powi(2)
        + (stopped.position[2] - moving.position[2]).powi(2)).sqrt();
    assert!(drift < 0.02, "stop distance small: {drift}");
    let out2 = ses.advance(&mut sim, GameInput::NONE).unwrap();
    assert!(out2.actions.is_empty(), "stopped player emits no more actions");

    // Grounded jump height: impulse 4.7 -> apex ~1.0-1.25 m, lands back near rest.
    let mut sim = sc.build().unwrap();
    settle(&mut sim);
    let rest_y = player(&sim).position[1];
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    let out = ses.advance(&mut sim, jump).unwrap();
    assert!(out.actions.iter().any(|a| matches!(a, EntityAction::Impulse { delta, .. } if *delta == [0.0, 4.7, 0.0])));
    let mut max_y = rest_y;
    let mut impulses = 1;
    for _ in 0..110 {
        let o = ses.advance(&mut sim, jump).unwrap(); // held: must not repeat, even after landing
        impulses += o.actions.iter().filter(|a| matches!(a, EntityAction::Impulse { .. })).count();
        max_y = max_y.max(player(&sim).position[1]);
    }
    let apex = max_y - rest_y;
    assert!((0.95..=1.30).contains(&apex), "jump apex ~4.7^2/2g: {apex}");
    assert_eq!(impulses, 1, "held jump must not repeat on landing");
    let landed = player(&sim);
    assert!((landed.position[1] - rest_y).abs() < 0.03, "landed near rest: {landed:?}");

    // Air press is rejected (no air jump); release+press while grounded works.
    let mut sim = sc.build().unwrap();
    settle(&mut sim);
    let rest_y = player(&sim).position[1];
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    let out = ses.advance(&mut sim, jump).unwrap();
    assert!(out.actions.iter().any(|a| matches!(a, EntityAction::Impulse { .. })));
    // At step 10 airborne: release then press again.
    let mut air_impulses = 0;
    for step in 1..=80u64 {
        let input = if step == 10 { jump } else { GameInput::NONE };
        let o = ses.advance(&mut sim, input).unwrap();
        air_impulses += o.actions.iter().filter(|a| matches!(a, EntityAction::Impulse { .. })).count();
        if step == 12 {
            assert!(player(&sim).position[1] > rest_y + 0.3, "should be airborne at step 12");
        }
    }
    assert_eq!(air_impulses, 0, "air jump press must be rejected");
    assert!((player(&sim).position[1] - rest_y).abs() < 0.03, "landed after air press");
    let grounded = ses.advance(&mut sim, jump).unwrap();
    assert!(grounded.actions.iter().any(|a| matches!(a, EntityAction::Impulse { .. })), "grounded jump after landing works");

    // Rapid multi-jump taps while moving: only grounded taps fire; deterministic.
    let run = || {
        let mut sim = sc.build().unwrap();
        settle(&mut sim);
        let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
        let mut impulses_at = Vec::new();
        let rest_y = player(&sim).position[1];
        let mut ses_hash = Vec::new();
        for step in 0..140u64 {
            let tap = step % 4 == 0;
            let input = GameInput::new(false, false, true, false, tap);
            let o = ses.advance(&mut sim, input).unwrap();
            if o.actions.iter().any(|a| matches!(a, EntityAction::Impulse { .. })) {
                impulses_at.push(step);
                assert!(player(&sim).position[1] <= rest_y + 0.25, "jump fired only grounded at step {step}");
            }
            if step % 10 == 0 { ses_hash.push(sim.state_hash()); }
        }
        (impulses_at, sim.state_hash(), ses_hash)
    };
    let (impulses_at, h1, hashes1) = run();
    let (impulses_at2, h2, hashes2) = run();
    assert_eq!(impulses_at, impulses_at2);
    assert_eq!(h1, h2);
    assert_eq!(hashes1, hashes2);
    assert!(impulses_at.len() >= 2 && impulses_at.len() <= 3, "rapid taps only grounded: {impulses_at:?}");
    assert_eq!(impulses_at[0], 0);

    // Landing with no input has no horizontal drift (brake clears air residual).
    let mut sim = sc.build().unwrap();
    settle(&mut sim);
    let mut ses = GameSession::new(cfg, &sc).unwrap();
    ses.advance(&mut sim, jump).unwrap();
    for _ in 0..10 { ses.advance(&mut sim, fwd).unwrap(); }
    for _ in 0..80 { ses.advance(&mut sim, GameInput::NONE).unwrap(); }
    let p = player(&sim);
    let h = (p.velocity[0] * p.velocity[0] + p.velocity[2] * p.velocity[2]).sqrt();
    assert!(h <= 1.0e-4, "no horizontal residual after release/landing: {p:?}");
    assert_eq!(ses.status(), GameStatus::Running);
}

#[test]
fn grab_carry_place_throw_edges_snapshot_and_config_defaults() {
    use engine_core::EntityAction;
    // Config defaults: grab_key KeyE, throw_key "5", carry/throw params.
    let c = GameConfig::from_toml_str("[controls]\ntarget = 0\n").unwrap().controls;
    assert_eq!(c.grab_key, "KeyE");
    assert_eq!(c.throw_key, "5");
    assert_eq!(c.carry_reach, 0.9);
    assert_eq!(c.carry_offset, 0.55);
    assert_eq!(c.carry_height, 0.5);
    assert_eq!(c.throw_speed, 6.0);
    assert_eq!(c.throw_up, 1.5);
    assert!(c.input_from_keys(["KeyE"]).grab);
    for key in ["5", "Key5", "Digit5"] {
        assert!(c.input_from_keys([key]).throw, "throw key alias {key}");
    }
    assert!(!c.input_from_keys(["KeyF"]).throw);

    let sc = Scenario::from_toml_str(r#"
seed = 23
fixed_dt = 0.016666667
half_extent = 5.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[kinds.wall]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -4.7, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "crate"
position = [0.0, -4.7, 0.8]
params = { size = 0.3 }
[[entities]]
kind = "crate"
position = [2.5, -4.7, 0.0]
params = { size = 0.3 }
[[entities]]
kind = "crate"
position = [2.5, -4.1, 0.0]
params = { size = 0.3 }
[[entities]]
kind = "wall"
position = [-0.5, -4.7, 0.4]
params = { size = 0.3 }
"#).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let cfg = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\njump_impulse = 4.7\n",
    )
    .unwrap();
    let grab = GameInput::NONE.with_grab_throw(true, false);
    let throw = GameInput::NONE.with_grab_throw(false, true);
    let none = GameInput::NONE;
    let ent = |sim: &engine_core::Simulation, id: u32| sim.view().into_iter().find(|p| p.id == id).unwrap();

    let mut sim = sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    for _ in 0..40 { ses.advance(&mut sim, none).unwrap(); }
    assert_eq!(ses.carried_entity(), None);
    assert_eq!(ses.facing(), [0.0, 1.0]);
    // Out-of-reach? Crate1 at .8 (center distance ~.8) is in reach; static wall ignored.
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1), "picks nearest movable crate (wall ignored)");
    assert_eq!(sim.carried_entity(), Some(1));
    let p = ent(&sim, 0);
    let c = ent(&sim, 1);
    assert!((c.position[2] - (p.position[2] + 0.55)).abs() < 1e-4);
    assert!((c.position[1] - (p.position[1] + 0.5)).abs() < 1e-4);
    assert!(c.speed < 1e-4, "carried box velocity zeroed");
    // Holding grab does not place/re-grab; empty-hand throw is ignored.
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1), "held grab edge fires once");
    // Grab edge while carrying places at anchor with zero velocity; settles on floor.
    ses.advance(&mut sim, none).unwrap();
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), None, "grab edge while carrying places");
    let anchor_z = ent(&sim, 1).position[2];
    for _ in 0..90 { ses.advance(&mut sim, none).unwrap(); }
    let placed = ent(&sim, 1);
    assert!((placed.position[1] - (-4.7)).abs() < 0.02, "placed box settles flush on floor: {placed:?}");
    assert!((placed.position[2] - anchor_z).abs() < 0.05, "place keeps anchor lateral position");
    // Pickup again, carry follows facing/movement and jump.
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1));
    let right = GameInput::new(false, true, false, false, false);
    for _ in 0..12 { ses.advance(&mut sim, right).unwrap(); }
    let p = ent(&sim, 0);
    let c = ent(&sim, 1);
    assert_eq!(ses.facing(), [1.0, 0.0]);
    assert!((c.position[0] - (p.position[0] + 0.55)).abs() < 1e-3, "carry follows facing +X");
    assert!((c.position[2] - p.position[2]).abs() < 1e-3);
    assert!((c.position[1] - (p.position[1] + 0.5)).abs() < 1e-3);
    let p_before_jump = p.position[1];
    let jump_right = GameInput::new(false, true, false, false, true);
    ses.advance(&mut sim, jump_right).unwrap();
    for _ in 0..8 { ses.advance(&mut sim, right).unwrap(); }
    let pj = ent(&sim, 0);
    let cj = ent(&sim, 1);
    assert!(pj.position[1] > p_before_jump + 0.3, "player jumped");
    assert!((cj.position[1] - (pj.position[1] + 0.5)).abs() < 1e-3, "carried box follows jump");
    // Snapshot while carrying: core snapshot restores carried relation and replay matches.
    let snap = sim.capture_state();
    for _ in 0..5 { ses.advance(&mut sim, right).unwrap(); }
    sim.restore_state(&snap);
    assert_eq!(sim.carried_entity(), Some(1));
    // Throw edge: fresh deterministic carry sequence for throw and target collision.
    let mut sim = sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &sc).unwrap();
    for _ in 0..40 { ses.advance(&mut sim, none).unwrap(); }
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1));
    for _ in 0..12 { ses.advance(&mut sim, right).unwrap(); }
    let pv = ent(&sim, 0).velocity;
    let pre_throw_c = ent(&sim, 1).position;
    let out = ses.advance(&mut sim, throw).unwrap();
    assert_eq!(ses.carried_entity(), None, "throw releases carried box");
    assert_eq!(sim.carried_entity(), None);
    let thrown = ent(&sim, 1);
    let expected = [pv[0] + 6.0, pv[1] + 1.5, pv[2] + 0.0];
    let sp = (thrown.velocity[0] * thrown.velocity[0]
        + thrown.velocity[1] * thrown.velocity[1]
        + thrown.velocity[2] * thrown.velocity[2]).sqrt();
    assert!(sp <= 9.5 + 1e-4, "throw capped below 10: {sp}");
    assert!((thrown.velocity[0] - expected[0].min(sp)).abs() < 1.0, "throw +X velocity: {:?}", thrown.velocity);
    assert!(thrown.velocity[1] > expected[1] - 1.2, "upward throw component: {:?}", thrown.velocity);
    assert!(out.actions.iter().all(|a| !matches!(a, EntityAction::Impulse { .. })));
    // Ballistic arc: rises then falls, horizontal travels, target crate hit/knocked.
    let mut peak_y = pre_throw_c[1];
    let mut target_moved = false;
    let target_before = ent(&sim, 3).position;
    for _ in 0..40 {
        ses.advance(&mut sim, none).unwrap();
        let c = ent(&sim, 1);
        peak_y = peak_y.max(c.position[1]);
        if (ent(&sim, 3).position[0] - target_before[0]).abs() > 0.02
            || (ent(&sim, 3).position[1] - target_before[1]).abs() > 0.02
        {
            target_moved = true;
        }
    }
    let landed = ent(&sim, 1);
    assert!(peak_y > pre_throw_c[1] + 0.1, "throw arc rises: peak={peak_y}");
    assert!(landed.position[0] > pre_throw_c[0] + 1.0, "throw travels horizontally: {landed:?}");
    assert!(landed.position[1] < peak_y - 0.05, "throw falls back under gravity: {landed:?}");
    assert!(target_moved, "thrown box hits/knocks target crate");
}

#[test]
fn generic_grab_eligibility_player_static_size_priority_and_sphere() {
    let base_kinds = r#"
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[kinds.ball]
behavior = "physics"
shape = "sphere"
params = { size = { type = "f32", default = 0.2, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.35, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.05, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.35, min = 0.0, max = 1.0 } }
[kinds.ball_heavy]
behavior = "physics"
shape = "sphere"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.6 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.35, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.08, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.4, min = 0.0, max = 1.0 } }
[kinds.big_crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.45, min = 0.08, max = 0.6 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.45, min = 0.0, max = 1.0 } }
[kinds.wall]
behavior = "static"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.tree]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.4, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.launcher]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.4, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.door]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.5, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
"#;
    let make = |extra: &str| -> Scenario {
        let src = format!("seed = 7\nfixed_dt = 0.016666667\nhalf_extent = 5.0\ngravity = [0.0, -9.81, 0.0]\ndamping = 0.05\nrestitution = 0.0\nfriction = 0.35\nsubsteps = 4\n{base_kinds}[[entities]]\nkind = \"player\"\nposition = [0.0, -4.76, 0.0]\nparams = {{ size = 0.24 }}\n{extra}");
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        sc
    };
    let cfg = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\njump_impulse = 4.7\n",
    )
    .unwrap();
    // Config default + validation for max_carry_size.
    assert_eq!(cfg.controls.max_carry_size, 0.35);
    assert_eq!(cfg.controls.max_carry_size, engine_game::config::DEFAULT_MAX_CARRY_SIZE);
    let sc = make("");
    for bad in ["0.0", "-1.0", "nan"] {
        let c = GameConfig::from_toml_str(&format!(
            "[controls]\ntarget = 0\nmax_carry_size = {bad}\n"
        ))
        .unwrap();
        let err = expect_err(c.validate(&sc));
        assert_eq!(err.path, "controls.max_carry_size", "{bad}: {err}");
        assert!(err.message.contains("positive"), "{bad}: {err}");
    }
    let none = GameInput::NONE;
    let grab = GameInput::NONE.with_grab_throw(true, false);
    let throw = GameInput::NONE.with_grab_throw(false, true);
    let right = GameInput::new(false, true, false, false, false);
    let ent = |sim: &engine_core::Simulation, id: u32| {
        sim.view().into_iter().find(|p| p.id == id).unwrap()
    };
    let grab_once = |sc: &Scenario| -> (Option<u32>, engine_core::Simulation, GameSession) {
        let mut sim = sc.build().unwrap();
        let mut ses = GameSession::new(cfg.clone(), sc).unwrap();
        for _ in 0..10 {
            ses.advance(&mut sim, none).unwrap();
        }
        ses.advance(&mut sim, grab).unwrap();
        (ses.carried_entity(), sim, ses)
    };

    // Crate, ball, and ball_heavy (spheres) are all grabbable; nearest wins.
    let mixed = make("[[entities]]\nkind = \"ball\"\nposition = [0.0, -4.8, 0.6]\n[[entities]]\nkind = \"ball_heavy\"\nposition = [0.8, -4.7, 0.0]\n[[entities]]\nkind = \"crate\"\nposition = [0.0, -4.7, -0.7]\n");
    assert_eq!(grab_once(&mixed).0, Some(1), "nearest grabbable is the ball, not crate/ball_heavy");
    let heavy = make("[[entities]]\nkind = \"ball_heavy\"\nposition = [0.0, -4.7, 0.7]\n");
    assert_eq!(grab_once(&heavy).0, Some(1), "ball_heavy sphere grabbable");
    let crate_sc = make("[[entities]]\nkind = \"crate\"\nposition = [0.0, -4.7, 0.7]\n");
    assert_eq!(grab_once(&crate_sc).0, Some(1), "crate grabbable");
    // Static fixtures (wall/tree/launcher) and players are never grabbable.
    let fixtures = make("[[entities]]\nkind = \"wall\"\nposition = [0.0, -4.7, 0.6]\n[[entities]]\nkind = \"tree\"\nposition = [0.6, -4.6, 0.0]\n[[entities]]\nkind = \"launcher\"\nposition = [-0.6, -4.6, 0.0]\n");
    assert_eq!(grab_once(&fixtures).0, None, "static fixtures excluded");
    let players = make("[[entities]]\nkind = \"player\"\nposition = [0.7, -4.76, 0.0]\nparams = { size = 0.24 }\n");
    assert_eq!(grab_once(&players).0, None, "player entities excluded");
    // Oversized bodies excluded by default threshold; configurable max allows them.
    let big = make("[[entities]]\nkind = \"big_crate\"\nposition = [0.0, -4.55, 0.7]\n");
    assert_eq!(grab_once(&big).0, None, "0.45 body excluded by default max_carry_size 0.35");
    let big_cfg = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\nmax_carry_size = 0.5\n",
    )
    .unwrap();
    let mut sim = big.build().unwrap();
    let mut ses = GameSession::new(big_cfg, &big).unwrap();
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1), "max_carry_size=0.5 allows the 0.45 body");

    // E priority: carrying -> place; else grabbable -> grab; else door toggle.
    let door_sc = make("[[entities]]\nkind = \"ball\"\nposition = [0.0, -4.8, 0.6]\n[[entities]]\nkind = \"door\"\nname = \"gate\"\nposition = [0.8, -4.2, 0.0]\ndoor = { open = \"swing\", interact = true }\n");
    let mut sim = door_sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &door_sc).unwrap();
    for _ in 0..10 {
        ses.advance(&mut sim, none).unwrap();
    }
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1), "grab wins over nearby interact door");
    assert_eq!(sim.interact_door_target(2), Some(false), "door not toggled while grab available");
    ses.advance(&mut sim, none).unwrap();
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), None, "E while carrying places (not door toggle)");
    assert_eq!(sim.interact_door_target(2), Some(false), "place leaves door closed");
    let only_door = make("[[entities]]\nkind = \"door\"\nname = \"gate\"\nposition = [0.8, -4.2, 0.0]\ndoor = { open = \"swing\", interact = true }\n");
    let mut sim = only_door.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &only_door).unwrap();
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), None);
    assert_eq!(sim.interact_door_target(1), Some(true), "E toggles door when no grabbable nearby");

    // Sphere carry/place: follows carry_offset/height, then settles at its radius.
    let ball_sc = make("[[entities]]\nkind = \"ball\"\nposition = [0.0, -4.8, 0.7]\n");
    let mut sim = ball_sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &ball_sc).unwrap();
    for _ in 0..20 {
        ses.advance(&mut sim, none).unwrap();
    }
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1), "ball grabbed");
    for _ in 0..12 {
        ses.advance(&mut sim, right).unwrap();
    }
    let p = ent(&sim, 0);
    let b = ent(&sim, 1);
    assert_eq!(ses.facing(), [1.0, 0.0]);
    assert!((b.position[0] - (p.position[0] + 0.55)).abs() < 1e-3, "sphere carry offset +X: {:?}", b.position);
    assert!((b.position[1] - (p.position[1] + 0.5)).abs() < 1e-3, "sphere carry height: {:?}", b.position);
    assert!((b.position[2] - p.position[2]).abs() < 1e-3, "sphere carry z: {:?}", b.position);
    ses.advance(&mut sim, none).unwrap();
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), None, "E places sphere");
    assert_eq!(sim.carried_entity(), None);
    let placed_x = ent(&sim, 1).position[0];
    for _ in 0..60 {
        ses.advance(&mut sim, none).unwrap();
    }
    let settled = ent(&sim, 1);
    assert!((settled.position[1] - (-4.8)).abs() < 0.03, "placed sphere rests at radius on floor: {:?}", settled.position);
    assert!((settled.position[0] - placed_x).abs() < 0.2, "placed sphere keeps lateral x: {:?}", settled.position);

    // Sphere throw: body-size arc and collision knock a crate stack.
    let throw_sc = make("[[entities]]\nkind = \"ball\"\nposition = [0.0, -4.8, 0.7]\n[[entities]]\nkind = \"crate\"\nposition = [2.5, -4.7, 0.0]\n[[entities]]\nkind = \"crate\"\nposition = [2.5, -4.1, 0.0]\n");
    let mut sim = throw_sc.build().unwrap();
    let mut ses = GameSession::new(cfg, &throw_sc).unwrap();
    for _ in 0..40 {
        ses.advance(&mut sim, none).unwrap();
    }
    ses.advance(&mut sim, grab).unwrap();
    assert_eq!(ses.carried_entity(), Some(1));
    for _ in 0..12 {
        ses.advance(&mut sim, right).unwrap();
    }
    let pv = ent(&sim, 0).velocity;
    let pre = ent(&sim, 1).position;
    let target_before = (ent(&sim, 2).position, ent(&sim, 3).position);
    let out = ses.advance(&mut sim, throw).unwrap();
    assert_eq!(ses.carried_entity(), None, "throw releases carried sphere");
    assert_eq!(sim.carried_entity(), None);
    let thrown = ent(&sim, 1);
    let expected = [pv[0] + 6.0, pv[1] + 1.5, pv[2]];
    let sp = (thrown.velocity[0] * thrown.velocity[0]
        + thrown.velocity[1] * thrown.velocity[1]
        + thrown.velocity[2] * thrown.velocity[2])
        .sqrt();
    assert!(sp <= 9.5 + 1e-4, "sphere throw capped: {sp}");
    assert!((thrown.velocity[0] - expected[0].min(sp)).abs() < 1.0, "sphere throw +X velocity: {:?}", thrown.velocity);
    assert!(thrown.velocity[1] > expected[1] - 1.2, "sphere upward component: {:?}", thrown.velocity);
    assert!(out.actions.iter().all(|a| !matches!(a, engine_core::EntityAction::Impulse { .. })));
    let mut peak_y = pre[1];
    let mut target_moved = false;
    for _ in 0..40 {
        ses.advance(&mut sim, none).unwrap();
        let b = ent(&sim, 1);
        peak_y = peak_y.max(b.position[1]);
        let t2 = ent(&sim, 2).position;
        let t3 = ent(&sim, 3).position;
        if (t2[0] - target_before.0[0]).abs() > 0.02
            || (t2[1] - target_before.0[1]).abs() > 0.02
            || (t3[0] - target_before.1[0]).abs() > 0.02
            || (t3[1] - target_before.1[1]).abs() > 0.02
        {
            target_moved = true;
        }
    }
    let landed = ent(&sim, 1);
    assert!(peak_y > pre[1] + 0.1, "sphere throw arc rises: peak={peak_y}");
    assert!(landed.position[0] > pre[0] + 1.0, "sphere throw travels +X: {:?}", landed.position);
    assert!(landed.position[1] < peak_y - 0.05, "sphere falls back under gravity: {:?}", landed.position);
    assert!(target_moved, "thrown sphere knocks crate stack");
}

#[test]
fn mud_pad_slows_player_and_boxes_on_pad_and_restores_off_pad() {
    let sc = |pad_x: f32, player_pos: [f32; 3], crate_velocity: Option<[f32; 3]>, crate_pos: [f32; 3]| -> Scenario {
        let mut src = format!(r#"
seed = 3
fixed_dt = 0.016666667
half_extent = 5.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = {{ size = {{ type = "f32", default = 0.24, min = 0.05, max = 0.4 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.05, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.02, min = 0.0, max = 1.0 }}, collider_height = {{ type = "f32", default = 1.0, min = 0.3, max = 4.0 }} }}
[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.3, min = 0.08, max = 0.5 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.2, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.45, min = 0.0, max = 1.0 }} }}
[kinds.pad_mud]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.03, min = 0.01, max = 0.6 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }}, mud_speed_factor = {{ type = "f32", default = 0.4, min = 0.05, max = 1.0 }} }}
[[entities]]
kind = "player"
position = [{px}, {py}, {pz}]
params = {{ size = 0.24 }}
[[entities]]
kind = "crate"
position = [{cx}, {cy}, {cz}]
velocity = [{cvx}, 0.0, 0.0]
params = {{ size = 0.3 }}
"#, px=player_pos[0], py=player_pos[1], pz=player_pos[2], cx=crate_pos[0], cy=crate_pos[1], cz=crate_pos[2], cvx=crate_velocity.map(|v| v[0]).unwrap_or(0.0));
        if pad_x.is_finite() {
            src.push_str(&format!(
                "[[entities]]\nkind = \"pad_mud\"\nname = \"mud_pad\"\nposition = [{pad_x}, -4.97, 0.0]\ncollider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [2.0, 0.03, 0.6] }}]\n"
            ));
        }
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        sc
    };
    let cfg = GameConfig::from_toml_str("[controls]\nkind = \"player\"\nmove_impulse = 2.0\n").unwrap();
    let right = GameInput::new(false, true, false, false, false);
    let faces = |sc: &Scenario, ticks: usize| -> (f32, engine_core::Simulation, GameSession) {
        let mut sim = sc.build().unwrap();
        let mut ses = GameSession::new(cfg.clone(), sc).unwrap();
        for _ in 0..10 { ses.advance(&mut sim, GameInput::NONE).unwrap(); }
        let x0 = sim.view().into_iter().find(|p| p.id == 0).unwrap().position[0];
        for _ in 0..ticks { ses.advance(&mut sim, right).unwrap(); }
        let x1 = sim.view().into_iter().find(|p| p.id == 0).unwrap().position[0];
        (x1 - x0, sim, ses)
    };
    // Start standing on the mud pad top (floor -5 + 0.06 pad) vs dry floor.
    let mud_sc = sc(0.0, [0.0, -4.70, 0.0], None, [3.5, -4.7, 0.0]);
    let dry_sc = sc(f32::NAN, [0.0, -4.76, 0.0], None, [3.5, -4.7, 0.0]);
    let (mud_dx, mut sim_mud, mut ses_mud) = faces(&mud_sc, 15);
    let (dry_dx, _sim_dry, _ses_dry) = faces(&dry_sc, 15);
    assert!(dry_dx > 0.35, "dry speed: {dry_dx}");
    assert_eq!(sim_mud.mud_factor_at(0), Some(0.4), "player on mud exposed factor");
    assert!((mud_dx / dry_dx - 0.4).abs() < 0.12, "mud ratio: mud={mud_dx} dry={dry_dx}");
    // Leaving the pad restores normal speed.
    for _ in 0..200 {
        ses_mud.advance(&mut sim_mud, right).unwrap();
        if sim_mud.mud_factor_at(0).is_none() { break; }
    }
    let p = sim_mud.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[0] > 2.0, "player left pad: {:?}", p.position);
    assert_eq!(sim_mud.mud_factor_at(0), None, "off pad no factor");
    let x_before = p.position[0];
    for _ in 0..15 { ses_mud.advance(&mut sim_mud, right).unwrap(); }
    let x_after = sim_mud.view().into_iter().find(|p| p.id == 0).unwrap().position[0];
    let off_dx = x_after - x_before;
    assert!((off_dx / dry_dx - 1.0).abs() < 0.2, "off-pad speed restored: off={off_dx} dry={dry_dx}");
    // Walking onto the mud pad from the floor climbs the thin pad and slows.
    let approach_sc = sc(0.0, [-2.6, -4.76, 0.0], None, [3.5, -4.7, 0.0]);
    let mut sim = approach_sc.build().unwrap();
    let mut ses = GameSession::new(cfg.clone(), &approach_sc).unwrap();
    for _ in 0..120 { ses.advance(&mut sim, right).unwrap(); }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    assert!(p.position[0] > -1.0 && (p.position[1] + 4.70).abs() < 0.03, "player stepped onto pad: {:?}", p.position);
    assert_eq!(sim.mud_factor_at(0), Some(0.4), "on pad after approach");
    // Dynamic crate on mud slowed vs dry crate with same initial velocity.
    let crate_mud = sc(0.0, [0.0, -4.76, 3.0], Some([2.0, 0.0, 0.0]), [0.0, -4.64, 0.0]);
    let crate_dry = sc(f32::NAN, [0.0, -4.76, 3.0], Some([2.0, 0.0, 0.0]), [0.0, -4.64, 0.0]);
    let mut sim_m = crate_mud.build().unwrap();
    let mut sim_d = crate_dry.build().unwrap();
    for _ in 0..20 { sim_m.step(); sim_d.step(); }
    let cm = sim_m.view().into_iter().find(|p| p.id == 1).unwrap();
    let cd = sim_d.view().into_iter().find(|p| p.id == 1).unwrap();
    assert!(cm.position[0] < cd.position[0] * 0.5, "mud crate slowed: mud={:?} dry={:?}", cm.position, cd.position);
    // Determinism.
    let (_, s1, _) = faces(&mud_sc, 40);
    let (_, s2, _) = faces(&mud_sc, 40);
    assert_eq!(s1.state_hash(), s2.state_hash(), "mud deterministic");
}

#[test]
fn seesaw_pivot_plank_walkable_weight_tilts_crate_clamp_and_deterministic() {
    let make = |entities: &str| -> Scenario {
        let src = format!(r#"
seed = 11
fixed_dt = 0.016666667
half_extent = 5.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = {{ size = {{ type = "f32", default = 0.24, min = 0.05, max = 0.4 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.05, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.02, min = 0.0, max = 1.0 }}, collider_height = {{ type = "f32", default = 1.0, min = 0.3, max = 4.0 }} }}
[kinds.crate]
behavior = "physics"
shape = "cube"
params = {{ size = {{ type = "f32", default = 0.3, min = 0.08, max = 0.5 }}, speed = {{ type = "f32", default = 0.0, min = 0.0, max = 10.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, damping = {{ type = "f32", default = 0.2, min = 0.0, max = 10.0 }}, friction = {{ type = "f32", default = 0.45, min = 0.0, max = 1.0 }} }}
[kinds.seesaw]
behavior = "static"
shape = "box"
params = {{ size = {{ type = "f32", default = 0.225, min = 0.05, max = 1.0 }}, restitution = {{ type = "f32", default = 0.0, min = 0.0, max = 1.0 }}, friction = {{ type = "f32", default = 0.5, min = 0.0, max = 1.0 }}, seesaw_half_length = {{ type = "f32", default = 1.0, min = 0.1, max = 5.0 }}, seesaw_half_width = {{ type = "f32", default = 0.25, min = 0.05, max = 2.0 }}, seesaw_thickness = {{ type = "f32", default = 0.08, min = 0.01, max = 1.0 }}, seesaw_pivot_height = {{ type = "f32", default = 0.225, min = 0.05, max = 5.0 }}, seesaw_max_tilt_deg = {{ type = "f32", default = 15.0, min = 0.0, max = 45.0 }}, seesaw_tilt_speed_deg = {{ type = "f32", default = 90.0, min = 0.0, max = 720.0 }} }}
[[entities]]
kind = "seesaw"
name = "seesaw"
position = [0.0, -4.775, 0.0]
collider_boxes = [{{ center = [0.0, 0.0, 0.0], half_extents = [1.0, 0.225, 0.25] }}]
{entities}
"#);
        let sc = Scenario::from_toml_str(&src).unwrap();
        assert!(sc.validate().is_empty(), "{:?}", sc.validate());
        sc
    };
    let max_tilt = 15.0_f32.to_radians();
    let ent = |sim: &engine_core::Simulation, id: u32| sim.view().into_iter().find(|p| p.id == id).unwrap();
    // Initial rest: +15 deg raises +X, -X end on ground; empty stays settled there.
    let empty = make("");
    let mut sim = empty.build().unwrap();
    assert!((sim.seesaw_tilt(0).unwrap() - max_tilt).abs() < 1e-5);
    for _ in 0..30 { sim.step(); }
    assert!((sim.seesaw_tilt_deg(0).unwrap() - 15.0).abs() < 0.01, "empty rest tilt");
    assert_eq!(sim.seesaw_tilts().len(), 1);
    // Player walks onto low (-X) end from the floor without jumping.
    let low_sc = make("[[entities]]\nkind = \"player\"\nposition = [-1.75, -4.76, 0.0]\nparams = { size = 0.24 }\n");
    let mut sim = low_sc.build().unwrap();
    for _ in 0..70 {
        sim.apply_entity_action(engine_core::EntityAction::SetVelocity { entity: 1, velocity: [2.0, 0.0, 0.0] }).unwrap();
        sim.step();
    }
    let p = ent(&sim, 1);
    assert!(p.position[0] > -0.5, "player climbed onto low end: {:?}", p.position);
    assert!(p.position[1] > -4.72, "player raised on plank: {:?}", p.position);
    let tilt_now = sim.seesaw_tilt_deg(0).unwrap();
    assert!(sim.is_supported(1), "player supported on plank: pos={:?} vel={:?} tilt={tilt_now}", p.position, p.velocity);
    // Player standing on raised (+X) side tilts that side down to the ground.
    let high_sc = make("[[entities]]\nkind = \"player\"\nposition = [0.8, -4.23, 0.0]\nparams = { size = 0.24 }\n");
    let mut sim = high_sc.build().unwrap();
    for _ in 0..60 { sim.step(); }
    let tilt = sim.seesaw_tilt(0).unwrap();
    let p_dbg = ent(&sim, 1);
    assert!((tilt + max_tilt).abs() < 0.02, "loaded +X side tilts to -max: tilt_deg={} p={:?}", sim.seesaw_tilt_deg(0).unwrap(), p_dbg.position);
    assert!(sim.seesaw_tilt_deg(0).unwrap() >= -15.0 - 1e-4 && sim.seesaw_tilt_deg(0).unwrap() <= 15.0 + 1e-4, "clamped max tilt");
    let p = ent(&sim, 1);
    assert!(p.position[1] < -4.6, "player lowered toward ground: {:?}", p.position);
    // Crate weight on one side tilts it too.
    let crate_sc = make("[[entities]]\nkind = \"crate\"\nposition = [0.7, -4.245, 0.0]\nparams = { size = 0.3 }\n");
    let mut sim = crate_sc.build().unwrap();
    for _ in 0..60 { sim.step(); }
    assert!(sim.seesaw_tilt(0).unwrap() < -max_tilt + 0.02, "crate weight tilts +X down: {:?}", sim.seesaw_tilt_deg(0));
    // Balanced equal crates settle level (moment cancels).
    let bal_sc = make("[[entities]]\nkind = \"crate\"\nposition = [-0.5, -4.245, 0.0]\nparams = { size = 0.3 }\n[[entities]]\nkind = \"crate\"\nposition = [0.5, -4.245, 0.0]\nparams = { size = 0.3 }\n");
    let mut sim = bal_sc.build().unwrap();
    for _ in 0..60 { sim.step(); }
    assert!(sim.seesaw_tilt(0).unwrap().abs() < 0.03, "balanced settles level: {:?}", sim.seesaw_tilt_deg(0));
    // Determinism + snapshot preserves tilt.
    let run = || -> (u64, Vec<(u32, f32)>) {
        let mut sim = high_sc.build().unwrap();
        for _ in 0..25 { sim.step(); }
        (sim.state_hash(), sim.seesaw_tilts())
    };
    let (h1, t1) = run();
    let (h2, t2) = run();
    assert_eq!((h1, &t1), (h2, &t2), "seesaw deterministic");
    let snap = sim.capture_state();
    let tilt_before = sim.seesaw_tilt(0).unwrap();
    for _ in 0..10 { sim.step(); }
    sim.restore_state(&snap);
    assert_eq!(sim.seesaw_tilt(0).unwrap(), tilt_before, "snapshot restores tilt");
    assert_ne!(sim.state_hash(), h1, "tilt hash depends on state");
}

#[test]
fn player_pushes_crate_up_real_ramp_and_over_with_held_forward() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let scenario = Scenario::from_toml_str(r#"
seed = 7
fixed_dt = 0.016666667
half_extent = 3.0
gravity = [0.0, -9.81, 0.0]
damping = 0.05
restitution = 0.0
friction = 0.35
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.24, min = 0.05, max = 0.4 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.1, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.05, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 1.0, min = 0.3, max = 4.0 } }
[kinds.crate]
behavior = "physics"
shape = "cube"
params = { size = { type = "f32", default = 0.3, min = 0.08, max = 0.5 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.2, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.ramp]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.25, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.6, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -2.76, -1.9]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.24 }
[[entities]]
kind = "crate"
position = [0.0, -2.7, -1.35]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.3 }
[[entities]]
kind = "ramp"
position = [0.0, -2.75, 0.0]
collider_ramp = { axis = "z", width = 1.0, length = 2.0, height = 1.0 }
"#).unwrap();
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    let config = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\njump_impulse = 4.7\nmove_plane = \"xz\"\ncontrol_mode = \"continuous\"\n[controls.keys]\nleft = \"KeyA\"\nright = \"KeyD\"\nforward = \"KeyW\"\nback = \"KeyS\"\njump = \"Space\"\n",
    )
    .unwrap();
    let forward = GameInput::new(false, false, true, false, false);
    let run = || {
        let mut sim = scenario.build().unwrap();
        let mut session = GameSession::new(config.clone(), &scenario).unwrap();
        let mut crate_max_y = f32::NEG_INFINITY;
        let mut crate_max_z = f32::NEG_INFINITY;
        let mut player_max_y = f32::NEG_INFINITY;
        let mut passed_tick = None;
        for tick in 0..160u64 {
            session.advance(&mut sim, forward).unwrap();
            let view = sim.view();
            let crate_p = view.iter().find(|p| p.id == 1).unwrap();
            let player_p = view.iter().find(|p| p.id == 0).unwrap();
            crate_max_y = crate_max_y.max(crate_p.position[1]);
            crate_max_z = crate_max_z.max(crate_p.position[2]);
            player_max_y = player_max_y.max(player_p.position[1]);
            if passed_tick.is_none() && crate_p.position[2] > 1.3 && crate_p.position[1] > -2.1 {
                passed_tick = Some(tick);
            }
        }
        let final_positions = (sim.view()[0].position, sim.view()[1].position);
        (crate_max_y, crate_max_z, player_max_y, passed_tick, final_positions, sim.state_hash())
    };
    let (crate_max_y, crate_max_z, player_max_y, passed_tick, final_positions, hash) = run();
    let (_, _, _, passed_tick2, _, hash2) = run();
    eprintln!(
        "GAME PUSH crate_max_y={crate_max_y:.4} crate_max_z={crate_max_z:.4} player_max_y={player_max_y:.4} passed_tick={passed_tick:?} final={final_positions:?} hash={hash:016x}"
    );
    assert!(crate_max_y > -2.0, "crate climbed ramp: max_y={crate_max_y}");
    assert!(passed_tick.is_some(), "crate passed top of ramp: max_z={crate_max_z}");
    assert!(player_max_y > -2.35, "player climbed with crate: max_y={player_max_y}");
    assert_eq!((passed_tick, hash), (passed_tick2, hash2), "deterministic push");
}


#[test]
fn game_demo_play_hash_pinned_idle_and_400_step_right_forward() {
    use engine_game::{GameConfig, GameInput, GameSession, GameStatus};
    let scenario = demo_scenario();
    let config = GameConfig::load(demo_config_path()).unwrap();
    // Idle 120 steps: no objective free-roam, matches the scenario assert hash.
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config.clone(), &scenario).unwrap();
    for _ in 0..120 {
        session.advance(&mut sim, GameInput::NONE).unwrap();
    }
    assert_eq!(sim.state_hash(), 0xecec1bdbd3331244);
    assert_eq!(sim.view()[0].position[1], sim.view()[0].position[1]);
    // 400-step right+forward play (real free-roam sidecar, no objective).
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config, &scenario).unwrap();
    let input = GameInput::new(false, true, true, false, false);
    for _ in 0..400 {
        let out = session.advance(&mut sim, input).unwrap();
        assert_eq!(out.status, GameStatus::Running);
    }
    assert_eq!(sim.state_hash(), 0x30695ec2250077d7, "game_demo 400-step right+forward play hash");
}

fn impulse_actions(actions: &[engine_core::EntityAction]) -> usize {
    actions.iter().filter(|a| matches!(a, engine_core::EntityAction::Impulse { .. })).count()
}

#[test]
fn stairs_jump_press_near_top_and_on_steps_fires_without_repress() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scenarios");
    let scenario = Scenario::load(base.join("stairs_test.toml")).unwrap();
    let config = GameConfig::load(base.join("stairs_test.game.toml")).unwrap();
    let forward = GameInput::new(false, false, true, false, false);
    let jump_forward = GameInput::new(false, false, true, false, true);
    let run = |press_tick: u64| -> (Option<u64>, f32, u64, usize, u64) {
        let mut sim = scenario.build().unwrap();
        let mut session = GameSession::new(config.clone(), &scenario).unwrap();
        let mut fired = None;
        let mut vy_after = 0.0f32;
        let mut impulses = 0usize;
        let mut max_y = f32::NEG_INFINITY;
        for tick in 1..=140u64 {
            let input = if tick == press_tick { jump_forward } else { forward };
            let out = session.advance(&mut sim, input).unwrap();
            let n = impulse_actions(&out.actions);
            if n > 0 && fired.is_none() {
                fired = Some(tick);
                vy_after = sim.view()[0].velocity[1];
            }
            impulses += n;
            max_y = max_y.max(sim.view()[0].position[1]);
            if out.status == engine_game::GameStatus::Won {
                break;
            }
        }
        (fired, vy_after, session.ticks(), impulses, sim.state_hash())
    };
    for press_tick in [60u64, 80, 100, 110, 115, 118, 120] {
        let (fired, vy, ticks, impulses, hash) = run(press_tick);
        eprintln!("STAIRS JUMP press={press_tick} fired={fired:?} vy={vy:.2} ticks={ticks} impulses={impulses} hash={hash:016x}");
        assert_eq!(fired, Some(press_tick), "jump fires on press tick {press_tick} without repress");
        assert!(vy > 0.0, "vertical velocity positive after stairs jump: {vy}");
        assert_eq!(impulses, 1, "single jump impulse");
    }
    // Determinism of the near-top stair jump.
    let a = run(115);
    let b = run(115);
    assert_eq!(a, b, "stairs jump deterministic");
}

#[test]
fn game_demo_stairs_jump_fires_while_climbing() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let config = GameConfig::load(demo_config_path()).unwrap();
    let forward = GameInput::new(false, false, true, false, false);
    let jump_forward = GameInput::new(false, false, true, false, true);
    // Start in the SW Mechanics Hall just south of the stairs at
    // (-11.5, -15.4, -4.5) (floor y=-16), then hold forward (+Z) to climb
    // to y > -15.25.
    let mut scenario = demo_scenario();
    scenario.entities[0].position = [-11.5, -15.76, -5.9];
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    let mut stair_tick = None;
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config.clone(), &scenario).unwrap();
    for tick in 1..=240u64 {
        session.advance(&mut sim, forward).unwrap();
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap().position;
        if p[1] > -15.25 {
            stair_tick = Some(tick);
            break;
        }
    }
    let press_tick = stair_tick.expect("reached game_demo stairs");
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config, &scenario).unwrap();
    let mut fired = None;
    let mut vy_after = 0.0;
    let mut impulses = 0usize;
    for tick in 1..=press_tick + 5 {
        let input = if tick == press_tick { jump_forward } else { forward };
        let out = session.advance(&mut sim, input).unwrap();
        let n = impulse_actions(&out.actions);
        if n > 0 && fired.is_none() {
            fired = Some(tick);
            vy_after = sim.view().into_iter().find(|p| p.id == 0).unwrap().velocity[1];
        }
        impulses += n;
    }
    eprintln!("GAME_DEMO STAIRS JUMP press={press_tick} fired={fired:?} vy={vy_after:.2} impulses={impulses}");
    assert_eq!(fired, Some(press_tick), "game_demo stairs jump fires on press tick");
    assert!(vy_after > 0.0);
    assert_eq!(impulses, 1);
}

#[test]
fn jump_buffer_mid_air_rejection_double_jump_and_landing_buffer() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let scenario = Scenario::from_toml_str(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 3.0
gravity = [0.0, -9.81, 0.0]
damping = 0.0
restitution = 0.0
friction = 0.35
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.2, min = 0.05, max = 0.4 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.02, min = 0.0, max = 1.0 }, collider_height = { type = "f32", default = 0.4, min = 0.3, max = 4.0 } }
[[entities]]
kind = "player"
position = [0.0, -2.8, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.2 }
"#).unwrap();
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    let config = GameConfig::from_toml_str(
        "[controls]\nkind = \"player\"\nmove_impulse = 2.0\njump_impulse = 3.0\ncontrol_mode = \"continuous\"\n",
    )
    .unwrap();
    let jump = GameInput::new(false, false, false, false, true);

    // (a) Double jump impossible: jump once, release, press again mid-air -> no impulse until landed.
    let mut sim = scenario.build().unwrap();
    let mut session = GameSession::new(config.clone(), &scenario).unwrap();
    let mut impulses = 0usize;
    let mut landed_tick = None;
    let mut second_during_air = false;
    for tick in 1..=120u64 {
        let input = match tick {
            1 => jump,
            3 => jump,
            _ => GameInput::NONE,
        };
        let out = session.advance(&mut sim, input).unwrap();
        impulses += impulse_actions(&out.actions);
        let p = sim.view()[0];
        if tick == 3 && impulse_actions(&out.actions) > 0 {
            second_during_air = true;
        }
        if tick > 5 && sim.is_supported(0) && p.velocity[1] > -0.2 && landed_tick.is_none() {
            landed_tick = Some(tick);
            break;
        }
    }
    let landed = landed_tick.expect("landed after first jump");
    eprintln!("DOUBLE_JUMP landed={landed} impulses={impulses} second_air={second_during_air}");
    assert_eq!(impulses, 1, "mid-air press does not double-jump");
    assert!(!second_during_air);

    // (b) Mid-air press far from ground (fresh start above floor) is rejected/expires.
    let mut free = scenario.clone();
    free.entities[0].position = [0.0, 0.0, 0.0];
    let mut sim = free.build().unwrap();
    let mut session = GameSession::new(config.clone(), &free).unwrap();
    let mut impulses = 0usize;
    for tick in 1..=140u64 {
        let input = if tick == 2 { jump } else { GameInput::NONE };
        let out = session.advance(&mut sim, input).unwrap();
        impulses += impulse_actions(&out.actions);
    }
    eprintln!("MID_AIR_REJECT impulses={impulses} supported={}", sim.is_supported(0));
    assert_eq!(impulses, 0, "mid-air jump press far from ground is rejected (buffer expires)");

    // (c) Jump buffer fires on landing when pressed ~2 ticks before landing.
    let mut dry_sim = free.build().unwrap();
    let mut dry_session = GameSession::new(config.clone(), &free).unwrap();
    let mut land_tick = 0u64;
    for tick in 1..=200u64 {
        dry_session.advance(&mut dry_sim, GameInput::NONE).unwrap();
        if dry_sim.is_supported(0) && dry_sim.view()[0].position[1] > -2.81 {
            land_tick = tick;
            break;
        }
    }
    assert!(land_tick > 5, "landing detected: {land_tick}");
    let press_tick = land_tick - 2;
    let mut sim = free.build().unwrap();
    let mut session = GameSession::new(config.clone(), &free).unwrap();
    let mut fired = None;
    let mut impulses = 0usize;
    let mut vy = 0.0;
    for tick in 1..=land_tick + 20 {
        let input = if tick == press_tick { jump } else { GameInput::NONE };
        let out = session.advance(&mut sim, input).unwrap();
        let n = impulse_actions(&out.actions);
        if n > 0 && fired.is_none() {
            fired = Some(tick);
            vy = sim.view()[0].velocity[1];
        }
        impulses += n;
    }
    eprintln!("LANDING_BUFFER land={land_tick} press={press_tick} fired={fired:?} vy={vy:.2} impulses={impulses}");
    assert_eq!(fired, Some(land_tick + 1), "buffered press fires on first grounded tick after landing");
    assert!(vy > 0.0);
    assert_eq!(impulses, 1, "buffered jump fires once");
    // Determinism of landing buffer.
    let rerun = {
        let mut sim = free.build().unwrap();
        let mut session = GameSession::new(config, &free).unwrap();
        for tick in 1..=land_tick + 20 {
            let input = if tick == press_tick { jump } else { GameInput::NONE };
            session.advance(&mut sim, input).unwrap();
        }
        sim.state_hash()
    };
    assert_eq!(sim.state_hash(), rerun, "landing buffer deterministic");
}

#[test]
fn push_jump_into_static_box_stack_returns_to_floor_repeatedly() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let mut scenario = demo_scenario();
    let config = GameConfig::load(demo_config_path()).unwrap();
    // Start left of the box_big stack (entity 7) and push right (+X) into it.
    scenario.entities[0].position = [3.1, -15.76, -12.0];
    let right = GameInput::new(false, true, false, false, false);
    let jump_right = GameInput::new(false, true, false, false, true);
    let presses = [175u64, 280, 385];
    let run = || {
        let mut sim = scenario.build().unwrap();
        let mut session = GameSession::new(config.clone(), &scenario).unwrap();
        let mut landings = Vec::new();
        let mut jump_ticks = Vec::new();
        let mut max_y = f32::NEG_INFINITY;
        let mut landed_after: Option<u64> = None;
        for tick in 1..=470u64 {
            let input = if presses.contains(&tick) {
                jump_right
            } else {
                right
            };
            let out = session.advance(&mut sim, input).unwrap();
            if impulse_actions(&out.actions) > 0 {
                jump_ticks.push(tick);
                landed_after = None;
            }
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            max_y = max_y.max(p.position[1]);
            if !jump_ticks.is_empty() && landed_after.is_none() && tick > *jump_ticks.last().unwrap() + 5 {
                if sim.is_supported(0) && p.position[1] <= -15.755 && p.velocity[1].abs() < 0.3 {
                    landed_after = Some(tick);
                    landings.push((
                        tick,
                        p.position[0],
                        p.position[1],
                        p.position[2],
                        p.velocity[1],
                    ));
                }
            }
        }
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        (
            jump_ticks,
            landings,
            max_y,
            p.position,
            p.velocity,
            sim.state_hash(),
        )
    };
    let (jumps, landings, max_y, p, v, hash) = run();
    eprintln!(
        "STACK PUSH-JUMP jumps={jumps:?} landings={landings:?} max_y={max_y:.3} final_p={p:?} v={v:?} hash={hash:016x}"
    );
    assert_eq!(jumps, presses, "each push-jump press fires once");
    assert_eq!(landings.len(), presses.len(), "each jump lands on the floor");
    for (tick, x, y, _z, vy) in &landings {
        assert!(
            (-15.762..=-15.75).contains(y),
            "landed on floor y at tick {tick}: {y}"
        );
        assert!(*x <= 3.33, "landed outside box side x at tick {tick}: {x}");
        assert!(vy.abs() < 0.3, "settled vy at tick {tick}: {vy}");
    }
    assert!(max_y > -15.2, "jumps lift the player: max_y={max_y}");
    assert!((-15.761..=-15.759).contains(&p[1]), "final on floor: {p:?}");
    assert!(p[0] <= 3.33, "final outside box side: x={}", p[0]);
    let again = run();
    assert_eq!((jumps, landings, hash), (again.0, again.1, again.5), "deterministic push-jump");
}

#[test]
fn push_jump_single_box_side_and_zero_friction_no_hang_or_creep() {
    use engine_game::{GameConfig, GameInput, GameSession};
    let base = demo_scenario();
    let config = GameConfig::load(demo_config_path()).unwrap();
    // Single box_big: drop the second stacked box and put the player beside it.
    let mut scenario = base.clone();
    scenario.entities.remove(8);
    scenario.entities[0].position = [3.25, -15.76, -12.0];
    // Make sure the remaining entity 7 is the first box_big.
    assert_eq!(scenario.entities[7].kind, "box_big");
    let right = GameInput::new(false, true, false, false, false);
    let jump_right = GameInput::new(false, true, false, false, true);
    let run = |friction: Option<f32>| {
        let mut sc = scenario.clone();
        if let Some(f) = friction {
            for kind in ["player", "box_big"] {
                sc.kinds.get_mut(kind).unwrap().params.get_mut("friction").unwrap().default = f;
            }
        }
        let mut sim = sc.build().unwrap();
        let mut session = GameSession::new(config.clone(), &sc).unwrap();
        let mut max_y = f32::NEG_INFINITY;
        let mut landed = None;
        let mut impulses = 0usize;
        for tick in 1..=140u64 {
            // Press jump at 21 while in contact with the side; release horizontal right after.
            let input = if tick == 21 {
                jump_right
            } else if tick == 22 {
                right
            } else {
                GameInput::NONE
            };
            let out = session.advance(&mut sim, input).unwrap();
            impulses += impulse_actions(&out.actions);
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            max_y = max_y.max(p.position[1]);
            if landed.is_none() && tick > 25 && sim.is_supported(0) && p.position[1] <= -15.755 && p.velocity[1].abs() < 0.3 {
                landed = Some((tick, p.position, p.velocity));
            }
        }
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        (impulses, max_y, landed, p.position, sim.state_hash())
    };
    for friction in [None, Some(0.0)] {
        let (impulses, max_y, landed, p, hash) = run(friction);
        eprintln!("SINGLE BOX friction={friction:?} impulses={impulses} max_y={max_y:.3} landed={landed:?} final={p:?} hash={hash:016x}");
        assert_eq!(impulses, 1);
        assert!(max_y > -15.5 && max_y < -14.65, "jump lifts without upward creep: {max_y}");
        assert!(landed.is_some(), "player lands after jump: {p:?}");
        assert!((-15.761..=-15.759).contains(&p[1]), "final on floor: {p:?}");
        assert!(p[1] > -15.77, "no hovering above floor: {:?}", p);
    }

    // Corner approach: push diagonally (+X,+Z) into the box corner, jump, release.
    let mut csc = scenario.clone();
    csc.entities[0].position = [3.1, -15.76, -12.7];
    let diag = GameInput::new(false, true, true, false, false);
    let jump_diag = GameInput::new(false, true, true, false, true);
    let mut sim = csc.build().unwrap();
    let mut session = GameSession::new(config.clone(), &csc).unwrap();
    for tick in 1..=80u64 {
        let input = if tick < 12 {
            diag
        } else if tick == 12 {
            jump_diag
        } else {
            GameInput::NONE
        };
        session.advance(&mut sim, input).unwrap();
    }
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    eprintln!("SINGLE BOX CORNER final={:?} v={:?}", p.position, p.velocity);
    assert!((-15.761..=-15.759).contains(&p.position[1]), "corner final on floor: {p:?}");
    let outside_x = p.position[0] <= 3.33;
    let outside_z = p.position[2] <= -12.7;
    assert!(outside_x || outside_z, "corner final outside box footprint: {p:?}");
}

/// mechanics_demo: the player jumps from the floor onto the rising elevator
/// platform, is carried up and back down while standing on it, and the crate
/// still rides the platform.
#[test]
fn mechanics_demo_player_mounts_and_rides_elevator() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sc = Scenario::load(root.join("scenarios/mechanics_demo.toml")).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    let mut scenario = sc.clone();
    scenario.entities[0].position = [2.9, -5.76, 2.0];
    scenario.entities[0].velocity = Some([0.0, 0.0, 0.0]);
    assert!(scenario.validate().is_empty(), "{:?}", scenario.validate());
    let mut sim = scenario.build().unwrap();
    let mut session =
        GameSession::load(root.join("scenarios/mechanics_demo.game.toml"), &scenario).unwrap();

    let right = GameInput::new(false, true, false, false, false);
    let jump_right = GameInput::new(false, true, false, false, true);
    // (tick, player pos, supported, crate10 pos, elevator offset)
    let mut marks: Vec<(u64, [f32; 3], bool, [f32; 3], f32)> = Vec::new();
    for tick in 0..=440u64 {
        let input = if tick == 204 {
            jump_right
        } else if tick > 204 && tick <= 238 {
            right
        } else {
            GameInput::NONE
        };
        session.advance(&mut sim, input).unwrap();
        if matches!(tick, 0 | 180 | 240 | 300 | 360 | 420 | 440) {
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            let crate10 = sim.view().into_iter().find(|p| p.id == 10).unwrap();
            marks.push((tick, p.position, sim.is_supported(0), crate10.position, sim.elevator_offset(9).unwrap()));
        }
    }
    let get = |t: u64| *marks.iter().find(|m| m.0 == t).unwrap();
    assert!((get(0).1[1] + 5.76).abs() < 0.02, "player starts on floor: {:?}", get(0));
    assert!(get(180).1[1] < -5.7, "player still on floor before jump: {:?}", get(180));
    assert!(get(240).1[1] > -4.9 && get(240).1[1] < -4.5, "player jumps up to the platform: {:?}", get(240));
    // The crate sits on the deck center, so the player lands on the crate and
    // rides it with the platform (crate top = deck + 0.6, player center +0.24).
    for tick in [300, 360, 420, 440] {
        let (_, ppos, sup, crate_pos, off) = get(tick);
        if tick <= 360 {
            assert!(sup, "player supported on platform at tick {tick}: {ppos:?}");
        }
        assert!((ppos[1] - (crate_pos[1] + 0.54)).abs() < 0.03,
            "player rides crate top at tick {tick}: y={} crate={}", ppos[1], crate_pos[1]);
        assert!((crate_pos[1] - (off - 5.78 + 0.3)).abs() < 0.03,
            "crate rides elevator top at tick {tick}: y={} off={off}", crate_pos[1]);
    }
    // Carried up one cycle and back down: -3.93 -> -2.95 -> -3.96 -> -4.29.
    assert!((get(360).1[1] - get(300).1[1] - 1.0).abs() < 0.06, "player lifted with platform");
    assert!((get(420).1[1] - get(300).1[1]).abs() < 0.06, "player lowered back with platform");
    assert!(get(440).1[1] < get(420).1[1] - 0.25, "player still descending with platform");
}

#[test]
fn shift_run_multiplies_speed_maps_keys_validates_and_stops_on_release() {
    use engine_core::EntityAction;
    // Defaults + backwards-compatible sidecar (run omitted -> ShiftLeft, 1.8).
    let defaults = GameConfig::from_toml_str("[controls]\ntarget = 0\n")
        .unwrap()
        .controls;
    assert_eq!(defaults.run_key, "ShiftLeft");
    assert_eq!(defaults.run_speed_multiplier, 1.8);
    assert_eq!(defaults.run_speed_multiplier, engine_game::config::DEFAULT_RUN_SPEED_MULTIPLIER);

    // Both ShiftLeft and ShiftRight map to run, including when omitted from TOML.
    assert!(defaults.input_from_keys(["ShiftLeft"]).run);
    assert!(defaults.input_from_keys(["ShiftRight"]).run);
    assert!(!defaults.input_from_keys(["KeyW", "Space"]).run);
    assert!(defaults.input_from_keys(["KeyW", "ShiftRight"]).run);
    let custom = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nrun_key = \"KeyR\"\nrun_speed_multiplier = 2.0\n",
    )
    .unwrap()
    .controls;
    assert!(custom.input_from_keys(["KeyR"]).run);
    assert!(!custom.input_from_keys(["ShiftLeft"]).run);
    // Core input helper stays conservative; builder sets run explicitly.
    assert!(!GameInput::new(false, false, true, false, false).run);
    assert!(GameInput::NONE.with_run(true).run);
    // TOML deserialization of an old GameInput payload defaults run=false.
    let old_input: GameInput = toml::from_str("forward = true").unwrap();
    assert!(old_input.forward && !old_input.run);

    // Pure continuous mapping: normal = move_impulse, run = move_impulse * multiplier.
    let fwd = GameInput::new(false, false, true, false, false);
    let run_fwd = fwd.with_run(true);
    let normal_acts = map_continuous_input(&defaults, 0, [0.0; 3], fwd);
    assert_eq!(normal_acts.len(), 1);
    assert!(matches!(
        normal_acts[0],
        EntityAction::SetVelocity { velocity, .. } if (velocity[2] - 1.5).abs() < 1.0e-5 && velocity[0] == 0.0
    ));
    let run_acts = map_continuous_input(&defaults, 0, [0.0; 3], run_fwd);
    assert_eq!(run_acts.len(), 1);
    assert!(matches!(
        run_acts[0],
        EntityAction::SetVelocity { velocity, .. } if (velocity[2] - 2.7).abs() < 1.0e-5 && velocity[0] == 0.0
    ));
    // Releasing run (and keys) does not itself move; release input emits nothing from mapper.
    assert!(map_continuous_input(&defaults, 0, [0.0, 0.0, 2.7], GameInput::NONE).is_empty());

    // Cap: run speed is bounded safely below MAX_ENTITY_SPEED.
    let fast = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 8.0\nrun_speed_multiplier = 1.8\n",
    )
    .unwrap()
    .controls;
    let cap_acts = map_continuous_input(&fast, 0, [0.0; 3], run_fwd);
    match cap_acts[0] {
        EntityAction::SetVelocity { velocity, .. } => {
            let speed = (velocity[0] * velocity[0]
                + velocity[1] * velocity[1]
                + velocity[2] * velocity[2])
                .sqrt();
            assert!(speed <= engine_core::MAX_ENTITY_SPEED * 0.9 + 1.0e-4, "run cap: {speed}");
            assert!((speed - 9.0).abs() < 1.0e-4, "run at 8*1.8 caps at 9.0: {speed}");
        }
        other => panic!("expected SetVelocity, got {other:?}"),
    }

    // Validation: blank run key and non-finite/positive multiplier errors.
    let scenario = demo_scenario();
    for (toml, expected_path, needle) in [
        ("[controls]\ntarget = 0\nrun_key = \"  \"\n", "controls.run_key", "non-empty"),
        ("[controls]\ntarget = 0\nrun_speed_multiplier = 0.0\n", "controls.run_speed_multiplier", "positive"),
        ("[controls]\ntarget = 0\nrun_speed_multiplier = -1.0\n", "controls.run_speed_multiplier", "positive"),
        ("[controls]\ntarget = 0\nrun_speed_multiplier = nan\n", "controls.run_speed_multiplier", "positive"),
        ("[controls]\ntarget = 0\nmove_impulse = 1e38\nrun_speed_multiplier = 1e38\n", "controls.run_speed_multiplier", "finite"),
    ] {
        let cfg = GameConfig::from_toml_str(toml).unwrap();
        let err = expect_err(cfg.validate(&scenario));
        assert_eq!(err.path, expected_path, "toml:\n{toml}\nerr: {err}");
        assert!(err.message.contains(needle), "toml:\n{toml}\nerr: {err}");
    }

    // Session-level floor test: forward+run is faster than forward, release stops.
    let floor = Scenario::from_toml_str(r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 4.0
gravity = [0.0, -9.81, 0.0]
damping = 0.15
restitution = 0.2
friction = 0.5
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.12, min = 0.05, max = 0.2 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.15, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.88, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.12 }
"#).unwrap();
    let cfg = GameConfig::from_toml_str("[controls]\ntarget = 0\nmove_impulse = 1.5\n").unwrap();
    let run_once = |input: GameInput| -> (f32, [f32; 3]) {
        let mut sim = floor.build().unwrap();
        let mut session = GameSession::new(cfg.clone(), &floor).unwrap();
        let mut prev = [0.0_f32; 3];
        let mut last_actions = Vec::new();
        for _ in 0..10 {
            prev = sim.view()[0].position;
            last_actions = session.advance(&mut sim, input).unwrap().actions;
        }
        assert!(last_actions.iter().any(|a| matches!(a, EntityAction::SetVelocity { .. })));
        let pos = sim.view()[0].position;
        (pos[2] - prev[2], pos)
    };
    let (_, _) = run_once(fwd);
    // Compare total displacement over the same 10 steps from a fixed start.
    let travel = |input: GameInput| -> ([f32; 3], Vec<engine_core::EntityAction>, engine_core::Simulation) {
        let mut sim = floor.build().unwrap();
        let mut session = GameSession::new(cfg.clone(), &floor).unwrap();
        let mut last = Vec::new();
        for _ in 0..10 {
            last = session.advance(&mut sim, input).unwrap().actions;
        }
        let pos = sim.view()[0].position;
        (pos, last, sim)
    };
    let (normal_pos, _, _) = travel(fwd);
    let (run_pos, _, _) = travel(run_fwd);
    assert!(run_pos[2] > normal_pos[2] * 1.5, "run should travel ~1.8x: normal={} run={}", normal_pos[2], run_pos[2]);

    // Hold run, then release: brake action zeroes horizontal velocity and stays stopped.
    let mut sim = floor.build().unwrap();
    let mut session = GameSession::new(cfg.clone(), &floor).unwrap();
    for _ in 0..10 {
        session.advance(&mut sim, run_fwd).unwrap();
    }
    let before = sim.view()[0];
    let before_h = (before.velocity[0] * before.velocity[0] + before.velocity[2] * before.velocity[2]).sqrt();
    assert!(before_h > 1.5, "run velocity applied: {before_h}");
    let release = session.advance(&mut sim, GameInput::NONE).unwrap().actions;
    assert_eq!(release.len(), 1);
    assert!(matches!(release[0], EntityAction::SetVelocity { velocity, .. } if velocity[2] == 0.0));
    for _ in 0..12 {
        session.advance(&mut sim, GameInput::NONE).unwrap();
    }
    let after = sim.view()[0];
    let after_h = (after.velocity[0] * after.velocity[0] + after.velocity[2] * after.velocity[2]).sqrt();
    assert!(after_h < before_h * 0.25, "release stops player: before={before_h} after={after_h}");
}


#[test]
fn directional_push_composes_additively_with_walk_run_and_speed_cap() {
    use engine_core::EntityAction;
    let controls = GameConfig::from_toml_str("[controls]\ntarget = 0\nmove_impulse = 2.0\n")
        .unwrap()
        .controls;
    let fwd = GameInput::new(false, false, true, false, false);
    let back = GameInput::new(false, false, false, true, false);
    let push = [0.0, 0.0, 1.5];
    let map = |input: GameInput, surface: [f32; 3], cur: [f32; 3]| {
        map_continuous_input_with_surface(&controls, 0, cur, surface, input)
    };
    let set_vel = |acts: Vec<EntityAction>| match acts.as_slice() {
        [EntityAction::SetVelocity { velocity, .. }] => *velocity,
        other => panic!("expected one SetVelocity, got {other:?}"),
    };
    let close = |a: f32, b: f32| (a - b).abs() < 1.0e-5;

    // Zero surface velocity is exactly the existing no-push mapping.
    for input in [GameInput::NONE, fwd, back, fwd.with_run(true), back.with_run(true)] {
        assert_eq!(
            map(input, [0.0; 3], [0.0, -0.3, 0.7]),
            map_continuous_input(&controls, 0, [0.0, -0.3, 0.7], input)
        );
    }
    // Idle: carried by the surface alone (no input + push -> SetVelocity push).
    let idle = set_vel(map(GameInput::NONE, push, [0.0; 3]));
    assert!(close(idle[2], 1.5) && idle[0] == 0.0 && idle[1] == 0.0, "idle carried: {idle:?}");
    // Walk with the push: input + push = 2.0 + 1.5 = 3.5 (faster).
    let with = set_vel(map(fwd, push, [0.0; 3]));
    assert!(close(with[2], 3.5), "with-push faster: {with:?}");
    // Walk against the push: input - push = -2.0 + 1.5 = -0.5 (slowed net).
    let against = set_vel(map(back, push, [0.0; 3]));
    assert!(close(against[2], -0.5), "against-push slowed: {against:?}");
    // Shift-run against the push: -3.6 + 1.5 = -2.1 -> still advances in the
    // input direction (not pushed backward), heavily slowed vs run's 3.6.
    let run_against = set_vel(map(back.with_run(true), push, [0.0; 3]));
    assert!(close(run_against[2], -2.1), "run against push: {run_against:?}");
    assert!(
        run_against[2].abs() < 3.6 * 0.7 && run_against[2].abs() > 1.5,
        "run against push heavily slowed: {run_against:?}"
    );
    // Idle + jump on a push: vertical budget reserved, both actions emitted.
    let jump_only = GameInput { jump: true, ..GameInput::NONE };
    let jump_idle = map(jump_only, push, [0.0; 3]);
    assert_eq!(jump_idle.len(), 2, "jump + push actions: {jump_idle:?}");
    assert!(matches!(jump_idle[0], EntityAction::SetVelocity { .. }));
    assert!(matches!(jump_idle[1], EntityAction::Impulse { delta, .. } if close(delta[1], controls.jump_impulse)));

    // Speed cap: run + push stays capped at 9.0 (0.9 * MAX_ENTITY_SPEED).
    let fast = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 8.0\nrun_speed_multiplier = 1.8\n",
    )
    .unwrap()
    .controls;
    let capped = map_continuous_input_with_surface(&fast, 0, [0.0; 3], push, fwd.with_run(true));
    match capped.as_slice() {
        [EntityAction::SetVelocity { velocity, .. }] => {
            let speed = (velocity[0] * velocity[0]
                + velocity[1] * velocity[1]
                + velocity[2] * velocity[2])
                .sqrt();
            assert!(speed <= engine_core::MAX_ENTITY_SPEED * 0.9 + 1.0e-4, "cap: {speed}");
            assert!(close(speed, 9.0), "capped at 9.0: {speed}");
        }
        other => panic!("expected SetVelocity, got {other:?}"),
    }
    let capped_jump = map_continuous_input_with_surface(
        &fast,
        0,
        [0.0; 3],
        push,
        GameInput { jump: true, ..fwd.with_run(true) },
    );
    assert_eq!(capped_jump.len(), 2, "capped run+jump keeps jump: {capped_jump:?}");
    assert!(matches!(capped_jump[0], EntityAction::SetVelocity { velocity, .. }
        if (velocity[0] * velocity[0] + (velocity[1] + fast.jump_impulse) * (velocity[1] + fast.jump_impulse) + velocity[2] * velocity[2]).sqrt() <= engine_core::MAX_ENTITY_SPEED));

    // XY plane (top-down) uses surface X/Y the same additive way.
    let xy = GameConfig::from_toml_str("[controls]\ntarget = 0\nmove_impulse = 2.0\nmove_plane = \"xy\"\n")
        .unwrap()
        .controls;
    let left = GameInput::new(true, false, false, false, false);
    let acts = map_continuous_input_with_surface(&xy, 0, [0.0; 3], [1.5, 0.0, 0.0], left);
    match acts.as_slice() {
        [EntityAction::SetVelocity { velocity, .. }] => {
            assert!(close(velocity[0], -0.5) && velocity[1] == 0.0, "xy composition: {velocity:?}");
        }
        other => panic!("expected SetVelocity, got {other:?}"),
    }
}

const BELT_SCENARIO: &str = r#"
seed = 1
fixed_dt = 0.016666667
half_extent = 16.0
gravity = [0.0, -9.81, 0.0]
damping = 0.15
restitution = 0.2
friction = 0.5
substeps = 4
[kinds.player]
behavior = "physics"
shape = "capsule"
params = { size = { type = "f32", default = 0.12, min = 0.05, max = 0.2 }, speed = { type = "f32", default = 0.0, min = 0.0, max = 10.0 }, restitution = { type = "f32", default = 0.2, min = 0.0, max = 1.0 }, damping = { type = "f32", default = 0.15, min = 0.0, max = 10.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[kinds.belt]
behavior = "static"
shape = "box"
params = { size = { type = "f32", default = 0.1, min = 0.05, max = 1.0 }, restitution = { type = "f32", default = 0.0, min = 0.0, max = 1.0 }, friction = { type = "f32", default = 0.5, min = 0.0, max = 1.0 } }
[[entities]]
kind = "player"
position = [0.0, -1.88, 0.0]
velocity = [0.0, 0.0, 0.0]
params = { size = 0.12 }
[[entities]]
kind = "belt"
position = [0.0, -2.05, 0.0]
collider_boxes = [{ center = [0.0, 0.0, 0.0], half_extents = [6.0, 0.05, 12.0] }]
conveyor = { dir = "+z", speed = 1.5 }
"#;

fn belt_scenario(with_conveyor: bool) -> Scenario {
    let text = if with_conveyor {
        BELT_SCENARIO.to_string()
    } else {
        BELT_SCENARIO.replace("conveyor = { dir = \"+z\", speed = 1.5 }\n", "")
    };
    let sc = Scenario::from_toml_str(&text).unwrap();
    assert!(sc.validate().is_empty(), "{:?}", sc.validate());
    sc
}

#[test]
fn session_walks_runs_and_rides_directional_push_deterministically() {
    use engine_core::EntityAction;
    let belt = belt_scenario(true);
    let plain = belt_scenario(false);
    // Sanity: surface query reports +Z 1.5 only on the belt scenario.
    assert_eq!(belt.build().unwrap().surface_velocity_at(0), [0.0, 0.0, 1.5]);
    assert_eq!(plain.build().unwrap().surface_velocity_at(0), [0.0, 0.0, 0.0]);

    let cfg = GameConfig::from_toml_str("[controls]\ntarget = 0\nmove_impulse = 2.0\n").unwrap();
    let fwd = GameInput::new(false, false, true, false, false);
    let back = GameInput::new(false, false, false, true, false);
    let steps = 60usize;
    let travel = |scenario: &Scenario, input: GameInput| -> (f32, f32, engine_core::Simulation) {
        let mut sim = scenario.build().unwrap();
        let mut session = GameSession::new(cfg.clone(), scenario).unwrap();
        for _ in 0..steps {
            session.advance(&mut sim, input).unwrap();
        }
        let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
        (p.position[2], p.velocity[2], sim)
    };

    // Idle on the belt: carried along +Z at surface speed (~1.5 m/s).
    let (idle_z, _, _) = travel(&belt, GameInput::NONE);
    assert!(idle_z > 1.0 && idle_z < 1.6, "idle carried by belt: dz={idle_z}");
    // Walk with the push (forward): input 2.0 + push 1.5 -> faster than idle.
    let (with_z, _, _) = travel(&belt, fwd);
    assert!(with_z > idle_z * 1.6, "with-push faster: idle={idle_z} with={with_z}");
    assert!(with_z > 2.8 && with_z < 3.6, "with-push speed: dz={with_z}");
    // Walk against the push (back): -2.0 + 1.5 = -0.5 -> moves backward slowly.
    let (against_z, _, _) = travel(&belt, back);
    let (plain_back_z, _, _) = travel(&plain, back);
    assert!(against_z < 0.0, "walk against push still advances in input dir: dz={against_z}");
    assert!(
        against_z.abs() < plain_back_z.abs() * 0.45,
        "walk against push slowed vs plain walk: against={against_z} plain={plain_back_z}"
    );
    // Shift-run against the push: -3.6 + 1.5 = -2.1 -> advances slowly in the
    // input direction (never pushed backward), heavily slowed vs plain run.
    let (run_against_z, _, _) = travel(&belt, back.with_run(true));
    let (plain_run_z, _, _) = travel(&plain, back.with_run(true));
    assert!(run_against_z < 0.0, "run against push advances in input dir: dz={run_against_z}");
    assert!(
        run_against_z.abs() < plain_run_z.abs() * 0.75
            && run_against_z.abs() > plain_run_z.abs() * 0.4,
        "run against push heavily slowed: against={run_against_z} plain={plain_run_z}"
    );
    // Same run WITH the push is faster than plain run.
    let (run_with_z, _, _) = travel(&belt, fwd.with_run(true));
    let (plain_fwd_run_z, _, _) = travel(&plain, fwd.with_run(true));
    assert!(run_with_z > plain_fwd_run_z + 1.0, "run with push faster: with={run_with_z} plain={plain_fwd_run_z}");

    // Speed cap with surface push: run 8.0*1.8 + 1.5 capped at 9.0.
    let fast_cfg = GameConfig::from_toml_str(
        "[controls]\ntarget = 0\nmove_impulse = 8.0\nrun_speed_multiplier = 1.8\n",
    )
    .unwrap();
    let mut sim = belt.build().unwrap();
    let mut session = GameSession::new(fast_cfg, &belt).unwrap();
    let acts = session.advance(&mut sim, fwd.with_run(true)).unwrap().actions;
    assert!(acts.iter().any(|a| matches!(a, EntityAction::SetVelocity { .. })));
    let v = sim.view()[0].velocity;
    let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    assert!(speed <= engine_core::MAX_ENTITY_SPEED * 0.9 + 0.05, "pushed run capped: {speed}");

    // Deterministic: two sessions with the same scripted inputs match hashes.
    let script = [
        (GameInput::NONE, 20),
        (fwd, 20),
        (back, 20),
        (back.with_run(true), 20),
        (GameInput { jump: true, ..GameInput::NONE }, 1),
        (fwd.with_run(true), 20),
    ];
    let run_script = || -> Vec<u64> {
        let mut sim = belt.build().unwrap();
        let mut session = GameSession::new(cfg.clone(), &belt).unwrap();
        let mut hashes = Vec::new();
        for (input, n) in script {
            for _ in 0..n {
                session.advance(&mut sim, input).unwrap();
            }
            hashes.push(sim.state_hash());
        }
        hashes
    };
    assert_eq!(run_script(), run_script(), "push session deterministic");
}
