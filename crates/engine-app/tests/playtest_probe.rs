use engine_core::Scenario;
use engine_game::{GameInput, GameSession, GameStatus};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn setup(scenario_rel: &str) -> (Scenario, GameSession, engine_core::Simulation) {
    let root = root();
    let scenario = Scenario::load(root.join(scenario_rel)).expect("scenario");
    let sidecar = root.join(scenario_rel.replace(".toml", ".game.toml"));
    let session = GameSession::load(&sidecar, &scenario).expect("game session");
    let sim = scenario.build().expect("build");
    (scenario, session, sim)
}

fn player(sim: &engine_core::Simulation) -> (u64, [f32; 3], [f32; 3]) {
    let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
    (sim.tick(), p.position, p.velocity)
}

#[test]
fn probe_move_release_brakes_within_step() {
    let (_sc, mut session, mut sim) = setup("scenarios/game_demo.toml");
    let fwd_right = GameInput::new(false, true, true, false, false);
    let mut rows = Vec::new();
    for step in 0..=30u64 {
        let input = if step <= 19 { fwd_right } else { GameInput::NONE };
        let res = if step > 0 {
            Some(session.advance(&mut sim, input).unwrap())
        } else {
            None
        };
        let (tick, p, v) = player(&sim);
        if [18, 19, 20, 21, 22, 25, 30].contains(&tick) {
            rows.push((tick, p, v, res.map(|r| r.actions.len()).unwrap_or(0)));
        }
    }
    for (t, p, v, na) in &rows {
        println!("move_release tick={t} p=({:.3},{:.3}) v=({:.3},{:.3}) n_actions={na}", p[0], p[2], v[0], v[2]);
    }
    // Release at step 20: horizontal velocity zero right away (brake action).
    let (_, p20, v20, n20) = rows.iter().find(|r| r.0 == 20).unwrap();
    println!("release step20 p=({:.3},{:.3}) v=({:.3},{:.3}) actions={n20}", p20[0], p20[2], v20[0], v20[2]);
    assert!(v20[0].abs() < 1e-6 && v20[2].abs() < 1e-6, "release must brake within one step");
    assert_eq!(*n20, 1);
}

#[test]
fn probe_jump_airjump_rapid_and_crate() {
    let (_sc, mut session, mut sim) = setup("scenarios/game_demo.toml");
    let jump = GameInput::new(false, false, false, false, true);
    let none = GameInput::NONE;
    // Settle onto the floor (player spawns slightly above it), then jump at 22,
    // release at 24, and air-press again at 35 while airborne.
    let mut apex = (0u64, f32::NEG_INFINITY);
    let mut rest_y = 0.0;
    let mut landed = None;
    let mut first_y = 0.0;
    for step in 0..=120u64 {
        let input = match step {
            22 | 23 => jump,
            35 => jump,
            _ => none,
        };
        if step == 35 {
            let res = session.advance(&mut sim, input).unwrap();
            let (tick, p, v) = player(&sim);
            println!("air press tick={tick} y={:.3} vy={:.3} actions={}", p[1], v[1], res.actions.len());
            assert_eq!(res.actions.len(), 0, "air jump press must be ignored");
        } else if step > 0 {
            session.advance(&mut sim, input).unwrap();
        }
        let (tick, p, _v) = player(&sim);
        if tick == 1 {
            first_y = p[1];
        }
        if step == 20 {
            rest_y = p[1];
            println!("settled tick={tick} y={:.4}", p[1]);
        }
        if p[1] > apex.1 {
            apex = (tick, p[1]);
        }
        if step > 40 && landed.is_none() && p[1] <= rest_y + 0.01 {
            landed = Some(tick);
        }
    }
    println!(
        "jump first_y={:.3} rest_y={:.3} apex tick={} y={:.3} rise_from_rest={:.3} landed_tick={:?}",
        first_y, rest_y, apex.0, apex.1, apex.1 - rest_y, landed
    );
    assert!(apex.1 - rest_y > 0.5, "jump should rise well above rest height");
    assert!(landed.is_some(), "player should land back on the floor");
    // Air jump rejected: pressing jump mid-air later in the same jump.
    let (_sc2, mut s2, mut sim2) = setup("scenarios/game_demo.toml");
    for step in 1..=70u64 {
        let input = match step {
            22 | 23 => jump,
            36 => jump,
            _ => none,
        };
        let res = s2.advance(&mut sim2, input).unwrap();
        let (_, p, v) = player(&sim2);
        if step == 36 {
            println!("air-jump tick={} y={:.3} vy_after={:.3} actions={}", sim2.tick(), p[1], v[1], res.actions.len());
            assert_eq!(res.actions.len(), 0, "air jump at apex must be rejected");
        }
    }

    // Rapid press every 2 steps starting at 2.
    let (_sc, mut session, mut sim) = setup("scenarios/game_demo.toml");
    let mut errors = 0;
    let mut jump_actions = 0;
    for step in 1..=60u64 {
        let input = if step >= 2 && (step - 2) % 2 == 0 { jump } else { none };
        match session.advance(&mut sim, input) {
            Ok(res) => {
                jump_actions += res
                    .actions
                    .iter()
                    .filter(|a| matches!(a, engine_core::EntityAction::Impulse { .. }))
                    .count();
            }
            Err(e) => {
                errors += 1;
                println!("rapid error step {step}: {e}");
            }
        }
    }
    let (tick, p, v) = player(&sim);
    println!("rapid_jumps errors={errors} impulse_actions_total={jump_actions} final tick={tick} p=({:.3},{:.3}) v=({:.3},{:.3})", p[0], p[1], v[0], v[1]);
    assert_eq!(errors, 0, "rapid jump presses must never error");
    assert!((1..=3).contains(&jump_actions), "only grounded jumps fire: {jump_actions}");
}

#[test]
fn probe_stairs_hold_forward_wins_at_150() {
    let (_sc, mut session, mut sim) = setup("scenarios/stairs_test.toml");
    let fwd = GameInput::new(false, false, true, false, false);
    let mut win = None;
    for step in 1..=200u64 {
        let _ = session.advance(&mut sim, fwd).unwrap();
        if session.status() != GameStatus::Running {
            let (_, p, v) = player(&sim);
            win = Some((step, session.status(), sim.tick(), p, v));
            break;
        }
    }
    let (step, status, tick, p, v) = win.expect("stairs climb should win");
    println!("stairs win step={step} status={status:?} tick={tick} p=({:.3},{:.3},{:.3}) v=({:.2},{:.2},{:.2})", p[0], p[1], p[2], v[0], v[1], v[2]);
    assert_eq!(status, GameStatus::Won);
    assert!(tick <= 200 && tick > 0, "won within the run: {tick}");
}

#[test]
fn probe_box_and_ramp_collision_and_crate_landing() {
    // Layout-independent crate landing: drop the player directly above an
    // explicit crate from the loaded scenario and verify they come to rest on
    // its top (center y = crate bottom + 2*size + player half-height 0.24).
    let root = root();
    let mut sc = Scenario::load(root.join("scenarios/game_demo.toml")).expect("scenario");
    let sidecar = root.join("scenarios/game_demo.game.toml");
    let crate_idx = sc
        .entities
        .iter()
        .position(|e| e.kind == "crate")
        .expect("crate entity");
    let cpos = sc.entities[crate_idx].position;
    let csize = sc.entities[crate_idx]
        .params
        .get("size")
        .copied()
        .or_else(|| {
            sc.effective_kinds()
                .get("crate")
                .and_then(|k| k.params.get("size"))
                .map(|p| p.default)
        })
        .unwrap_or(0.3);
    let player_start = [cpos[0], cpos[1] + csize + 0.9, cpos[2]];
    sc.entities[0].position = player_start;
    let mut session = GameSession::load(&sidecar, &sc).expect("game session");
    let mut sim = sc.build().expect("build");
    for _ in 0..160 {
        session.advance(&mut sim, GameInput::NONE).unwrap();
    }
    let (_, p, v) = player(&sim);
    let expect_y = cpos[1] + csize + 0.24;
    println!("crate landing p=({:.3},{:.3},{:.3}) v=({:.2},{:.2}) expect_y={:.3}", p[0], p[1], p[2], v[1], v[2], expect_y);
    assert!((p[1] - expect_y).abs() < 0.03, "player rests on crate top: y={} expect={}", p[1], expect_y);
    assert!(v[1].abs() < 0.2, "settled: vy={}", v[1]);
    // Box/ramp paths stay collision-safe: a short forward+right walk ends on
    // the floor and never tunnels through y.
    let (_sc, mut session, mut sim) = setup("scenarios/game_demo.toml");
    let fwd_right = GameInput::new(false, true, true, false, false);
    // Floor top derived from the scenario crate sitting on it (floor height
    // moved to y=-16 in the enlarged world; no hardcoded old floor).
    let floor_top = cpos[1] - csize;
    let mut min_y = f32::INFINITY;
    for _ in 0..60 {
        session.advance(&mut sim, fwd_right).unwrap();
        let (_, p, _) = player(&sim);
        min_y = min_y.min(p[1]);
    }
    let (_, pf, _) = player(&sim);
    assert!(min_y > floor_top + 0.2, "never tunnels through the floor: {min_y} floor {floor_top}");
    assert!(pf[1] >= floor_top + 0.2, "player stays on/above the floor: {} floor {floor_top}", pf[1]);
    assert!(pf[0].is_finite() && pf[2].is_finite());
}

#[test]
fn probe_player_at_room_door_toggles_interact_door() {
    let root = root();
    let mut scenario = Scenario::load(root.join("scenarios/game_demo.toml")).unwrap();
    scenario.entities[0].position = [-6.5, -15.6, 1.1];
    let sidecar = root.join("scenarios/game_demo.game.toml");
    let mut session = GameSession::load(&sidecar, &scenario).unwrap();
    let mut sim = scenario.build().unwrap();
    let door_id = 17u32;
    assert!(sim.is_interact_door(door_id), "door 17 interactive; ids {:?}", sim.interact_door_ids());
    let mut grab = GameInput::NONE;
    grab.grab = true;
    for step in 1..=60u64 {
        let input = if step == 20 { grab } else { GameInput::NONE };
        session.advance(&mut sim, input).unwrap();
    }
    let (_, p, _) = player(&sim);
    println!("player at {p:?}");
    println!("door target {:?} progress {:?}", sim.interact_door_target(door_id), sim.door_progress(door_id));
    assert!(sim.door_progress(door_id).unwrap() > 0.9, "door should open from grab edge in reach");
}
