//! Recorder and run store.
//!
//! A run is stored as `<root>/runs/<run_id>/manifest.toml` + `data.jsonl`.
//! Recording is deterministic: same scenario + config => byte-identical files and
//! the same content-derived `run_id`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine_core::Scenario;
use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::manifest::{GameRunMeta, RunManifest, RunSource, RunType};
use crate::record::{ActionRecord, EventRecord, RECORD_SCHEMA, Record};
use crate::script::{ActionScriptEntry, action_script_hash};

pub const RECORDER_FORMAT_VERSION: u32 = 1;
pub const DATA_FILE: &str = "data.jsonl";
pub const MANIFEST_FILE: &str = "manifest.toml";
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Deterministic FNV-1a 64-bit hash.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// Lower-case 16-hex-digit rendering of a 64-bit hash.
pub fn hex64(h: u64) -> String {
    format!("{h:016x}")
}

/// Content hash of a scenario: FNV-1a 64 over its canonical TOML serialization.
pub fn scenario_hash(scenario: &Scenario) -> Result<String, DataError> {
    let canonical = scenario.to_toml_string()?;
    Ok(hex64(fnv1a64(canonical.as_bytes())))
}

/// Configuration for one recording run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecorderConfig {
    /// Number of fixed simulation steps to execute.
    pub steps: u64,
    /// Sample every K steps (`>= 1`); step 0 and each multiple of K are recorded.
    pub sample_every: u32,
    /// What produced the run.
    pub source: RunSource,
    /// Free-form tags (`k=v` or `k`).
    pub tags: Vec<String>,
    /// Free-form notes.
    pub notes: String,
    /// Scenario path recorded in the manifest (informational).
    pub scenario_path: String,
    /// Optional fixed timestamp; omitted from output when `None` (deterministic).
    pub created_at: Option<String>,
    /// Optional explicit run id (default: content-derived deterministic id).
    pub run_id: Option<String>,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            steps: 60,
            sample_every: 1,
            source: RunSource::Manual,
            tags: Vec::new(),
            notes: String::new(),
            scenario_path: String::new(),
            created_at: None,
            run_id: None,
        }
    }
}

impl RecorderConfig {
    fn sanitized(mut self) -> Result<Self, DataError> {
        if self.sample_every == 0 {
            return Err(DataError::new("sample_every must be >= 1"));
        }
        self.tags.sort();
        self.tags.dedup();
        Ok(self)
    }
}

/// Result of a recording: manifest, records, exact JSONL text, run directory.
#[derive(Clone, Debug)]
pub struct RecordedRun {
    pub manifest: RunManifest,
    pub records: Vec<Record>,
    pub data_jsonl: String,
    pub dir: PathBuf,
}

fn validate_run_id(id: &str) -> Result<(), DataError> {
    let ok = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !id.contains("..");
    if ok {
        Ok(())
    } else {
        Err(DataError::new(format!(
            "invalid run_id '{id}'; expected ASCII letters, digits, '-', '_', '.'"
        )))
    }
}

fn derive_run_id(
    scenario_hash: &str,
    seed: u64,
    cfg: &RecorderConfig,
    action_hash: Option<&str>,
) -> String {
    let mut basis = format!(
        "v1|{scenario_hash}|{seed}|{}|{}|{}|{}",
        cfg.steps,
        cfg.sample_every,
        cfg.source.as_str(),
        cfg.tags.join(",")
    );
    if !cfg.scenario_path.is_empty() {
        basis.push('|');
        basis.push_str(&cfg.scenario_path);
    }
    if let Some(h) = action_hash {
        basis.push_str("|actions=");
        basis.push_str(h);
    }
    format!("run-{:016x}", fnv1a64(basis.as_bytes()))
}

/// Record a scenario in memory (no filesystem writes, no actions).
pub fn record_in_memory(
    scenario: &Scenario,
    config: &RecorderConfig,
) -> Result<(RunManifest, Vec<Record>, String), DataError> {
    record_in_memory_with_actions(scenario, config, &[])
}

/// Record a scenario in memory with a scheduled action script and optional game metadata. Actions at step
/// `k` are applied before fixed step `k` executes (step 0 before the first step);
/// applied actions are attached to the next sampled record, accumulating across
/// `sample_every` windows like contact events.
pub fn record_in_memory_with_actions(
    scenario: &Scenario,
    config: &RecorderConfig,
    actions: &[ActionScriptEntry],
) -> Result<(RunManifest, Vec<Record>, String), DataError> {
    record_in_memory_full(scenario, config, actions, None, RunType::Simulation)
}

/// Like [`record_in_memory_with_actions`], attaching optional game outcome
/// metadata to the manifest (run ids are unaffected by metadata).
pub fn record_in_memory_with_actions_game(
    scenario: &Scenario,
    config: &RecorderConfig,
    actions: &[ActionScriptEntry],
    game: Option<GameRunMeta>,
) -> Result<(RunManifest, Vec<Record>, String), DataError> {
    record_in_memory_full(scenario, config, actions, game, RunType::Game)
}

fn record_in_memory_full(
    scenario: &Scenario,
    config: &RecorderConfig,
    actions: &[ActionScriptEntry],
    game: Option<GameRunMeta>,
    run_type: RunType,
) -> Result<(RunManifest, Vec<Record>, String), DataError> {
    let cfg = config.clone().sanitized()?;
    let sc_hash = scenario_hash(scenario)?;
    let action_hash = if actions.is_empty() {
        None
    } else {
        Some(action_script_hash(actions)?)
    };
    let mut by_step: BTreeMap<u64, Vec<ActionRecord>> = BTreeMap::new();
    for entry in actions {
        if entry.step > cfg.steps {
            return Err(DataError::new(format!(
                "action script: step {} is beyond --steps {}",
                entry.step, cfg.steps
            )));
        }
        by_step.entry(entry.step).or_default().push(entry.action.clone());
    }

    let mut sim = scenario.build()?;
    let mut pending_events: Vec<EventRecord> = Vec::new();
    let mut pending_dropped: u64 = 0;
    let mut pending_actions: Vec<ActionRecord> = Vec::new();

    let apply_at = |sim: &mut engine_core::Simulation,
                    step: u64,
                    pending: &mut Vec<ActionRecord>|
     -> Result<(), DataError> {
        if let Some(list) = by_step.get(&step) {
            for rec in list {
                let act = rec
                    .to_entity_action()
                    .map_err(|e| DataError::new(format!("action at step {step}: {e}")))?;
                sim.apply_entity_action(act).map_err(|e| {
                    DataError::new(format!(
                        "action at step {step} ({}): {e}",
                        rec.kind()
                    ))
                })?;
                pending.push(rec.clone());
            }
        }
        Ok(())
    };

    // Step-0 actions apply before the initial snapshot.
    apply_at(&mut sim, 0, &mut pending_actions)?;
    let initial_hash = hex64(sim.state_hash());
    let entity_count = sim.view().len();

    let mut records = Vec::new();
    if sim.tick() % cfg.sample_every as u64 == 0 {
        records.push(Record::capture_full(
            &sim,
            0,
            Vec::new(),
            0,
            std::mem::take(&mut pending_actions),
        ));
    }
    for step in 1..=cfg.steps {
        apply_at(&mut sim, step, &mut pending_actions)?;
        sim.step();
        // Events and actions accumulate across steps until the next sample boundary.
        for ev in sim.take_events() {
            pending_events.push(EventRecord::from_contact(&ev));
        }
        pending_dropped += sim.events_dropped() as u64;
        if step % cfg.sample_every as u64 == 0 {
            records.push(Record::capture_full(
                &sim,
                step,
                std::mem::take(&mut pending_events),
                std::mem::take(&mut pending_dropped),
                std::mem::take(&mut pending_actions),
            ));
        }
    }
    let final_hash = hex64(sim.state_hash());

    // Serialize each record straight into one byte buffer (no per-line String alloc).
    let mut buf: Vec<u8> = Vec::with_capacity(records.len() * 16 * 1024);
    for rec in &records {
        serde_json::to_writer(&mut buf, rec)?;
        buf.push(b'\n');
    }
    let data_hash = hex64(fnv1a64(&buf));
    let data_jsonl = String::from_utf8(buf)
        .map_err(|e| DataError::new(format!("record JSON is not UTF-8: {e}")))?;

    let run_id = match &cfg.run_id {
        Some(id) => {
            validate_run_id(id)?;
            id.clone()
        }
        None => derive_run_id(&sc_hash, scenario.seed, &cfg, action_hash.as_deref()),
    };

    let mut events_by_kind: BTreeMap<String, u64> = BTreeMap::new();
    let mut actions_by_kind: BTreeMap<String, u64> = BTreeMap::new();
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

    let manifest = RunManifest {
        format_version: RECORDER_FORMAT_VERSION,
        run_id,
        scenario_path: cfg.scenario_path.clone(),
        scenario_hash: sc_hash,
        seed: scenario.seed,
        fixed_dt: scenario.fixed_dt,
        engine_version: ENGINE_VERSION.to_string(),
        source: cfg.source,
        run_type,
        steps: cfg.steps,
        sample_every: cfg.sample_every,
        sample_count: records.len() as u64,
        entity_count,
        initial_state_hash: initial_hash,
        final_state_hash: final_hash,
        created_at: cfg.created_at.clone(),
        tags: cfg.tags.clone(),
        notes: cfg.notes.clone(),
        record_schema: RECORD_SCHEMA.to_string(),
        data_file: DATA_FILE.to_string(),
        data_hash,
        action_script_hash: action_hash,
        game,
        events_total: (events_total > 0).then_some(events_total),
        events_by_kind,
        actions_total: (actions_total > 0).then_some(actions_total),
        actions_by_kind,
    };
    Ok((manifest, records, data_jsonl))
}

fn write_recorded_run(
    (manifest, records, data_jsonl): (RunManifest, Vec<Record>, String),
    out_dir: impl AsRef<Path>,
) -> Result<RecordedRun, DataError> {
    let manifest_toml = manifest.to_toml_string()?;
    let dir = RunStore::new(out_dir.as_ref()).run_dir(&manifest.run_id);
    std::fs::create_dir_all(&dir)?;
    write_immutable(&dir.join(MANIFEST_FILE), manifest_toml.as_bytes())?;
    write_immutable(&dir.join(DATA_FILE), data_jsonl.as_bytes())?;
    Ok(RecordedRun {
        manifest,
        records,
        data_jsonl,
        dir,
    })
}

/// Record a scenario and write `<out_dir>/runs/<run_id>/manifest.toml` + `data.jsonl`.
/// Runs are immutable: if the run directory already exists with different bytes,
/// this fails; identical bytes are an idempotent success.
pub fn record_scenario(
    scenario: &Scenario,
    config: &RecorderConfig,
    out_dir: impl AsRef<Path>,
) -> Result<RecordedRun, DataError> {
    write_recorded_run(record_in_memory(scenario, config)?, out_dir)
}

/// Like [`record_scenario`], with a scheduled action script applied during stepping.
pub fn record_scenario_with_actions(
    scenario: &Scenario,
    config: &RecorderConfig,
    actions: &[ActionScriptEntry],
    out_dir: impl AsRef<Path>,
) -> Result<RecordedRun, DataError> {
    write_recorded_run(
        record_in_memory_with_actions(scenario, config, actions)?,
        out_dir,
    )
}

/// Like [`record_scenario_with_actions`], attaching optional game outcome metadata.
pub fn record_scenario_with_actions_game(
    scenario: &Scenario,
    config: &RecorderConfig,
    actions: &[ActionScriptEntry],
    game: Option<GameRunMeta>,
    out_dir: impl AsRef<Path>,
) -> Result<RecordedRun, DataError> {
    write_recorded_run(
        record_in_memory_with_actions_game(scenario, config, actions, game)?,
        out_dir,
    )
}

fn write_immutable(path: &Path, bytes: &[u8]) -> Result<(), DataError> {
    if path.exists() {
        let existing = std::fs::read(path)?;
        if existing == bytes {
            return Ok(());
        }
        return Err(DataError::new(format!(
            "{}: existing run file differs from new recording (runs are immutable)",
            path.display()
        )));
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// A loaded run: manifest, records, and directory.
#[derive(Clone, Debug)]
pub struct LoadedRun {
    pub manifest: RunManifest,
    pub records: Vec<Record>,
    pub dir: PathBuf,
}

/// Handle for a data root directory (`<root>/runs/...`, `<root>/datasets/...`).
#[derive(Clone, Debug)]
pub struct RunStore {
    root: PathBuf,
}

impl RunStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    pub fn datasets_dir(&self) -> PathBuf {
        self.root.join("datasets")
    }

    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }

    /// List all run manifests, sorted by `run_id` (returns empty if no runs dir yet).
    pub fn list_runs(&self) -> Result<Vec<RunManifest>, DataError> {
        let dir = self.runs_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let manifest_path = entry.path().join(MANIFEST_FILE);
            if manifest_path.is_file() {
                let text = std::fs::read_to_string(&manifest_path)?;
                let manifest = RunManifest::from_toml_str(&text).map_err(|e| {
                    DataError::new(format!("{}: {e}", manifest_path.display()))
                })?;
                out.push(manifest);
            }
        }
        out.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        Ok(out)
    }

    /// List run manifests matching `filter`, sorted by `run_id`.
    pub fn list_runs_filtered(&self, filter: &crate::manifest::RunFilter) -> Result<Vec<RunManifest>, DataError> {
        let mut runs = self.list_runs()?;
        runs.retain(|m| filter.matches(m));
        Ok(runs)
    }

    /// Load only a run's manifest (no `data.jsonl` read/parse).
    pub fn load_manifest(&self, run_id: &str) -> Result<RunManifest, DataError> {
        validate_run_id(run_id)?;
        let manifest_path = self.run_dir(run_id).join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&manifest_path).map_err(|e| {
            DataError::new(format!("{}: {e}", manifest_path.display()))
        })?;
        RunManifest::from_toml_str(&text)
            .map_err(|e| DataError::new(format!("{}: {e}", manifest_path.display())))
    }

    /// Read a run's `data.jsonl` text and verify it against `manifest.data_hash`.
    pub fn read_run_data(&self, manifest: &RunManifest) -> Result<String, DataError> {
        let data_path = self.run_dir(&manifest.run_id).join(&manifest.data_file);
        let data = std::fs::read_to_string(&data_path).map_err(|e| {
            DataError::new(format!("{}: {e}", data_path.display()))
        })?;
        let actual = hex64(fnv1a64(data.as_bytes()));
        if actual != manifest.data_hash {
            return Err(DataError::new(format!(
                "{}: data hash mismatch (manifest {}, actual {actual})",
                data_path.display(),
                manifest.data_hash
            )));
        }
        Ok(data)
    }

    /// Verify a run's data hash without parsing records.
    pub fn verify_run_data(&self, manifest: &RunManifest) -> Result<(), DataError> {
        let data_path = self.run_dir(&manifest.run_id).join(&manifest.data_file);
        let data = std::fs::read(&data_path).map_err(|e| {
            DataError::new(format!("{}: {e}", data_path.display()))
        })?;
        let actual = hex64(fnv1a64(&data));
        if actual != manifest.data_hash {
            return Err(DataError::new(format!(
                "{}: data hash mismatch (manifest {}, actual {actual})",
                data_path.display(),
                manifest.data_hash
            )));
        }
        Ok(())
    }

    /// Load one run's manifest and records; verifies `data_hash`.
    pub fn load_run(&self, run_id: &str) -> Result<LoadedRun, DataError> {
        validate_run_id(run_id)?;
        let dir = self.run_dir(run_id);
        let manifest = self.load_manifest(run_id)?;
        let data = self.read_run_data(&manifest)?;
        let data_path = dir.join(&manifest.data_file);
        let mut records = Vec::new();
        for (i, line) in data.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let rec = Record::from_json_line(line).map_err(|e| {
                DataError::new(format!("{}:{}: {e}", data_path.display(), i + 1))
            })?;
            records.push(rec);
        }
        Ok(LoadedRun {
            manifest,
            records,
            dir,
        })
    }

    pub fn record(
        &self,
        scenario: &Scenario,
        config: &RecorderConfig,
    ) -> Result<RecordedRun, DataError> {
        record_scenario(scenario, config, &self.root)
    }
}
