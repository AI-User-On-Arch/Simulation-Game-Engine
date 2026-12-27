//! Tickable food-production world with composition components and
//! mass-balanced process execution, built on `engine-core` determinism.

use serde::{Deserialize, Serialize};

use engine_core::DeterministicRng;

use crate::composition::Composition;
use crate::error::Error;
use crate::process::ProcessCatalog;
use crate::resource::ResourceCatalog;
use crate::scenario::{EquipmentKind, ScenarioDef};

pub type EntityId = u32;

const MASS_EPS: f64 = 1e-12;

/// Batch component: a quantity of material with explicit composition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub resource: String,
    pub composition: Composition,
    pub mass_kg: f64,
}

/// Equipment/reactor component.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Equipment {
    pub kind: EquipmentKind,
    pub temperature_c: f64,
    pub process: Option<String>,
    pub enabled: bool,
    pub ticks_run: u64,
    pub energy_used_kj: f64,
}

#[derive(Clone, Debug)]
struct EntityRecord {
    id: EntityId,
    key: String,
    name: String,
    equipment: Option<Equipment>,
    batch: Option<Batch>,
    location: Option<EntityId>,
    alive: bool,
}

/// Read-only equipment view for presentation layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EquipmentView {
    pub entity: EntityId,
    pub id: String,
    pub name: String,
    pub kind: EquipmentKind,
    pub temperature_c: f64,
    pub process: Option<String>,
    pub enabled: bool,
    pub ticks_run: u64,
    pub energy_used_kj: f64,
    pub contents_kg: f64,
}

/// Read-only batch view for presentation layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BatchView {
    pub entity: EntityId,
    pub id: String,
    pub resource: String,
    pub mass_kg: f64,
    pub composition: Composition,
    pub location: Option<EntityId>,
}

/// Serializable, deterministically ordered snapshot of world state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodSnapshot {
    pub scenario_id: String,
    pub seed: u64,
    pub tick: u64,
    pub time_s: f64,
    pub total_energy_kj: f64,
    pub total_processed_kg: f64,
    pub total_produced_kg: f64,
    pub equipment: Vec<EquipmentView>,
    pub batches: Vec<BatchView>,
}

/// Cumulative mass accounting across the whole run.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MassBalance {
    pub initial_mass_kg: f64,
    pub current_mass_kg: f64,
    pub consumed_kg: f64,
    pub produced_kg: f64,
    /// `current - (initial - consumed + produced)`; zero means conserved.
    pub mass_balance_error_kg: f64,
    /// Cumulative `|produced - consumed|` across individual process runs.
    pub process_balance_error_kg: f64,
}

/// Headless food-production simulation: deterministic, fixed-timestep, hashable.
pub struct FoodSim {
    resources: ResourceCatalog,
    processes: ProcessCatalog,
    scenario: ScenarioDef,
    rng: DeterministicRng,
    entities: Vec<EntityRecord>,
    next_id: EntityId,
    tick: u64,
    time_s: f64,
    initial_mass_kg: f64,
    total_energy_kj: f64,
    total_processed_kg: f64,
    total_produced_kg: f64,
    process_balance_error_kg: f64,
}

impl FoodSim {
    /// Build a world from validated catalogs and a scenario definition.
    pub fn new(
        resources: ResourceCatalog,
        processes: ProcessCatalog,
        scenario: ScenarioDef,
    ) -> Result<Self, Error> {
        scenario.validate(&resources, &processes)?;
        let mut entities = Vec::new();
        let mut ids = std::collections::BTreeMap::new();
        let mut next_id: EntityId = 1;

        let mut equip: Vec<_> = scenario.equipment.iter().collect();
        equip.sort_by(|a, b| a.id.cmp(&b.id));
        for e in equip {
            let id = next_id;
            next_id += 1;
            ids.insert(e.id.clone(), id);
            entities.push(EntityRecord {
                id,
                key: e.id.clone(),
                name: e.name.clone(),
                equipment: Some(Equipment {
                    kind: e.kind,
                    temperature_c: e.temperature_c,
                    process: e.process.clone(),
                    enabled: e.enabled,
                    ticks_run: 0,
                    energy_used_kj: 0.0,
                }),
                batch: None,
                location: None,
                alive: true,
            });
        }

        let mut initial_mass_kg = 0.0;
        let mut batches: Vec<_> = scenario.batches.iter().collect();
        batches.sort_by(|a, b| a.id.cmp(&b.id));
        for b in batches {
            let def = resources.require(&b.resource)?;
            let id = next_id;
            next_id += 1;
            initial_mass_kg += b.mass_kg;
            entities.push(EntityRecord {
                id,
                key: b.id.clone(),
                name: b.id.clone(),
                equipment: None,
                batch: Some(Batch {
                    resource: b.resource.clone(),
                    composition: def.composition,
                    mass_kg: b.mass_kg,
                }),
                location: b.location.as_ref().map(|loc| ids[loc]),
                alive: true,
            });
        }

        Ok(Self {
            rng: DeterministicRng::new(scenario.seed),
            resources,
            processes,
            scenario,
            entities,
            next_id,
            tick: 0,
            time_s: 0.0,
            initial_mass_kg,
            total_energy_kj: 0.0,
            total_processed_kg: 0.0,
            total_produced_kg: 0.0,
            process_balance_error_kg: 0.0,
        })
    }

    /// Convenience loader from TOML strings (resources, processes, scenario).
    pub fn from_toml_strs(
        resources_toml: &str,
        processes_toml: &str,
        scenario_toml: &str,
    ) -> Result<Self, Error> {
        let resources = ResourceCatalog::from_toml_str(resources_toml)?;
        let processes = ProcessCatalog::from_toml_str(processes_toml, &resources)?;
        let scenario = ScenarioDef::from_toml_str(scenario_toml)?;
        Self::new(resources, processes, scenario)
    }

    /// Reset to the initial scenario state (deterministic replay from tick 0).
    pub fn reset(&mut self) {
        match Self::new(
            self.resources.clone(),
            self.processes.clone(),
            self.scenario.clone(),
        ) {
            Ok(fresh) => *self = fresh,
            Err(e) => unreachable!("validated scenario failed on reset: {e}"),
        }
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn time_s(&self) -> f64 {
        self.time_s
    }

    pub fn fixed_dt(&self) -> f64 {
        self.scenario.fixed_dt
    }

    pub fn seed(&self) -> u64 {
        self.scenario.seed
    }

    pub fn scenario_id(&self) -> &str {
        &self.scenario.id
    }

    pub fn resources(&self) -> &ResourceCatalog {
        &self.resources
    }

    pub fn processes(&self) -> &ProcessCatalog {
        &self.processes
    }

    /// Seeded RNG state carried by the world for future stochastic extensions.
    pub fn rng(&mut self) -> &mut DeterministicRng {
        &mut self.rng
    }

    pub fn total_energy_kj(&self) -> f64 {
        self.total_energy_kj
    }

    pub fn total_processed_kg(&self) -> f64 {
        self.total_processed_kg
    }

    pub fn total_produced_kg(&self) -> f64 {
        self.total_produced_kg
    }

    /// Advance one fixed timestep.
    pub fn step(&mut self) {
        let dt = self.scenario.fixed_dt;
        let equipment_ids: Vec<EntityId> = self
            .entities
            .iter()
            .filter(|e| e.alive && e.equipment.is_some())
            .map(|e| e.id)
            .collect();
        for eid in equipment_ids {
            self.run_equipment(eid, dt);
        }
        self.time_s += dt;
        self.tick += 1;
    }

    /// Advance by `steps` fixed timesteps.
    pub fn step_n(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn run_equipment(&mut self, eid: EntityId, dt: f64) {
        let Some(idx) = self.entities.iter().position(|r| r.id == eid && r.alive) else {
            return;
        };
        let (enabled, temperature_c, process_id) = {
            let eq = self.entities[idx]
                .equipment
                .as_ref()
                .expect("equipment entity");
            (eq.enabled, eq.temperature_c, eq.process.clone())
        };
        let Some(pid) = process_id else { return };
        if !enabled {
            return;
        }
        let Some(proc_def) = self.processes.get(&pid).cloned() else {
            return;
        };
        if temperature_c + 1e-9 < proc_def.temperature_c {
            return;
        }

        // Max input mass this tick: rate limit, capped by available inputs.
        let mut max_in = proc_def.rate_kg_per_s * dt;
        for flow in &proc_def.inputs {
            let available: f64 = self
                .entities
                .iter()
                .filter(|r| r.alive && r.location == Some(eid))
                .filter_map(|r| r.batch.as_ref())
                .filter(|b| b.resource == flow.resource)
                .map(|b| b.mass_kg)
                .sum();
            let feasible = available / flow.ratio;
            if feasible < max_in {
                max_in = feasible;
            }
        }
        if !(max_in.is_finite() && max_in > MASS_EPS) {
            return;
        }

        // Consume inputs from batches in deterministic entity-id order.
        let mut consumed = 0.0;
        for flow in &proc_def.inputs {
            let mut need = max_in * flow.ratio;
            for rec in self.entities.iter_mut() {
                if need <= MASS_EPS {
                    break;
                }
                if !rec.alive || rec.location != Some(eid) {
                    continue;
                }
                let Some(batch) = rec.batch.as_mut() else {
                    continue;
                };
                if batch.resource != flow.resource {
                    continue;
                }
                let take = need.min(batch.mass_kg);
                batch.mass_kg -= take;
                need -= take;
                consumed += take;
                if batch.mass_kg <= MASS_EPS {
                    batch.mass_kg = 0.0;
                    rec.alive = false;
                }
            }
        }
        if consumed <= MASS_EPS {
            return;
        }

        // Build outputs from consumed mass so outputs == inputs (mass balance).
        let mut outputs = Vec::with_capacity(proc_def.outputs.len());
        for flow in &proc_def.outputs {
            let def = self
                .resources
                .require(&flow.resource)
                .expect("validated process output resource");
            outputs.push((
                flow.resource.clone(),
                def.composition,
                consumed * flow.ratio,
            ));
        }
        let mut produced = 0.0;
        for (resource, composition, mass_kg) in outputs {
            let id = self.next_id;
            self.next_id += 1;
            produced += mass_kg;
            self.entities.push(EntityRecord {
                id,
                key: format!("{}-{}", proc_def.id, id),
                name: format!("{}/{}", proc_def.id, resource),
                equipment: None,
                batch: Some(Batch {
                    resource,
                    composition,
                    mass_kg,
                }),
                location: Some(eid),
                alive: true,
            });
        }

        let energy = consumed * proc_def.energy_factor;
        self.total_energy_kj += energy;
        self.total_processed_kg += consumed;
        self.total_produced_kg += produced;
        self.process_balance_error_kg += (produced - consumed).abs();
        if let Some(eq) = self.entities[idx].equipment.as_mut() {
            eq.ticks_run += 1;
            eq.energy_used_kj += energy;
        }
    }

    /// Deterministically ordered read-only view of equipment entities.
    pub fn equipment(&self) -> Vec<EquipmentView> {
        self.entities
            .iter()
            .filter(|r| r.alive)
            .filter_map(|r| {
                let eq = r.equipment.as_ref()?;
                let contents_kg: f64 = self
                    .entities
                    .iter()
                    .filter(|b| b.alive && b.location == Some(r.id))
                    .filter_map(|b| b.batch.as_ref())
                    .map(|b| b.mass_kg)
                    .sum();
                Some(EquipmentView {
                    entity: r.id,
                    id: r.key.clone(),
                    name: r.name.clone(),
                    kind: eq.kind,
                    temperature_c: eq.temperature_c,
                    process: eq.process.clone(),
                    enabled: eq.enabled,
                    ticks_run: eq.ticks_run,
                    energy_used_kj: eq.energy_used_kj,
                    contents_kg,
                })
            })
            .collect()
    }

    /// Deterministically ordered read-only view of alive batches.
    pub fn batches(&self) -> Vec<BatchView> {
        self.entities
            .iter()
            .filter(|r| r.alive)
            .filter_map(|r| {
                let b = r.batch.as_ref()?;
                Some(BatchView {
                    entity: r.id,
                    id: r.key.clone(),
                    resource: b.resource.clone(),
                    mass_kg: b.mass_kg,
                    composition: b.composition,
                    location: r.location,
                })
            })
            .collect()
    }

    /// Total mass currently held in alive batches.
    pub fn current_mass_kg(&self) -> f64 {
        self.entities
            .iter()
            .filter(|r| r.alive)
            .filter_map(|r| r.batch.as_ref())
            .map(|b| b.mass_kg)
            .sum()
    }

    /// Cumulative mass accounting; `mass_balance_error_kg` should be ~0.
    pub fn balance(&self) -> MassBalance {
        let current_mass_kg = self.current_mass_kg();
        let expected = self.initial_mass_kg - self.total_processed_kg + self.total_produced_kg;
        MassBalance {
            initial_mass_kg: self.initial_mass_kg,
            current_mass_kg,
            consumed_kg: self.total_processed_kg,
            produced_kg: self.total_produced_kg,
            mass_balance_error_kg: current_mass_kg - expected,
            process_balance_error_kg: self.process_balance_error_kg,
        }
    }

    pub fn snapshot(&self) -> FoodSnapshot {
        FoodSnapshot {
            scenario_id: self.scenario.id.clone(),
            seed: self.scenario.seed,
            tick: self.tick,
            time_s: self.time_s,
            total_energy_kj: self.total_energy_kj,
            total_processed_kg: self.total_processed_kg,
            total_produced_kg: self.total_produced_kg,
            equipment: self.equipment(),
            batches: self.batches(),
        }
    }

    /// Fast deterministic hash of complete world state (FNV-1a 64).
    pub fn state_hash(&self) -> u64 {
        let s = self.snapshot();
        let mut h = Fnv1a::new();
        h.write_str(&s.scenario_id);
        h.write_u64(s.seed);
        h.write_u64(s.tick);
        h.write_f64(s.time_s);
        h.write_f64(s.total_energy_kj);
        h.write_f64(s.total_processed_kg);
        h.write_f64(s.total_produced_kg);
        h.write_u64(s.equipment.len() as u64);
        for e in &s.equipment {
            h.write_u32(e.entity);
            h.write_str(&e.id);
            h.write_str(&e.name);
            h.write_u32(e.kind as u32);
            h.write_f64(e.temperature_c);
            match &e.process {
                Some(p) => {
                    h.write_u8(1);
                    h.write_str(p);
                }
                None => h.write_u8(0),
            }
            h.write_u8(e.enabled as u8);
            h.write_u64(e.ticks_run);
            h.write_f64(e.energy_used_kj);
            h.write_f64(e.contents_kg);
        }
        h.write_u64(s.batches.len() as u64);
        for b in &s.batches {
            h.write_u32(b.entity);
            h.write_str(&b.id);
            h.write_str(&b.resource);
            h.write_f64(b.mass_kg);
            h.write_f64(b.composition.protein);
            h.write_f64(b.composition.fat);
            h.write_f64(b.composition.carb);
            match b.location {
                Some(l) => {
                    h.write_u8(1);
                    h.write_u32(l);
                }
                None => h.write_u8(0),
            }
        }
        h.finish()
    }
}

struct Fnv1a(u64);

impl Fnv1a {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_f64(&mut self, v: f64) {
        self.write_bytes(&v.to_bits().to_le_bytes());
    }

    fn write_str(&mut self, s: &str) {
        self.write_u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }

    fn finish(&self) -> u64 {
        self.0
    }
}
