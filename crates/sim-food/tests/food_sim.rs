//! Integration tests for TOML loading, process conversion, determinism and
//! mass conservation of the `sim-food` domain crate.

use sim_food::{Composition, EquipmentKind, FoodSim};

const RES: &str = include_str!("../data/resources.toml");
const PROCS: &str = include_str!("../data/processes.toml");
const SCEN: &str = include_str!("../data/scenarios/soy_press.toml");

#[test]
fn toml_files_load_from_disk_and_embedded() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let resources = sim_food::ResourceCatalog::from_file(root.join("resources.toml")).unwrap();
    let processes =
        sim_food::ProcessCatalog::from_file(root.join("processes.toml"), &resources).unwrap();
    let scenario = sim_food::ScenarioDef::from_file(root.join("scenarios/soy_press.toml")).unwrap();
    scenario.validate(&resources, &processes).unwrap();

    assert_eq!(resources.len(), 9);
    assert_eq!(processes.len(), 3);
    assert_eq!(scenario.id, "soy_press_line");
    assert_eq!(scenario.equipment.len(), 2);
    assert_eq!(scenario.batches.len(), 2);

    let sim = FoodSim::new(resources, processes, scenario).unwrap();
    assert_eq!(sim.equipment().len(), 2);
    assert_eq!(sim.batches().len(), 2);
    assert_eq!(sim.seed(), 42);
    assert_eq!(sim.fixed_dt(), 0.5);

    // Embedded copies must be identical to the files on disk.
    assert_eq!(
        RES,
        std::fs::read_to_string(root.join("resources.toml")).unwrap()
    );
    assert_eq!(
        PROCS,
        std::fs::read_to_string(root.join("processes.toml")).unwrap()
    );
    assert_eq!(
        SCEN,
        std::fs::read_to_string(root.join("scenarios/soy_press.toml")).unwrap()
    );
}

#[test]
fn process_transforms_composition_correctly() {
    // 100 kg soybean -> 18 kg soy oil + 82 kg soy meal (soy_press).
    let mut sim = FoodSim::bundled_soy_press().unwrap();
    // Presses at 2 kg/s input; 100 kg takes 50 s = 100 ticks at dt 0.5 s.
    sim.step_n(100);

    let batches = sim.batches();
    let oil = batches
        .iter()
        .filter(|b| b.resource == "soy_oil")
        .map(|b| b.mass_kg)
        .sum::<f64>();
    let meal = batches
        .iter()
        .filter(|b| b.resource == "soy_meal")
        .map(|b| b.mass_kg)
        .sum::<f64>();
    let soybean = batches
        .iter()
        .filter(|b| b.resource == "soybean")
        .map(|b| b.mass_kg)
        .sum::<f64>();

    assert!(
        soybean.abs() < 1e-9,
        "all soybean should be consumed, left {soybean}"
    );
    assert!((oil - 18.0).abs() < 1e-9, "oil was {oil}");
    assert!((meal - 82.0).abs() < 1e-9, "meal was {meal}");

    let oil_batch = batches.iter().find(|b| b.resource == "soy_oil").unwrap();
    let meal_batch = batches.iter().find(|b| b.resource == "soy_meal").unwrap();
    assert_eq!(
        oil_batch.composition,
        Composition::new(0.0, 0.97, 0.0).unwrap()
    );
    assert_eq!(
        meal_batch.composition,
        Composition::new(0.42, 0.03, 0.35).unwrap()
    );

    // Energy: 100 kg * 120 kJ/kg = 12000 kJ, and press ticks_run = 100.
    assert!((sim.total_energy_kj() - 12_000.0).abs() < 1e-6);
    let press = sim
        .equipment()
        .into_iter()
        .find(|e| e.id == "press-1")
        .unwrap();
    assert_eq!(press.kind, EquipmentKind::Press);
    assert_eq!(press.ticks_run, 100);
    // Oil and meal stay in press-1: 18 + 82 = 100 kg.
    assert!((press.contents_kg - 100.0).abs() < 1e-9);
    // Idle cold mill: below wheat_mill's 20 C minimum, so no wheat processed.
    let mill = sim
        .equipment()
        .into_iter()
        .find(|e| e.id == "mill-cold")
        .unwrap();
    assert_eq!(mill.ticks_run, 0);
    assert!((mill.contents_kg - 50.0).abs() < 1e-9);
}

#[test]
fn determinism_same_scenario_same_hash_every_tick() {
    let mut a = FoodSim::bundled_soy_press().unwrap();
    let mut b = FoodSim::bundled_soy_press().unwrap();
    assert_eq!(a.state_hash(), b.state_hash());
    for step in 0..300 {
        a.step();
        b.step();
        assert_eq!(
            a.state_hash(),
            b.state_hash(),
            "hash diverged at step {step}"
        );
    }
    assert_eq!(a.snapshot(), b.snapshot());
    assert_eq!(a.tick(), 300);
}

#[test]
fn reset_restores_identical_state() {
    let mut sim = FoodSim::bundled_soy_press().unwrap();
    let initial_hash = sim.state_hash();
    let initial_snapshot = sim.snapshot();
    sim.step_n(80);
    assert_ne!(sim.state_hash(), initial_hash);
    sim.reset();
    assert_eq!(sim.state_hash(), initial_hash);
    assert_eq!(sim.snapshot(), initial_snapshot);
    assert_eq!(sim.tick(), 0);
    assert_eq!(sim.time_s(), 0.0);
}

#[test]
fn mass_is_conserved_during_processing() {
    let mut sim = FoodSim::bundled_soy_press().unwrap();
    let initial = sim.current_mass_kg();
    assert!((initial - 150.0).abs() < 1e-9);
    for step in 0..120 {
        sim.step();
        let b = sim.balance();
        assert_eq!(b.initial_mass_kg, initial);
        assert!(
            b.mass_balance_error_kg.abs() < 1e-9,
            "step {step}: balance error {}",
            b.mass_balance_error_kg
        );
        assert!(
            b.process_balance_error_kg < 1e-9,
            "step {step}: process error {}",
            b.process_balance_error_kg
        );
        assert!((b.current_mass_kg - initial).abs() < 1e-9, "step {step}");
        assert!((b.consumed_kg - b.produced_kg).abs() < 1e-9, "step {step}");
    }
    let b = sim.balance();
    assert!(
        (b.consumed_kg - 100.0).abs() < 1e-9,
        "consumed {}",
        b.consumed_kg
    );
    assert!((b.current_mass_kg - 150.0).abs() < 1e-9);
}

#[test]
fn rate_limit_and_temperature_gating() {
    let mut sim = FoodSim::bundled_soy_press().unwrap();
    // One 0.5 s tick at 2 kg/s processes exactly 1 kg of soybean.
    sim.step();
    let b = sim.balance();
    assert!(
        (b.consumed_kg - 1.0).abs() < 1e-9,
        "consumed {}",
        b.consumed_kg
    );
    assert!(
        (b.produced_kg - 1.0).abs() < 1e-9,
        "produced {}",
        b.produced_kg
    );
    assert!((sim.total_energy_kj() - 120.0).abs() < 1e-9);

    // Cold mill (15 C) never runs wheat_mill (needs 20 C) even after long run.
    sim.step_n(500);
    let wheat: f64 = sim
        .batches()
        .iter()
        .filter(|b| b.resource == "wheat")
        .map(|b| b.mass_kg)
        .sum();
    assert!((wheat - 50.0).abs() < 1e-9);
    let mill = sim
        .equipment()
        .into_iter()
        .find(|e| e.id == "mill-cold")
        .unwrap();
    assert_eq!(mill.ticks_run, 0);
    assert_eq!(mill.energy_used_kj, 0.0);
}

#[test]
fn invalid_definitions_are_rejected() {
    // Output ratios must sum to 1.0 (mass balance requirement).
    let bad_process = PROCS.replace("ratio = 0.82", "ratio = 0.70");
    assert!(
        FoodSim::from_toml_strs(RES, &bad_process, SCEN).is_err(),
        "unbalanced process ratios must fail validation"
    );

    // Batch referencing an unknown equipment location fails validation.
    let bad_scen = SCEN.replace("location = \"mill-cold\"", "location = \"missing\"");
    assert!(FoodSim::from_toml_strs(RES, PROCS, &bad_scen).is_err());

    // Process requiring an unknown resource fails validation.
    let bad_proc = PROCS.replace("resource = \"soybean\"", "resource = \"unobtainium\"");
    assert!(FoodSim::from_toml_strs(RES, &bad_proc, SCEN).is_err());
}
