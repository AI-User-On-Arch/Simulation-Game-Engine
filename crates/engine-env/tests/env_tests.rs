use engine_core::DeterministicRng;
use engine_env::{
    Action, EngineEnv, EnvConfig, OBS_HEADER_FIELDS, OBS_HEADER_LEN, OBS_PARTICLE_FIELDS,
    OBS_PER_PARTICLE, observation_dim,
};

fn test_config(seed: u64) -> EnvConfig {
    EnvConfig {
        seed,
        particle_count: 64,
        fixed_dt: 1.0 / 60.0,
        episode_steps: 600,
        max_steps_per_action: 4,
    }
}

/// Deterministic action sequence shared by envs under test.
fn action_for(rng: &mut DeterministicRng, max: u32) -> Action {
    Action::new((rng.next_u64() % (max as u64 + 1)) as u32)
}

#[test]
fn same_seed_same_actions_identical_state_hash() {
    let cfg = test_config(7);
    let mut a = EngineEnv::new(cfg.clone());
    let mut b = EngineEnv::new(cfg.clone());
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(
        a.observation_checksum(),
        b.observation_checksum(),
        "initial observation checksums differ"
    );

    let mut rng_a = DeterministicRng::new(0xABCD);
    let mut rng_b = DeterministicRng::new(0xABCD);
    for step in 0..500u64 {
        let act_a = action_for(&mut rng_a, cfg.max_steps_per_action);
        let act_b = action_for(&mut rng_b, cfg.max_steps_per_action);
        assert_eq!(act_a, act_b);
        let obs_a = a.step(act_a);
        let obs_b = b.step(act_b);
        assert_eq!(obs_a, obs_b, "observations diverged at step {step}");
        assert_eq!(
            a.state_hash(),
            b.state_hash(),
            "state hash diverged at step {step}"
        );
        assert_eq!(
            a.observation_checksum(),
            b.observation_checksum(),
            "observation checksum diverged at step {step}"
        );
    }
    assert_eq!(a.snapshot(), b.snapshot());
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
fn different_seed_diverges() {
    let mut a = EngineEnv::new(test_config(1));
    let mut b = EngineEnv::new(test_config(2));
    assert_ne!(a.state_hash(), b.state_hash());
    assert_ne!(a.observation_checksum(), b.observation_checksum());

    let mut rng = DeterministicRng::new(99);
    for _ in 0..100 {
        let act = action_for(&mut rng, 4);
        a.step(act);
        b.step(act);
    }
    assert_ne!(a.state_hash(), b.state_hash());
    assert_ne!(a.observation_checksum(), b.observation_checksum());
}

#[test]
fn reset_restores_initial_state() {
    let seed = 99;
    let mut env = EngineEnv::new(test_config(seed));
    let initial_hash = env.state_hash();
    let initial_obs = env.observe();
    let initial_checksum = env.observation_checksum();

    let mut rng = DeterministicRng::new(5);
    for _ in 0..123 {
        env.step(action_for(&mut rng, 4));
    }
    assert_ne!(env.state_hash(), initial_hash);
    assert!(env.episode_step() > 0);

    env.reset(seed);
    assert_eq!(env.episode_step(), 0);
    assert!(!env.is_done());
    assert_eq!(env.state_hash(), initial_hash);
    assert_eq!(env.observation_checksum(), initial_checksum);
    assert_eq!(env.observe(), initial_obs);

    // Reset to another seed, then back: same initial state again.
    env.reset(1234);
    assert_ne!(env.state_hash(), initial_hash);
    env.reset(seed);
    assert_eq!(env.state_hash(), initial_hash);
    assert_eq!(env.observe(), initial_obs);
}

#[test]
fn observation_shape_is_stable() {
    let cfg = test_config(11);
    let n = cfg.particle_count as usize;
    let expected_dim = OBS_HEADER_LEN + OBS_PER_PARTICLE * n;
    assert_eq!(observation_dim(n), expected_dim);

    let mut env = EngineEnv::new(cfg.clone());
    assert_eq!(env.observation_dim(), expected_dim);

    let check = |env: &EngineEnv, label: &str| {
        let obs = env.observe();
        assert_eq!(obs.particle_count, n, "{label}: particle count");
        assert_eq!(obs.particles.len(), n, "{label}: particles len");
        assert_eq!(obs.dim(), expected_dim, "{label}: dim");
        let vec = obs.to_vector();
        assert_eq!(vec.len(), expected_dim, "{label}: vector len");
        assert_eq!(
            env.observation_vector().len(),
            expected_dim,
            "{label}: env vector len"
        );
        for (i, p) in obs.particles.iter().enumerate() {
            assert_eq!(p.id as usize, i, "{label}: particle order");
            assert!(p.position.iter().all(|c| c.is_finite()));
            assert!(p.velocity.iter().all(|c| c.is_finite()));
        }
        assert!(vec.iter().all(|v| v.is_finite()), "{label}: non-finite");

        // Serde roundtrip of the observation (TOML).
        let text = toml::to_string(&obs).expect("serialize observation");
        let back: engine_env::Observation = toml::from_str(&text).expect("deserialize observation");
        assert_eq!(back.particle_count, obs.particle_count);
        assert_eq!(back.episode_step, obs.episode_step);
        assert_eq!(back.sim_tick, obs.sim_tick);
        assert_eq!(back.done, obs.done);
        assert_eq!(back.particles.len(), obs.particles.len());
        assert_eq!(back.to_vector().len(), expected_dim);
    };

    check(&env, "initial");
    let mut rng = DeterministicRng::new(2024);
    for i in 0..25 {
        env.step(action_for(&mut rng, cfg.max_steps_per_action));
        check(&env, &format!("step {i}"));
    }
    env.reset(777);
    check(&env, "after reset");
}

#[test]
fn episode_done_stops_stepping() {
    let mut cfg = test_config(3);
    cfg.episode_steps = 10;
    let mut env = EngineEnv::new(cfg);

    assert!(!env.is_done());
    // Hold actions still count env steps.
    for step in 1..=10u64 {
        let obs = env.step(Action::STEP);
        assert_eq!(obs.episode_step, step);
        assert_eq!(env.episode_step(), step);
        assert_eq!(obs.done, step == 10);
        assert_eq!(env.is_done(), step == 10);
    }
    let tick_at_done = env.sim().tick();
    let hash_at_done = env.state_hash();
    let obs_after_done = env.step(Action::new(4));
    assert_eq!(env.state_hash(), hash_at_done, "stepped after done");
    assert_eq!(env.sim().tick(), tick_at_done);
    assert_eq!(obs_after_done.episode_step, 10);
    assert!(obs_after_done.done);

    env.reset(3);
    assert!(!env.is_done());
    assert_eq!(env.episode_step(), 0);
    assert_eq!(env.sim().tick(), 0);
}

#[test]
fn hold_and_action_clamping() {
    let mut cfg = test_config(21);
    cfg.max_steps_per_action = 4;
    let mut env = EngineEnv::new(cfg);

    let hash0 = env.state_hash();
    let obs = env.step(Action::HOLD);
    assert_eq!(env.state_hash(), hash0, "hold changed simulation state");
    assert_eq!(env.sim().tick(), 0);
    assert_eq!(obs.episode_step, 1);
    assert_eq!(obs.done, false);

    // Oversized action is clamped to max_steps_per_action.
    env.step(Action::new(999));
    assert_eq!(env.sim().tick(), 4);
    assert_eq!(env.last_action(), Action::new(4));
}

#[test]
fn config_parses_from_toml_and_is_sanitized() {
    let cfg = EnvConfig::from_toml_str(
        r#"
        seed = 123
        particle_count = 128
        fixed_dt = 0.008333333
        episode_steps = 0
        max_steps_per_action = 6
        "#,
    )
    .unwrap();
    assert_eq!(cfg.seed, 123);
    assert_eq!(cfg.particle_count, 128);
    assert_eq!(cfg.max_steps_per_action, 6);
    let env = EngineEnv::new(cfg);
    assert_eq!(env.config().episode_steps, 1);
    assert_eq!(env.sim().config().particle_count, 128);
}

// --- Scenario-backed env ----------------------------------------------------

const TEST_SCENARIO: &str = r#"
seed = 42
fixed_dt = 0.016666667
half_extent = 10.0

[[entities]]
kind = "particle"
position = [1.0, 2.0, 3.0]
params = { speed = 1.2 }

[[spawn]]
kind = "particle"
count = 5
distribution = "uniform"
region = { type = "box", min = [-2.0, -2.0, -2.0], max = [2.0, 2.0, 2.0] }
overrides = { size = 0.05 }
"#;

#[test]
fn scenario_env_is_deterministic_and_reset_restores() {
    let cfg = EnvConfig {
        episode_steps: 100,
        max_steps_per_action: 4,
        ..EnvConfig::default()
    };
    let mut a = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg.clone()).unwrap();
    let mut b = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg.clone()).unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.observation_checksum(), b.observation_checksum());
    assert_eq!(a.observe().particle_count, 6, "1 explicit + 5 spawned");
    assert_eq!(a.config().seed, 42);
    assert!((a.config().fixed_dt - 0.016666667).abs() < 1.0e-6);

    let initial_hash = a.state_hash();
    let initial_obs = a.observe();
    let mut rng_a = DeterministicRng::new(0xBEEF);
    let mut rng_b = DeterministicRng::new(0xBEEF);
    for _ in 0..80 {
        let act = Action::new((rng_a.next_u64() % 5) as u32);
        let act_b = Action::new((rng_b.next_u64() % 5) as u32);
        let oa = a.step(act);
        let ob = b.step(act_b);
        assert_eq!(oa, ob);
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(a.observation_checksum(), b.observation_checksum());
    }
    assert_ne!(a.state_hash(), initial_hash);

    a.reset(42);
    b.reset(42);
    assert_eq!(a.state_hash(), initial_hash);
    assert_eq!(a.observe(), initial_obs);
    assert_eq!(a.episode_step(), 0);
    assert!(!a.is_done());

    // A different seed re-expands spawn RNG / random directions deterministically.
    a.reset(7);
    assert_ne!(a.state_hash(), initial_hash);
    let h7 = a.state_hash();
    a.reset(42);
    assert_eq!(a.state_hash(), initial_hash);
    a.reset(7);
    assert_eq!(a.state_hash(), h7);
    assert_eq!(a.config().seed, 7);
    assert_eq!(a.scenario().unwrap().seed, 7);
}

#[test]
fn scenario_env_loads_from_path_and_matches_inline() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenarios/demo.toml");
    let env = EngineEnv::from_scenario_path(&path).unwrap();
    assert_eq!(env.scenario().unwrap().seed, 41);
    assert_eq!(env.observe().particle_count, 256);
    let sc = engine_env::Scenario::load(&path).unwrap();
    let env2 = EngineEnv::from_scenario(sc).unwrap();
    assert_eq!(env.state_hash(), env2.state_hash());
    assert_eq!(env.observation_checksum(), env2.observation_checksum());
}

#[test]
fn scenario_env_episode_and_action_behavior() {
    let cfg = EnvConfig {
        episode_steps: 5,
        max_steps_per_action: 3,
        ..EnvConfig::default()
    };
    let mut env = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg).unwrap();
    let h0 = env.state_hash();
    env.step(Action::HOLD);
    assert_eq!(env.state_hash(), h0, "hold changed state");
    assert_eq!(env.sim().tick(), 0);
    assert_eq!(env.episode_step(), 1);

    env.step(Action::new(99));
    assert_eq!(env.sim().tick(), 3, "action clamped to max_steps_per_action");
    assert_eq!(env.last_action(), Action::new(3));

    for _ in 0..3 {
        env.step(Action::STEP);
    }
    assert!(env.is_done());
    assert_eq!(env.episode_step(), 5);
    let h_done = env.state_hash();
    env.step(Action::new(3));
    assert_eq!(env.state_hash(), h_done, "stepped after done");
}

#[test]
fn scenario_errors_are_returned() {
    assert!(EngineEnv::from_scenario_str("bogus_key = 1\n").is_err());
    assert!(EngineEnv::from_scenario_str("fixed_dt = 2.0\n").is_err());
    assert!(EngineEnv::from_scenario_str(
        "[[entities]]\nkind = \"missing\"\nposition = [0.0, 0.0, 0.0]\n"
    )
    .is_err());
}

#[test]
fn description_is_generated_from_live_env() {
    let env = EngineEnv::new(test_config(11));
    let desc = env.description();
    assert_eq!(desc.env, "engine-env");
    assert_eq!(desc.observation.header_len, OBS_HEADER_LEN);
    assert_eq!(desc.observation.header_fields, OBS_HEADER_FIELDS.to_vec());
    assert_eq!(desc.observation.per_entity_len, OBS_PER_PARTICLE);
    assert_eq!(
        desc.observation.per_entity_fields,
        OBS_PARTICLE_FIELDS.to_vec()
    );
    let obs = env.observe();
    assert_eq!(desc.observation.flat_dim, obs.to_vector().len());
    assert_eq!(desc.observation.flat_dim, env.observation_dim());
    assert_eq!(desc.observation.entity_count, obs.particles.len());
    assert!(!desc.observation.position_bound.is_empty());
    assert!(!desc.observation.checksum.is_empty());
    assert_eq!(desc.action.fields, engine_env::ACTION_FIELDS.to_vec());
    assert_eq!(desc.action.advance_steps_min, 0);
    assert_eq!(desc.action.advance_steps_max, env.config().max_steps_per_action);
    assert_eq!(desc.action.default_advance_steps, Action::default().advance_steps);
    assert_eq!(desc.action.hold_advance_steps, 0);
    assert_eq!(desc.episode.episode_steps, env.config().episode_steps);
    assert_eq!(desc.episode.done_after_steps, env.config().episode_steps);
    assert_eq!(desc.determinism.seed, 11);
    assert_eq!(desc.determinism.fixed_dt, env.sim().config().fixed_dt);
    assert!(desc.scenario.is_none());

    let toml_text = env.description_toml().unwrap();
    for needle in [
        "episode_step",
        "sim_tick",
        "mean_speed",
        "max_speed",
        "advance_steps",
        "vx",
        "size",
        "speed",
    ] {
        assert!(toml_text.contains(needle), "missing {needle} in TOML description");
    }
    let parsed: engine_env::EnvDescription = toml::from_str(&toml_text).unwrap();
    assert_eq!(parsed, desc);
    let text = env.description_text();
    assert!(text.contains("observation.header_fields = episode_step,sim_tick,time,mean_speed,max_speed"));
    assert!(text.contains("action.fields = advance_steps"));
    assert!(text.contains("scenario.present = false"));
}

#[test]
fn scenario_description_reports_scenario_details() {
    let cfg = EnvConfig {
        episode_steps: 25,
        max_steps_per_action: 2,
        ..EnvConfig::default()
    };
    let env = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg).unwrap();
    let desc = env.description();
    let sc = desc.scenario.as_ref().expect("scenario summary present");
    assert_eq!(sc.seed, 42);
    assert_eq!(sc.explicit_entities, 1);
    assert_eq!(sc.spawn_rules, 1);
    assert_eq!(sc.entity_count, 6);
    assert_eq!(sc.half_extent, 10.0);
    assert_eq!(desc.observation.entity_count, 6);
    assert_eq!(desc.episode.episode_steps, 25);
    assert_eq!(desc.action.advance_steps_max, 2);
    let particle = sc.kinds.get("particle").expect("built-in particle kind");
    assert_eq!(particle.behavior, "bounce");
    assert!(particle.params.contains_key("size"));
    assert!(particle.params.contains_key("speed"));
    let text = env.description_text();
    assert!(text.contains("scenario.present = true"));
    assert!(text.contains("scenario.entity_count = 6"));
    assert!(text.contains("scenario.kind.particle.behavior = bounce"));
    let round: engine_env::EnvDescription =
        toml::from_str(&env.description_toml().unwrap()).unwrap();
    assert_eq!(round, desc);
}

// --- Per-entity action space ------------------------------------------------

#[test]
fn entity_actions_change_state_and_are_deterministic() {
    let cfg = test_config(7);
    let mut a = EngineEnv::new(cfg.clone());
    let mut b = EngineEnv::new(cfg);
    let h0 = a.state_hash();

    let actions = [
        Action::with_entity_action(
            2,
            engine_env::EntityAction::Impulse {
                entity: 0,
                delta: [0.5, 0.0, -0.25],
            },
        ),
        Action::with_entity_action(
            1,
            engine_env::EntityAction::SetVelocityComponent {
                entity: 1,
                axis: engine_env::Axis::Y,
                value: 0.75,
            },
        ),
        Action::with_entity_action(
            1,
            engine_env::EntityAction::SetSize {
                entity: 2,
                size: 0.08,
            },
        ),
        Action::with_entity_action(
            3,
            engine_env::EntityAction::SetSpeed {
                entity: 3,
                speed: 2.0,
            },
        ),
        Action::with_entity_action(
            1,
            engine_env::EntityAction::SetVelocity {
                entity: 4,
                velocity: [0.1, 0.2, 0.3],
            },
        ),
    ];

    let before0 = a.observe();
    let obs = a.step(actions[0]);
    let obs_b0 = b.step(actions[0]);
    assert_eq!(obs, obs_b0);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_ne!(a.state_hash(), h0, "entity action must change state hash");
    assert_eq!(a.sim().tick(), 2);
    assert_eq!(obs.episode_step, 1);
    let v0 = obs.particles[0].velocity;
    assert!((v0[0] - (before0.particles[0].velocity[0] + 0.5)).abs() < 1.0e-6);
    assert!((v0[2] - (before0.particles[0].velocity[2] - 0.25)).abs() < 1.0e-6);
    assert_eq!(a.last_action(), actions[0]);
    assert!(a.last_error().is_none());

    let mut expected_hash = a.state_hash();
    for action in &actions[1..] {
        let oa = a.step(*action);
        let ob = b.step(*action);
        assert_eq!(oa, ob);
        assert_eq!(a.state_hash(), b.state_hash());
        assert_ne!(a.state_hash(), expected_hash);
        expected_hash = a.state_hash();
    }
    assert_eq!(a.snapshot(), b.snapshot());
    // Overrides landed on the live view.
    assert_eq!(a.observe().particles[1].velocity[1], 0.75);
    assert_eq!(a.observe().particles[2].size, 0.08);
    assert!((a.observe().particles[3].speed - 2.0).abs() < 1.0e-5);
    assert_eq!(a.observe().particles[4].velocity, [0.1, 0.2, 0.3]);

    // Replay from reset with the same actions gives the same final hash.
    a.reset(7);
    assert_eq!(a.state_hash(), h0);
    let mut replay_hash = h0;
    for action in &actions {
        a.step(*action);
        replay_hash = a.state_hash();
    }
    assert_eq!(replay_hash, expected_hash);
    assert_eq!(b.state_hash(), expected_hash);
    assert_eq!(a.snapshot(), b.snapshot());
}

#[test]
fn scenario_env_entity_action_and_description_lists_action_space() {
    let cfg = EnvConfig {
        episode_steps: 100,
        max_steps_per_action: 4,
        ..EnvConfig::default()
    };
    let mut a = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg.clone()).unwrap();
    let mut b = EngineEnv::from_scenario_str_with_config(TEST_SCENARIO, cfg).unwrap();
    assert_eq!(a.observe().particles.len(), 6);
    let h0 = a.state_hash();
    let action = Action::with_entity_action(
        1,
        engine_env::EntityAction::SetSize {
            entity: 0,
            size: 0.09,
        },
    );
    let oa = a.step(action);
    let ob = b.step(action);
    assert_eq!(oa, ob);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_ne!(a.state_hash(), h0);
    assert_eq!(oa.particles[0].size, 0.09);
    a.reset(42);
    assert_eq!(a.state_hash(), h0);
    let oa2 = a.step(action);
    assert_eq!(oa2, oa);
    assert_eq!(a.state_hash(), b.state_hash());

    let desc = a.description();
    assert_eq!(engine_env::ACTION_FIELDS, ["advance_steps", "entity_action"]);
    assert_eq!(desc.action.fields, engine_env::ACTION_FIELDS.to_vec());
    assert!(desc.action.per_entity_controls_available);
    assert_eq!(
        desc.action.entity_action_variants,
        engine_env::ENTITY_ACTION_VARIANTS.to_vec()
    );
    assert_eq!(
        desc.action.entity_action_variants,
        vec![
            "impulse",
            "set_velocity",
            "set_velocity_component",
            "set_size",
            "set_speed"
        ]
    );
    assert!(desc.action.semantics.contains("entity_action"));
    assert!(desc.action.entity_action_bounds.contains("0.005..=0.25"));
    assert!(desc.action.entity_action_bounds.contains("0..=10"));
    assert!(desc
        .action
        .entity_action_apply_order
        .contains("before advance_steps"));
    assert!(desc.action.invalid_action_behavior.contains("try_step"));
    let toml_text = a.description_toml().unwrap();
    for needle in [
        "entity_action_variants",
        "impulse",
        "set_velocity_component",
        "set_size",
        "set_speed",
        "entity_action_bounds",
        "invalid_action_behavior",
    ] {
        assert!(toml_text.contains(needle), "TOML description missing {needle}");
    }
    let round: engine_env::EnvDescription = toml::from_str(&toml_text).unwrap();
    assert_eq!(round, desc);
    let text = a.description_text();
    assert!(text.contains(
        "action.entity_action_variants = impulse,set_velocity,set_velocity_component,set_size,set_speed"
    ));
    assert!(text.contains("action.per_entity_controls_available = true"));
}

#[test]
fn invalid_entity_action_handling_is_sane() {
    let cfg = test_config(9);
    let mut env = EngineEnv::new(cfg.clone());
    let obs0 = env.observe();
    let obs0_hash = env.state_hash();

    let bad_entity = Action::with_entity_action(
        3,
        engine_env::EntityAction::Impulse {
            entity: 999,
            delta: [1.0, 0.0, 0.0],
        },
    );
    let err = env.try_step(bad_entity).unwrap_err();
    assert_eq!(err.entity, Some(999));
    assert_eq!(err.field, "entity");
    assert!(err.message.contains("unknown entity id 999"), "{err}");
    // try_step leaves all state and counters unchanged.
    assert_eq!(env.state_hash(), obs0_hash);
    assert_eq!(env.observe(), obs0);
    assert_eq!(env.episode_step(), 0);
    assert_eq!(env.sim().tick(), 0);
    assert_eq!(env.last_error(), None);

    // The infallible wrapper records the error and returns the unchanged observation.
    let obs_after_bad = env.step(bad_entity);
    assert_eq!(obs_after_bad, obs0);
    assert_eq!(env.state_hash(), obs0_hash);
    assert_eq!(env.episode_step(), 0);
    assert_eq!(env.sim().tick(), 0);
    let e = env.last_error().expect("error recorded by step");
    assert_eq!(e.entity, Some(999));
    assert_eq!(env.last_action(), Action::HOLD, "last_action not updated on error");

    // Value validation error is also sane and leaves state unchanged.
    let bad_size = Action::with_entity_action(
        1,
        engine_env::EntityAction::SetSize {
            entity: 0,
            size: 9.0,
        },
    );
    let err = env.try_step(bad_size).unwrap_err();
    assert_eq!(err.field, "size");
    assert!(err.message.contains("out of range"), "{err}");
    assert_eq!(env.state_hash(), obs0_hash);
    assert_eq!(env.episode_step(), 0);
    let _ = env.step(bad_size);
    assert_eq!(env.state_hash(), obs0_hash);
    assert!(env.last_error().unwrap().message.contains("out of range"));

    // A valid step clears the recorded error; clamping still applies to advance_steps
    // while preserving the entity action.
    let ok_action = Action::with_entity_action(
        999,
        engine_env::EntityAction::SetSize {
            entity: 0,
            size: 0.09,
        },
    );
    let obs = env.step(ok_action);
    assert!(env.last_error().is_none());
    assert_eq!(env.episode_step(), 1);
    assert_eq!(env.sim().tick(), cfg.max_steps_per_action as u64);
    assert_eq!(obs.particles[0].size, 0.09);
    assert_eq!(env.last_action().advance_steps, cfg.max_steps_per_action);
    assert!(env.last_action().entity_action.is_some());
    assert_ne!(env.state_hash(), obs0_hash);

    // After done, invalid actions are a no-op observation (no panic, no error).
    let mut short = EnvConfig {
        episode_steps: 1,
        max_steps_per_action: 2,
        ..test_config(3)
    };
    short.episode_steps = 1;
    let mut done_env = EngineEnv::new(short);
    done_env.step(Action::STEP);
    assert!(done_env.is_done());
    let h_done = done_env.state_hash();
    let after = done_env.try_step(bad_entity).unwrap();
    assert!(after.done);
    assert_eq!(done_env.state_hash(), h_done);
    assert!(done_env.last_error().is_none());
}

#[test]
fn action_toml_backcompat_and_entity_action_round_trip() {
    // Old action TOML without entity_action still parses; optional field omitted.
    let old: Action = toml::from_str("advance_steps = 2").unwrap();
    assert_eq!(old, Action::new(2));
    assert!(old.entity_action.is_none());
    assert_eq!(toml::to_string(&old).unwrap().trim(), "advance_steps = 2");

    let act = Action::with_entity_action(
        1,
        engine_env::EntityAction::Impulse {
            entity: 3,
            delta: [0.1, -0.2, 0.3],
        },
    );
    let text = toml::to_string(&act).unwrap();
    assert!(text.contains("entity_action"), "{text}");
    assert!(text.contains("impulse"), "{text}");
    let back: Action = toml::from_str(&text).unwrap();
    assert_eq!(back, act);
    assert_eq!(
        Action::new(5).and_entity_action(engine_env::EntityAction::SetSpeed {
            entity: 0,
            speed: 1.5
        }),
        Action::with_entity_action(5, engine_env::EntityAction::SetSpeed {
            entity: 0,
            speed: 1.5
        })
    );
}
