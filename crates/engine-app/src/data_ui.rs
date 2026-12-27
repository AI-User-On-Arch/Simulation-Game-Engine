//! Data organization workspace: run library, dataset manifests, and exports.
//!
//! The UI state and its non-visual helpers live here; all persistence goes
//! through `engine-data` (`RunStore`, `save_dataset`, `export_dataset`, ...).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use engine_data::{
    DATASET_FORMAT_VERSION, DataError, DatasetCoverage, DatasetKind, DatasetLineage,
    DatasetManifest, DatasetStats, GameOutcomeSummary, GameRunMeta, LoadedRun, MemberRef,
    NumericSummary, RECORD_SCHEMA, Record, RunManifest, RunSource, RunStats, RunStore, RunType, Splits,
    dataset_coverage, export_dataset, latest_version, list_datasets, load_dataset, run_stats,
    save_dataset, select_records, verify_store,
};

use crate::analysis::{
    AnalysisSnapshot, DataSection, PlotKind, bars, entity_series, export_for_analysis,
    list_analysis_exports, load_export_records, plots_for_snapshot, remove_analysis_export,
    speed_series,
};
use engine_sweep::{
    EXPERIMENT_MANIFEST_FILE, ExperimentManifest, ExperimentStatus, VariantOverrides,
};

use crate::style::{self, ORANGE, WARM_RED};

/// Resolve the Data mode root: an explicit `--data-dir` always wins; otherwise
/// prefer `<base>/data/demo` when it already has `runs/` or `datasets/`, else
/// fall back to `<base>`.
pub fn resolve_data_dir(explicit: Option<PathBuf>, base: &Path) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }
    let candidate = base.join("data").join("demo");
    if candidate.join("runs").is_dir() || candidate.join("datasets").is_dir() {
        candidate
    } else {
        base.to_path_buf()
    }
}

/// Which data sub-view is active in the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataTab {
    Runs,
    Datasets,
    Experiments,
    Scenarios,
}

/// Explicit split assignment for one run; `Auto` uses the deterministic 70/15/15 rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitChoice {
    Auto,
    Train,
    Val,
    Test,
}

impl SplitChoice {
    pub const ALL: [SplitChoice; 4] = [
        SplitChoice::Auto,
        SplitChoice::Train,
        SplitChoice::Val,
        SplitChoice::Test,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SplitChoice::Auto => "auto",
            SplitChoice::Train => "train",
            SplitChoice::Val => "val",
            SplitChoice::Test => "test",
        }
    }
}

/// Format a variant's overrides as one compact human-readable line.
pub fn format_variant_overrides(overrides: &VariantOverrides) -> String {
    let mut parts = Vec::new();
    if let Some(seed) = overrides.seed {
        parts.push(format!("seed={seed}"));
    }
    if let Some(dt) = overrides.fixed_dt {
        parts.push(format!("fixed_dt={dt:.4}"));
    }
    if let Some(extent) = overrides.half_extent {
        parts.push(format!("half_extent={extent:.2}"));
    }
    for (name, value) in &overrides.params {
        parts.push(format!("{name}={value:.3}"));
    }
    if parts.is_empty() {
        "base".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Load all experiment manifests under `<root>/experiments/*/manifest.toml`.
/// Returns `(sorted manifests, error messages)`; a missing dir is empty, not an error.
pub fn load_experiments(root: &Path) -> (Vec<ExperimentManifest>, Vec<String>) {
    let dir = root.join("experiments");
    let mut manifests = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return (manifests, errors);
    };
    for entry in entries.flatten() {
        let path = entry.path().join(EXPERIMENT_MANIFEST_FILE);
        if !path.is_file() {
            continue;
        }
        match std::fs::read_to_string(&path)
            .map_err(|err| format!("{}: {err}", path.display()))
            .and_then(|text| {
                ExperimentManifest::from_toml_str(&text)
                    .map_err(|err| format!("{}: {err}", path.display()))
            }) {
            Ok(manifest) => manifests.push(manifest),
            Err(err) => errors.push(err),
        }
    }
    manifests.sort_by(|a, b| a.experiment_id.cmp(&b.experiment_id));
    (manifests, errors)
}

/// Case-insensitive search over experiment manifest fields.
pub fn experiment_matches_query(manifest: &ExperimentManifest, query: &str) -> bool {
    let mut haystack = format!(
        "{} {} {} {} {} {} {}",
        manifest.experiment_id,
        manifest.name,
        manifest.status.as_str(),
        manifest.base_scenario,
        manifest.tags.join(" "),
        manifest.notes,
        manifest.variant_count
    );
    for variant in &manifest.variants {
        haystack.push(' ');
        haystack.push_str(&variant.name);
        haystack.push(' ');
        haystack.push_str(&variant.run_id);
        haystack.push(' ');
        haystack.push_str(&variant.final_state_hash);
    }
    for id in &manifest.run_ids {
        haystack.push(' ');
        haystack.push_str(id);
    }
    let haystack = haystack.to_lowercase();
    query.split_whitespace().all(|raw| {
        let token = raw.to_lowercase();
        if let Some((key, val)) = token.split_once(':') {
            match key {
                "id" => manifest.experiment_id.to_lowercase().contains(val),
                "name" => manifest.name.to_lowercase().contains(val),
                "status" => manifest.status.as_str().contains(val),
                "base" | "scenario" => manifest.base_scenario.to_lowercase().contains(val),
                "tag" | "tags" => manifest.tags.iter().any(|t| t.to_lowercase().contains(val)),
                "notes" | "note" => manifest.notes.to_lowercase().contains(val),
                "run" => manifest.run_ids.iter().any(|r| r.to_lowercase().contains(val)),
                _ => false,
            }
        } else {
            haystack.contains(&token)
        }
    })
}

/// Filter experiment manifests by search query.
pub fn filter_experiments<'a>(
    experiments: &'a [ExperimentManifest],
    query: &str,
) -> Vec<&'a ExperimentManifest> {
    experiments
        .iter()
        .filter(|e| experiment_matches_query(e, query))
        .collect()
}

/// Experiment run ids that exist in the current run list (in experiment order).
pub fn experiment_runs_in_store(
    manifest: &ExperimentManifest,
    runs: &[RunManifest],
) -> Vec<String> {
    let known: BTreeSet<&str> = runs.iter().map(|r| r.run_id.as_str()).collect();
    manifest
        .run_ids
        .iter()
        .filter(|id| known.contains(id.as_str()))
        .cloned()
        .collect()
}

/// Case-insensitive search over the human-visible run fields. Whitespace-separated
/// tokens must all match; `key:value` supports id/run, source, tag/tags,
/// scenario, notes/note, seed, steps, samples, entities, hash.
pub fn run_matches_query(run: &RunManifest, query: &str) -> bool {
    let game_text = match &run.game {
        Some(g) => format!(
            "game {} ticks {} {}",
            g.status,
            g.ticks,
            if g.objective { "objective" } else { "no-objective" }
        ),
        None => String::new(),
    };
    let haystack = format!(
        "{} {} {} {} {} {} {} {} {} {} {} {} {} {}",
        run.run_id,
        run.source.as_str(),
        run.scenario_path,
        run.tags.join(" "),
        run.notes,
        run.seed,
        run.steps,
        run.sample_count,
        run.entity_count,
        run.scenario_hash,
        run.final_state_hash,
        run.data_hash,
        run.game.is_some() as u8,
        game_text,
    )
    .to_lowercase();
    query.split_whitespace().all(|raw| {
        let token = raw.to_lowercase();
        if let Some((key, val)) = token.split_once(':') {
            match key {
                "id" | "run" => run.run_id.to_lowercase().contains(val),
                "source" => run.source.as_str().contains(val),
                "tag" | "tags" => run.tags.iter().any(|t| t.to_lowercase().contains(val)),
                "scenario" => run.scenario_path.to_lowercase().contains(val),
                "notes" | "note" => run.notes.to_lowercase().contains(val),
                "seed" => run.seed.to_string().contains(val),
                "steps" => run.steps.to_string().contains(val),
                "samples" => run.sample_count.to_string().contains(val),
                "entities" => run.entity_count.to_string().contains(val),
                "hash" => {
                    run.final_state_hash.contains(val)
                        || run.data_hash.contains(val)
                        || run.scenario_hash.contains(val)
                }
                "game" | "game_status" => match &run.game {
                    Some(g) => g.status.to_lowercase().contains(val)
                        || g.ticks.to_string().contains(val)
                        || (val == "objective" && g.objective)
                        || (val == "no-objective" && !g.objective),
                    None => false,
                },
                "ticks" => run
                    .game
                    .as_ref()
                    .is_some_and(|g| g.ticks.to_string().contains(val)),
                _ => false,
            }
        } else {
            haystack.contains(&token)
        }
    })
}

/// Filter runs by query and optional source filter (AND semantics).
pub fn filter_runs<'a>(
    runs: &'a [RunManifest],
    query: &str,
    source: Option<RunSource>,
) -> Vec<&'a RunManifest> {
    runs.iter()
        .filter(|r| source.is_none_or(|s| r.source == s))
        .filter(|r| run_matches_query(r, query))
        .collect()
}

/// Case-insensitive search over dataset name/kind/tags/notes/version.
pub fn dataset_matches_query(manifest: &DatasetManifest, query: &str) -> bool {
    let haystack = format!(
        "{} {} {} {} v{}",
        manifest.name,
        manifest.kind.as_str(),
        manifest.tags.join(" "),
        manifest.notes,
        manifest.version
    )
    .to_lowercase();
    query.split_whitespace().all(|raw| {
        let token = raw.to_lowercase();
        if let Some((key, val)) = token.split_once(':') {
            match key {
                "name" => manifest.name.to_lowercase().contains(val),
                "kind" => manifest.kind.as_str().contains(val),
                "tag" | "tags" => manifest.tags.iter().any(|t| t.to_lowercase().contains(val)),
                "notes" | "note" => manifest.notes.to_lowercase().contains(val),
                _ => false,
            }
        } else {
            haystack.contains(&token)
        }
    })
}

/// Filter dataset (name, versions) pairs to those with at least one matching
/// manifest; keeps only matching versions.
pub fn filter_datasets(
    root: &Path,
    datasets: &[(String, Vec<u32>)],
    query: &str,
) -> Vec<(String, Vec<u32>)> {
    if query.trim().is_empty() {
        return datasets.to_vec();
    }
    let mut out = Vec::new();
    for (name, versions) in datasets {
        let matched: Vec<u32> = versions
            .iter()
            .copied()
            .filter(|version| {
                load_dataset(root, name, *version)
                    .map(|m| dataset_matches_query(&m, query))
                    .unwrap_or(false)
            })
            .collect();
        if !matched.is_empty() {
            out.push((name.clone(), matched));
        }
    }
    out
}

/// One sample of a run's time series (for charts + stats helpers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeriesPoint {
    pub step: u64,
    pub time: f64,
    pub mean_speed: f32,
    pub max_speed: f32,
    pub entity_count: usize,
}

/// Extract the chart series from stored records (in record order).
pub fn extract_run_series(records: &[Record]) -> Vec<SeriesPoint> {
    records
        .iter()
        .map(|r| SeriesPoint {
            step: r.step,
            time: r.time,
            mean_speed: r.mean_speed,
            max_speed: r.max_speed,
            entity_count: r.entity_count,
        })
        .collect()
}

/// Human-facing min/mean/max summary for one numeric field.
pub fn format_numeric_summary(summary: &NumericSummary) -> String {
    if summary.count == 0 {
        "—".to_owned()
    } else {
        format!(
            "{:.3} / {:.3} / {:.3}",
            summary.min, summary.mean, summary.max
        )
    }
}

/// Human-facing step/time span summary for a run.
pub fn format_run_span(stats: &RunStats) -> String {
    if stats.sample_count == 0 {
        return "—".to_owned();
    }
    format!(
        "steps {}..={} (span {}) · {:.2} s",
        stats.step_min, stats.step_max, stats.step_span, stats.time_span
    )
}

/// Map a value into `[0, 1]` inside `[min, max]` (0.5 when flat).
pub fn normalize_value(value: f32, min: f32, max: f32) -> f32 {
    if !(max - min).is_finite() || (max - min).abs() < 1.0e-9 {
        0.5
    } else {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    }
}

struct ChartLine {
    label: &'static str,
    color: eframe::egui::Color32,
    value: fn(&SeriesPoint) -> f32,
}

/// Draw one compact line chart with egui painter (empty series handled by caller).
fn draw_series_chart(
    ui: &mut eframe::egui::Ui,
    title: &str,
    series: &[SeriesPoint],
    lines: &[ChartLine],
) {
    use crate::{BORDER, MUTED, RAISED, TEXT};
    use eframe::egui::{self, Align2, FontId, Pos2, Rect, Stroke, StrokeKind};

    let width = ui.available_width().clamp(320.0, 620.0);
    let height = 132.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, RAISED);
    painter.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    painter.text(
        rect.left_top() + egui::vec2(9.0, 6.0),
        Align2::LEFT_TOP,
        title,
        FontId::monospace(10.5),
        TEXT,
    );
    for (i, line) in lines.iter().enumerate() {
        painter.text(
            rect.left_top() + egui::vec2(9.0 + 150.0 + i as f32 * 52.0, 6.0),
            Align2::LEFT_TOP,
            line.label,
            FontId::monospace(10.0),
            line.color,
        );
    }

    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    for line in lines {
        for p in series {
            let v = (line.value)(p);
            if v.is_finite() {
                y_min = y_min.min(v);
                y_max = y_max.max(v);
            }
        }
    }
    if !y_min.is_finite() || !y_max.is_finite() {
        return;
    }
    if (y_max - y_min).abs() < 1.0e-8 {
        let pad = if y_min.abs() < 1.0e-6 { 1.0 } else { y_min.abs() * 0.1 };
        y_min -= pad;
        y_max += pad;
    }

    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 42.0, rect.top() + 24.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 18.0),
    );
    for frac in [0.0_f32, 0.5, 1.0] {
        let y = plot.bottom() - frac * plot.height();
        painter.line_segment(
            [
                Pos2::new(plot.left(), y),
                Pos2::new(plot.right(), y),
            ],
            Stroke::new(0.5, BORDER),
        );
    }
    painter.text(
        Pos2::new(plot.left() - 4.0, plot.top()),
        Align2::RIGHT_CENTER,
        format!("{:.2}", y_max),
        FontId::monospace(9.0),
        MUTED,
    );
    painter.text(
        Pos2::new(plot.left() - 4.0, plot.bottom()),
        Align2::RIGHT_CENTER,
        format!("{:.2}", y_min),
        FontId::monospace(9.0),
        MUTED,
    );
    let first = series.first().copied();
    let last = series.last().copied();
    let t0 = first.map(|p| p.time).unwrap_or(0.0);
    let t1 = last.map(|p| p.time).unwrap_or(t0);
    let t_span = t1 - t0;
    let last_index = series.len().saturating_sub(1).max(1) as f64;

    for line in lines {
        let points: Vec<Pos2> = series
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let x_norm = if t_span.abs() > 1.0e-9 {
                    ((p.time - t0) / t_span) as f32
                } else {
                    (i as f64 / last_index) as f32
                };
                let y_norm = normalize_value((line.value)(p), y_min, y_max);
                Pos2::new(
                    plot.left() + x_norm.clamp(0.0, 1.0) * plot.width(),
                    plot.bottom() - y_norm * plot.height(),
                )
            })
            .collect();
        if points.len() == 1 {
            painter.circle_filled(points[0], 2.5, line.color);
        } else if points.len() > 1 {
            painter.add(egui::Shape::line(
                points,
                Stroke::new(1.8, line.color),
            ));
        }
    }
    if let Some(first) = first {
        painter.text(
            Pos2::new(plot.left(), plot.bottom() + 3.0),
            Align2::LEFT_TOP,
            format!("step {}", first.step),
            FontId::monospace(9.0),
            MUTED,
        );
    }
    if let Some(last) = last {
        painter.text(
            Pos2::new(plot.right(), plot.bottom() + 3.0),
            Align2::RIGHT_TOP,
            format!("step {}", last.step),
            FontId::monospace(9.0),
            MUTED,
        );
    }
}

/// Draw the inspected run's two charts (entities over time, mean/max speed over time).
fn run_charts_ui(ui: &mut eframe::egui::Ui, series: &[SeriesPoint]) {
    use crate::YELLOW;
    use eframe::egui;

    ui.label(
        egui::RichText::new("CHARTS")
            .size(11.0)
            .strong()
            .color(crate::PURPLE_SOFT),
    );
    if series.is_empty() {
        ui.label(
            egui::RichText::new("no records")
                .size(11.0)
                .color(crate::MUTED),
        );
        return;
    }
    let orange = egui::Color32::from_rgb(0xFF, 0x8A, 0x3D);
    draw_series_chart(
        ui,
        "entities over time",
        series,
        &[ChartLine {
            label: "entities",
            color: YELLOW,
            value: |p| p.entity_count as f32,
        }],
    );
    ui.add_space(4.0);
    draw_series_chart(
        ui,
        "speed over time",
        series,
        &[
            ChartLine {
                label: "mean",
                color: YELLOW,
                value: |p| p.mean_speed,
            },
            ChartLine {
                label: "max",
                color: orange,
                value: |p| p.max_speed,
            },
        ],
    );
}

/// Indices of the first/last records to show in a run preview.
pub fn preview_record_indices(count: usize, head: usize, tail: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    if count <= head + tail {
        return (0..count).collect();
    }
    let mut out: Vec<usize> = (0..head).collect();
    out.extend(count - tail..count);
    out
}

/// Human-readable game outcome for one run (e.g. "Won · ticks 42").
pub fn format_game_meta(meta: &GameRunMeta) -> String {
    let mut text = format!("{} · ticks {}", meta.status, meta.ticks);
    if !meta.objective {
        text.push_str(" · no objective");
    }
    text
}

/// Human-readable dataset game outcome summary.
pub fn format_game_summary(summary: &GameOutcomeSummary) -> String {
    format!(
        "won {} · lost {} · running {} · win_rate {:.2} · avg_ticks {:.1}",
        summary.won, summary.lost, summary.running, summary.win_rate, summary.avg_ticks
    )
}

/// Readable event totals: total + breakdown by kind + dropped count.
pub fn format_event_counts(
    event_count: u64,
    event_counts: &BTreeMap<String, u64>,
    events_dropped: u64,
) -> String {
    let mut parts = vec![
        format!("{} total", event_count),
        format!("wall {}", event_counts.get("wall").copied().unwrap_or(0)),
        format!(
            "static_obstacle {}",
            event_counts.get("static_obstacle").copied().unwrap_or(0)
        ),
        format!(
            "dynamic_pair {}",
            event_counts.get("dynamic_pair").copied().unwrap_or(0)
        ),
    ];
    for (kind, count) in event_counts {
        if !matches!(kind.as_str(), "wall" | "static_obstacle" | "dynamic_pair") {
            parts.push(format!("{kind} {count}"));
        }
    }
    parts.push(format!("dropped {events_dropped}"));
    parts.join(" · ")
}

/// Per-record event summary for the record preview.
pub fn format_record_events(record: &Record) -> String {
    if record.events_dropped > 0 {
        format!(
            "events {} · dropped {}",
            record.events.len(),
            record.events_dropped
        )
    } else {
        format!("events {}", record.events.len())
    }
}

/// One-line human-readable summary of a sampled record.
pub fn format_record_summary(record: &Record) -> String {
    format!(
        "step {} · t={:.2}s · {} entities · speed mean {:.3} / max {:.3} · hash {} · {}",
        record.step,
        record.time,
        record.entity_count,
        record.mean_speed,
        record.max_speed,
        record.state_hash,
        format_record_events(record)
    )
}

/// Short human-readable sample of the entities stored in a record.
pub fn format_entity_sample(record: &Record, max_entities: usize) -> String {
    let mut parts: Vec<String> = record
        .entities
        .iter()
        .take(max_entities)
        .map(|e| {
            format!(
                "#{} pos({:.2}, {:.2}, {:.2}) vel({:.2}, {:.2}, {:.2}) size {:.3} speed {:.2}",
                e.id, e.px, e.py, e.pz, e.vx, e.vy, e.vz, e.size, e.speed
            )
        })
        .collect();
    if record.entities.len() > max_entities {
        parts.push(format!(
            "+{} more entities",
            record.entities.len() - max_entities
        ));
    }
    if parts.is_empty() {
        "no entities".to_owned()
    } else {
        parts.join("; ")
    }
}

/// Parse comma/whitespace separated tags into a sorted, deduplicated list.
pub fn parse_tags(input: &str) -> Vec<String> {
    let mut tags: Vec<String> = input
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

/// Deterministic auto split for the `index`-th of `count` runs (70/15/15).
pub fn auto_split_choice(index: usize, count: usize) -> SplitChoice {
    if count <= 1 {
        return SplitChoice::Train;
    }
    let frac = (index as f32 + 0.5) / count as f32;
    if frac < 0.70 {
        SplitChoice::Train
    } else if frac < 0.85 {
        SplitChoice::Val
    } else {
        SplitChoice::Test
    }
}

/// Build train/val/test splits from sorted run ids and optional explicit choices.
pub fn assign_splits(run_ids: &[String], choices: &BTreeMap<String, SplitChoice>) -> Splits {
    let unique: BTreeSet<&String> = run_ids.iter().collect();
    let ids: Vec<&String> = unique.into_iter().collect();
    let count = ids.len();
    let mut splits = Splits::default();
    for (index, id) in ids.iter().enumerate() {
        let choice = choices
            .get(*id)
            .copied()
            .unwrap_or(SplitChoice::Auto);
        let choice = match choice {
            SplitChoice::Auto => auto_split_choice(index, count),
            other => other,
        };
        let member = MemberRef::new((*id).clone());
        match choice {
            SplitChoice::Train | SplitChoice::Auto => splits.train.push(member),
            SplitChoice::Val => splits.val.push(member),
            SplitChoice::Test => splits.test.push(member),
        }
    }
    splits
}

/// Default JSONL export target for a dataset version.
pub fn default_export_path(root: &Path, name: &str, version: u32) -> PathBuf {
    root.join("exports").join(format!("{name}-v{version}.jsonl"))
}

/// Create the next dataset version from `run_ids`, computing stats/lineage from
/// the real run manifests, and save it via `save_dataset`.
pub fn build_and_save_dataset(
    root: &Path,
    name: &str,
    kind: DatasetKind,
    run_ids: &[String],
    choices: &BTreeMap<String, SplitChoice>,
    tags: &[String],
    notes: &str,
) -> Result<DatasetManifest, DataError> {
    let unique: BTreeSet<String> = run_ids
        .iter()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .collect();
    if unique.is_empty() {
        return Err(DataError::new("dataset needs at least one selected run"));
    }
    let ids: Vec<String> = unique.into_iter().collect();
    let store = RunStore::new(root);
    let mut scenario_hashes = BTreeSet::new();
    let mut final_hashes = BTreeSet::new();
    let mut entity_total: u64 = 0;
    for id in &ids {
        let run = store.load_run(id)?;
        scenario_hashes.insert(run.manifest.scenario_hash);
        final_hashes.insert(run.manifest.final_state_hash);
        entity_total += run.manifest.entity_count as u64;
    }
    let members: Vec<MemberRef> = ids.iter().map(|id| MemberRef::new(id.clone())).collect();
    let splits = assign_splits(&ids, choices);
    let mut tag_list: Vec<String> = tags
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    tag_list.sort();
    tag_list.dedup();
    let version = latest_version(root, name)? + 1;
    let mut manifest = DatasetManifest {
        format_version: DATASET_FORMAT_VERSION,
        name: name.to_string(),
        version,
        kind,
        description: String::new(),
        members,
        splits,
        tags: tag_list,
        notes: notes.to_string(),
        stats: DatasetStats::default(),
        lineage: DatasetLineage::default(),
        created_at: None,
        record_schema: RECORD_SCHEMA.to_string(),
    };
    // `select_records` resolves splits/members against the actual run data, so
    // invalid run contents or missing files fail here before saving.
    let selected = select_records(root, &manifest)?;
    let mut split_record_counts = BTreeMap::new();
    for split in ["train", "val", "test"] {
        let n = selected.iter().filter(|r| r.split == split).count() as u64;
        if n > 0 || split == "train" {
            split_record_counts.insert(split.to_string(), n);
        }
    }
    manifest.stats = DatasetStats {
        run_count: ids.len(),
        record_count: selected.len() as u64,
        entity_count_at_start: entity_total,
        split_record_counts,
    };
    manifest.lineage = DatasetLineage {
        run_ids: ids,
        scenario_hashes: scenario_hashes.into_iter().collect(),
        final_state_hashes: final_hashes.into_iter().collect(),
    };
    save_dataset(root, &manifest)?;
    Ok(manifest)
}

/// State of the Data workspace (library tree + runs/datasets views).
/// Cap height for compact browsable lists (leaves room below for filters/status).
pub const COMPACT_LIST_MAX_HEIGHT: f32 = 320.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunListRow {
    pub id: String,
    pub name: String,
    pub source: String,
    pub scenario: String,
    pub seed: u64,
    pub steps: u64,
    pub entities: usize,
    pub outcome: String,
    pub run_type: String,
    pub tags: Vec<String>,
}

/// Scenario short label: file stem (or full path when short).
pub fn scenario_short(path: &str) -> String {
    if path.is_empty() {
        return "—".to_owned();
    }
    std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
        .to_owned()
}

/// Compact run row for list browsing: outcome when game metadata exists,
/// otherwise the short final state hash (plus short data hash suffix? keep hash).
pub fn compact_run_row(run: &RunManifest) -> RunListRow {
    let outcome = match &run.game {
        Some(game) => format!("{} · {} ticks", game.status, game.ticks),
        None => format!("hash {}", short_hash(&run.final_state_hash)),
    };
    RunListRow {
        id: run.run_id.clone(),
        name: run.run_id.clone(),
        source: run.source.as_str().to_owned(),
        scenario: scenario_short(&run.scenario_path),
        seed: run.seed,
        steps: run.steps,
        entities: run.entity_count,
        outcome,
        run_type: run_type_chip(run).to_owned(),
        tags: run.tags.clone(),
    }
}

pub fn short_hash(hash: &str) -> String {
    if hash.len() > 8 {
        hash[hash.len() - 8..].to_owned()
    } else {
        hash.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetListRow {
    pub name: String,
    pub latest_version: u32,
    pub kind: String,
    pub runs: usize,
    pub records: u64,
    pub tags: Vec<String>,
}

pub fn compact_dataset_row(manifest: &DatasetManifest) -> DatasetListRow {
    DatasetListRow {
        name: manifest.name.clone(),
        latest_version: manifest.version,
        kind: manifest.kind.as_str().to_owned(),
        runs: manifest.stats.run_count.max(manifest.members.len()),
        records: manifest.stats.record_count,
        tags: manifest.tags.clone(),
    }
}

/// Filtered/opened state transitions (pure, testable): open a run detail.
pub fn open_run_state(opened: &mut Option<String>, id: &str) {
    *opened = Some(id.to_owned());
}
/// Back from a run detail to the compact list.
pub fn back_run_state(opened: &mut Option<String>) {
    *opened = None;
}
pub fn open_dataset_state(opened: &mut Option<(String, u32)>, name: &str, version: u32) {
    *opened = Some((name.to_owned(), version));
}
pub fn back_dataset_state(opened: &mut Option<(String, u32)>) {
    *opened = None;
}
pub fn open_experiment_state(opened: &mut Option<String>, id: &str) {
    *opened = Some(id.to_owned());
}
pub fn back_experiment_state(opened: &mut Option<String>) {
    *opened = None;
}

/// Scroll region configuration for compact lists: capped height, no shrink,
/// always-visible scrollbar track.
pub fn compact_scroll_config() -> eframe::egui::ScrollArea {
    eframe::egui::ScrollArea::vertical()
        .max_height(COMPACT_LIST_MAX_HEIGHT)
        .auto_shrink([false, false])
        .scroll_bar_visibility(eframe::egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
}

fn compact_badge(ui: &mut eframe::egui::Ui, text: &str, color: eframe::egui::Color32) {
    use eframe::egui;
    ui.label(
        egui::RichText::new(text)
            .size(10.0)
            .color(color)
            .background_color(crate::RAISED),
    );
}

fn compact_header(ui: &mut eframe::egui::Ui, title: &str, count: usize) {
    use eframe::egui;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{title} · {count}"))
                .size(11.5)
                .strong()
                .color(crate::PURPLE_SOFT),
        );
    });
}

/// Run type chip: Game when the run has game metadata (play/objective session),
/// Simulation otherwise (old manifests without a run_type default to Simulation).
pub fn run_type_chip(run: &RunManifest) -> &'static str {
    run.run_type.as_str()
}

/// Root marker `<store>/generated.toml`: marks the whole store as generated
/// demo/test data (not real simulation/game captures).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeneratedMarker {
    pub kind: String,
    pub purpose: String,
    pub note: String,
}

/// Parse a `generated.toml` marker (simple `key = value` lines; comments and
/// quoted strings supported). Returns `Some` only when the file explicitly
/// says `generated = true`; missing/malformed/false yields `None`.
pub fn parse_generated_marker(text: &str) -> Option<GeneratedMarker> {
    let mut generated = false;
    let mut marker = GeneratedMarker::default();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Strip trailing comments (outside quotes) crudely.
        let line = match line.find(" #") {
            Some(i) => &line[..i],
            None => line,
        };
        let Some((k, v)) = line.split_once('=') else { continue };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().trim_matches(',').trim();
        let unquoted = if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val[1..val.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\")
        } else {
            val.to_owned()
        };
        match key.as_str() {
            "generated" => generated = matches!(unquoted.to_ascii_lowercase().as_str(), "true" | "yes" | "1"),
            "kind" => marker.kind = unquoted,
            "purpose" => marker.purpose = unquoted,
            "note" => marker.note = unquoted,
            _ => {}
        }
    }
    if generated { Some(marker) } else { None }
}

/// Load the root marker; `None` when the store has no `generated.toml` (or it
/// does not set `generated = true`).
pub fn load_generated_marker(root: &Path) -> Option<GeneratedMarker> {
    let text = std::fs::read_to_string(root.join("generated.toml")).ok()?;
    parse_generated_marker(&text)
}

/// True when a single tag marks generated demo data (`generated=yes` /
/// `generated=true`), case-insensitive.
pub fn tag_is_generated(tag: &str) -> bool {
    matches!(
        tag.trim().to_ascii_lowercase().as_str(),
        "generated=yes" | "generated=true" | "generated=1"
    )
}

/// True when any tag marks the item as generated demo data.
pub fn tags_generated(tags: &[String]) -> bool {
    tags.iter().any(|t| tag_is_generated(t))
}

/// Tags shown as generic chips: the `generated=...` marker tag is replaced by
/// the dedicated `generated` chip.
pub fn visible_tag_chips(tags: &[String]) -> Vec<&str> {
    tags.iter().map(String::as_str).filter(|t| !tag_is_generated(t)).collect()
}

/// Data type filter: top-bar `Simulation | Game` switch in Data mode. It
/// replaces the old `Game data` / `Simulation data` smart views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataRunType {
    Simulation,
    Game,
}

impl DataRunType {
    pub const ALL: [DataRunType; 2] = [DataRunType::Simulation, DataRunType::Game];
    pub fn label(self) -> &'static str {
        match self {
            DataRunType::Simulation => "Simulation",
            DataRunType::Game => "Game",
        }
    }
    pub fn run_type_str(self) -> &'static str {
        match self {
            DataRunType::Simulation => "simulation",
            DataRunType::Game => "game",
        }
    }
}

/// True when `run` belongs to the selected data type (legacy manifests
/// without a `run_type` default to Simulation).
pub fn run_matches_type(run: &RunManifest, ty: DataRunType) -> bool {
    match ty {
        DataRunType::Game => run_type_chip(run) == "game",
        DataRunType::Simulation => run_type_chip(run) != "game",
    }
}

/// Runs belonging to `ty` (clone of the filtered slice).
pub fn typed_runs(runs: &[RunManifest], ty: DataRunType) -> Vec<RunManifest> {
    runs.iter().filter(|r| run_matches_type(r, ty)).cloned().collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartView {
    All,
    Unassigned,
    InDatasets,
    Won,
    Lost,
    NeedsReview,
}

impl SmartView {
    pub const ALL: [SmartView; 6] = [
        SmartView::All,
        SmartView::Unassigned,
        SmartView::InDatasets,
        SmartView::Won,
        SmartView::Lost,
        SmartView::NeedsReview,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All runs",
            Self::Unassigned => "Unassigned",
            Self::InDatasets => "In datasets",
            Self::Won => "Won",
            Self::Lost => "Lost",
            Self::NeedsReview => "Needs review",
        }
    }
}

/// Smart views available for a data type: game outcomes (`Won`/`Lost`) only
/// make sense for Game runs.
pub fn smart_views_for_type(ty: DataRunType) -> &'static [SmartView] {
    const SIM: [SmartView; 4] = [
        SmartView::All,
        SmartView::Unassigned,
        SmartView::InDatasets,
        SmartView::NeedsReview,
    ];
    const GAME: [SmartView; 6] = [
        SmartView::All,
        SmartView::Unassigned,
        SmartView::InDatasets,
        SmartView::Won,
        SmartView::Lost,
        SmartView::NeedsReview,
    ];
    match ty {
        DataRunType::Simulation => &SIM,
        DataRunType::Game => &GAME,
    }
}

pub fn smart_view_matches(
    view: SmartView,
    run: &RunManifest,
    dataset_runs: &BTreeSet<String>,
) -> bool {
    match view {
        SmartView::All => true,
        SmartView::Unassigned => !dataset_runs.contains(&run.run_id),
        SmartView::InDatasets => dataset_runs.contains(&run.run_id),
        SmartView::Won => run.game.as_ref().is_some_and(|g| g.status == "Won"),
        SmartView::Lost => run.game.as_ref().is_some_and(|g| g.status == "Lost"),
        SmartView::NeedsReview => run.tags.is_empty() || run.scenario_path.is_empty(),
    }
}

pub fn smart_view_counts(
    runs: &[RunManifest],
    dataset_runs: &BTreeSet<String>,
) -> Vec<(SmartView, usize)> {
    SmartView::ALL
        .iter()
        .map(|v| (*v, runs.iter().filter(|r| smart_view_matches(*v, r, dataset_runs)).count()))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunFacets {
    pub run_types: BTreeSet<String>,
    pub sources: BTreeSet<String>,
    pub scenarios: BTreeSet<String>,
    pub outcomes: BTreeSet<String>,
    pub tags: BTreeSet<String>,
    /// Restrict to the most recent 20 runs in the loaded list.
    pub recent: bool,
}

pub fn facet_outcome(run: &RunManifest) -> Option<String> {
    run.game.as_ref().map(|g| g.status.to_lowercase())
}

/// Facet values with counts, sorted by count (desc) then value; the `Type`
/// facet is replaced by the top-bar `Simulation | Game` switch.
pub fn facet_value_counts(runs: &[RunManifest]) -> BTreeMap<&'static str, Vec<(String, usize)>> {
    fn bump(map: &mut BTreeMap<String, usize>, key: String) {
        *map.entry(key).or_insert(0) += 1;
    }
    fn sorted(map: BTreeMap<String, usize>) -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = map.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }
    let (mut sources, mut scenarios, mut outcomes, mut tags) = (
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    for r in runs {
        bump(&mut sources, r.source.as_str().to_owned());
        bump(&mut scenarios, scenario_short(&r.scenario_path));
        if let Some(o) = facet_outcome(r) {
            bump(&mut outcomes, o);
        }
        for t in &r.tags {
            bump(&mut tags, t.clone());
        }
    }
    let mut out: BTreeMap<&'static str, Vec<(String, usize)>> = BTreeMap::new();
    out.insert("Source", sorted(sources));
    out.insert("Scenario", sorted(scenarios));
    if !outcomes.is_empty() {
        out.insert("Outcome", sorted(outcomes));
    }
    if !tags.is_empty() {
        out.insert("Tags", sorted(tags));
    }
    out
}

/// Facet values without counts (sorted).
pub fn facet_values(runs: &[RunManifest]) -> BTreeMap<&'static str, Vec<String>> {
    facet_value_counts(runs)
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().map(|(s, _)| s).collect()))
        .collect()
}

/// Rows shown inside an expanded facet: `(value, count, selected)` plus the
/// number of hidden rows. Search (non-empty) shows all matches; otherwise the
/// top 6 count-sorted rows plus any selected value beyond the cut, with the
/// rest behind `+N more` (`show_all` expands them).
pub fn facet_visible_values(
    values: &[(String, usize)],
    selected: &BTreeSet<String>,
    show_all: bool,
    search: &str,
) -> (Vec<(String, usize, bool)>, usize) {
    let q = search.trim().to_lowercase();
    if !q.is_empty() {
        let rows = values
            .iter()
            .filter(|(v, _)| v.to_lowercase().contains(&q))
            .map(|(v, c)| (v.clone(), *c, selected.contains(v)))
            .collect();
        return (rows, 0);
    }
    if show_all {
        let rows = values.iter().map(|(v, c)| (v.clone(), *c, selected.contains(v))).collect();
        return (rows, 0);
    }
    const TOP: usize = 6;
    let mut rows = Vec::new();
    let mut hidden = 0usize;
    for (i, (v, c)) in values.iter().enumerate() {
        if i < TOP || selected.contains(v) {
            rows.push((v.clone(), *c, selected.contains(v)));
        } else {
            hidden += 1;
        }
    }
    (rows, hidden)
}

/// Center-list filter: text search + smart view + facets (OR within a facet,
/// AND across facets) + optional Recent (last 20).
pub fn filter_runs_smart(
    runs: &[RunManifest],
    query: &str,
    view: SmartView,
    facets: &RunFacets,
    dataset_runs: &BTreeSet<String>,
) -> Vec<RunManifest> {
    let mut out: Vec<RunManifest> = filter_runs(runs, query, None)
        .into_iter()
        .filter(|r| smart_view_matches(view, r, dataset_runs))
        .filter(|r| {
            if !facets.run_types.is_empty() && !facets.run_types.contains(run_type_chip(r)) {
                return false;
            }
            if !facets.sources.is_empty() && !facets.sources.contains(r.source.as_str()) {
                return false;
            }
            if !facets.scenarios.is_empty()
                && !facets.scenarios.contains(&scenario_short(&r.scenario_path))
            {
                return false;
            }
            if !facets.outcomes.is_empty()
                && !facet_outcome(r).is_some_and(|o| facets.outcomes.contains(&o))
            {
                return false;
            }
            if !facets.tags.is_empty() && !r.tags.iter().any(|t| facets.tags.contains(t)) {
                return false;
            }
            true
        })
        .cloned()
        .collect();
    if facets.recent && out.len() > 20 {
        out = out.split_off(out.len() - 20);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectedCounts {
    pub runs: usize,
    pub game_runs: usize,
    pub simulation_runs: usize,
    pub won: usize,
    pub lost: usize,
    pub running: usize,
    pub sources: usize,
    pub scenarios: usize,
    pub records: u64,
    pub datasets: usize,
}

pub fn collected_counts(runs: &[RunManifest], datasets: &[(String, Vec<u32>)]) -> CollectedCounts {
    let mut c = CollectedCounts {
        runs: runs.len(),
        records: runs.iter().map(|r| r.sample_count).sum(),
        datasets: datasets.len(),
        ..Default::default()
    };
    let mut sources = BTreeSet::new();
    let mut scenarios = BTreeSet::new();
    for r in runs {
        match r.run_type {
            RunType::Game => c.game_runs += 1,
            RunType::Simulation => c.simulation_runs += 1,
        }
        if let Some(g) = &r.game {
            match g.status.as_str() {
                "Won" => c.won += 1,
                "Lost" => c.lost += 1,
                "Running" => c.running += 1,
                _ => {}
            }
        }
        sources.insert(r.source.as_str().to_owned());
        scenarios.insert(scenario_short(&r.scenario_path));
    }
    c.sources = sources.len();
    c.scenarios = scenarios.len();
    c
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedsAction {
    Filter(SmartView),
    FilterScenario(String),
    OpenDataset(String, u32),
    OpenDatasets,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeededGap {
    pub label: String,
    pub action: NeedsAction,
}

/// Computed gap / "Needed" list for the Data left panel. Each gap row maps to
/// a center filter or dataset action; empty list means "nothing needed".
/// Type-aware data coverage hints. `Simulation` never reports game-outcome
/// gaps and an unpopulated `Game` type returns no gaps at all (the center view
/// shows a neutral empty-Game card instead of warning rows).
pub fn needed_gaps(
    runs: &[RunManifest],
    dataset_splits: &[(String, u32, BTreeMap<String, u64>)],
    scenario_names: &[String],
    ty: DataRunType,
) -> Vec<NeededGap> {
    let counts = collected_counts(runs, &[]);
    let mut gaps = Vec::new();
    if ty == DataRunType::Game && counts.game_runs == 0 {
        return gaps;
    }
    if ty == DataRunType::Game {
        if counts.won == 0 {
            gaps.push(NeededGap { label: "no won runs (0)".into(), action: NeedsAction::Filter(SmartView::Won) });
        }
        if counts.lost == 0 {
            gaps.push(NeededGap { label: "no lost runs (0)".into(), action: NeedsAction::Filter(SmartView::Lost) });
        }
    }
    let unassigned = smart_view_counts(runs, &BTreeSet::new())
        .into_iter()
        .find(|(v, _)| *v == SmartView::Unassigned)
        .map(|(_, c)| c)
        .unwrap_or(0);
    if unassigned > 0 {
        gaps.push(NeededGap { label: format!("{unassigned} unassigned run(s)"), action: NeedsAction::Filter(SmartView::Unassigned) });
    }
    let needs_review = smart_view_counts(runs, &BTreeSet::new())
        .into_iter()
        .find(|(v, _)| *v == SmartView::NeedsReview)
        .map(|(_, c)| c)
        .unwrap_or(0);
    if needs_review > 0 {
        gaps.push(NeededGap { label: format!("{needs_review} untagged / needs review"), action: NeedsAction::Filter(SmartView::NeedsReview) });
    }
    // Dataset split gaps: missing train/val/test or unbalanced/low counts.
    if dataset_splits.is_empty() {
        gaps.push(NeededGap { label: "no datasets yet".into(), action: NeedsAction::OpenDatasets });
    }
    let mut missing: Vec<(String, u32)> = Vec::new();
    let mut unbalanced: Vec<(String, u32)> = Vec::new();
    for (name, ver, splits) in dataset_splits {
        let train = *splits.get("train").unwrap_or(&0);
        let val = *splits.get("val").unwrap_or(&0);
        let test = *splits.get("test").unwrap_or(&0);
        if train == 0 || val == 0 || test == 0 {
            missing.push((name.clone(), *ver));
            continue;
        }
        let max = train.max(val).max(test);
        let min = train.min(val).min(test);
        if min < 2 || max > 2 * min + 1 {
            unbalanced.push((name.clone(), *ver));
        }
    }
    if let Some((name, ver)) = missing.first() {
        gaps.push(NeededGap {
            label: format!("{} dataset(s) missing a split", missing.len()),
            action: NeedsAction::OpenDataset(name.clone(), *ver),
        });
    }
    if let Some((name, ver)) = unbalanced.first() {
        gaps.push(NeededGap {
            label: format!("{} unbalanced / low-split dataset(s)", unbalanced.len()),
            action: NeedsAction::OpenDataset(name.clone(), *ver),
        });
    }
    let run_scenarios: BTreeSet<String> = runs.iter().map(|r| scenario_short(&r.scenario_path)).collect();
    for sc in scenario_names {
        let stem = std::path::Path::new(sc)
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or(sc)
            .to_owned();
        if !run_scenarios.contains(&stem) {
            gaps.push(NeededGap {
                label: format!("no runs for scenario {stem}"),
                action: NeedsAction::FilterScenario(stem),
            });
        }
    }
    gaps
}

/// Active toolbar filter chips (smart view + facet selections), each removable.
pub fn active_filter_chips(view: SmartView, facets: &RunFacets) -> Vec<(String, String)> {
    let mut chips = Vec::new();
    if view != SmartView::All {
        chips.push(("smart".to_owned(), view.label().to_owned()));
    }
    for t in &facets.run_types {
        chips.push(("type".to_owned(), t.clone()));
    }
    for s in &facets.sources {
        chips.push(("source".to_owned(), s.clone()));
    }
    for s in &facets.scenarios {
        chips.push(("scenario".to_owned(), s.clone()));
    }
    for o in &facets.outcomes {
        chips.push(("outcome".to_owned(), o.clone()));
    }
    for t in &facets.tags {
        chips.push(("tag".to_owned(), t.clone()));
    }
    if facets.recent {
        chips.push(("recent".to_owned(), "last 20".to_owned()));
    }
    chips
}

pub fn remove_filter_chip(kind: &str, value: &str, view: &mut SmartView, facets: &mut RunFacets) {
    match kind {
        "smart" => *view = SmartView::All,
        "type" => { facets.run_types.remove(value); }
        "source" => { facets.sources.remove(value); }
        "scenario" => { facets.scenarios.remove(value); }
        "outcome" => { facets.outcomes.remove(value); }
        "tag" => { facets.tags.remove(value); }
        "recent" => facets.recent = false,
        _ => {}
    }
}

/// Repository scenarios with run counts (0 => no-data highlight).
pub fn scenario_sources(scenario_names: &[String], runs: &[RunManifest]) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in runs {
        *counts.entry(scenario_short(&r.scenario_path)).or_insert(0) += 1;
    }
    let mut out: Vec<(String, usize)> = scenario_names
        .iter()
        .map(|n| {
            let stem = std::path::Path::new(n)
                .file_stem()
                .and_then(|x| x.to_str())
                .unwrap_or(n)
                .to_owned();
            let c = counts.get(&stem).copied().unwrap_or(0);
            (stem, c)
        })
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn repo_scenario_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("scenarios")
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (name.ends_with(".toml") && !name.ends_with(".game.toml")).then_some(name)
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

pub fn soft_tint(c: eframe::egui::Color32) -> eframe::egui::Color32 {
    style::soft_tint(c)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapSeverity { Critical, Review }
pub fn gap_severity(label: &str) -> GapSeverity {
    // "Critical" here only picks the warm-red accent (an ordinary accent, not
    // an error); pure red stays reserved for real errors.
    let critical = label.contains("missing a split")
        || label.contains("unbalanced")
        || label.contains("no runs for scenario");
    if critical { GapSeverity::Critical } else { GapSeverity::Review }
}
pub fn gap_color(label: &str) -> eframe::egui::Color32 {
    // Accent roles only (warm red / orange are ordinary accents, not errors).
    match gap_severity(label) { GapSeverity::Critical => WARM_RED, GapSeverity::Review => ORANGE }
}
pub fn view_accent_color(view: SmartView) -> eframe::egui::Color32 {
    match view {
        SmartView::Lost => WARM_RED,
        SmartView::NeedsReview | SmartView::Unassigned => ORANGE,
        SmartView::InDatasets => crate::PURPLE_SOFT,
        SmartView::All | SmartView::Won => crate::YELLOW,
    }
}
fn styled_section_header(ui: &mut eframe::egui::Ui, title: &str, badge: Option<usize>, accent: eframe::egui::Color32) {
    use egui::RichText;
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title.to_uppercase()).size(12.0).strong().color(crate::PURPLE_SOFT));
        if let Some(n) = badge {
            style::tint_badge(ui, format!("{n}"), accent);
        }
    });
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), eframe::egui::Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, eframe::egui::Stroke::new(1.0, soft_tint(crate::PURPLE_SOFT)));
}
fn stat_tile(ui: &mut eframe::egui::Ui, value: impl std::fmt::Display, label: &str, color: eframe::egui::Color32) {
    use egui::RichText;
    let resp = eframe::egui::Frame::new().fill(crate::RAISED).stroke(eframe::egui::Stroke::new(1.0, crate::BORDER)).inner_margin(eframe::egui::Margin::symmetric(8, 5)).corner_radius(8.0).show(ui, |ui| {
        ui.set_min_width(82.0);
        ui.label(RichText::new(value.to_string()).size(16.0).strong().color(crate::TEXT));
        ui.label(RichText::new(label.to_uppercase()).size(9.0).color(crate::MUTED));
    });
    let r = resp.response.rect;
    let dim = eframe::egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 150);
    style::paint_accent_bar(ui, r, dim);
}
fn view_pill(ui: &mut eframe::egui::Ui, label: &str, count: usize, selected: bool, accent: eframe::egui::Color32) -> bool {
    use egui::RichText;
    // Neutral surface + subtle yellow border/dot indicator (never a yellow fill).
    let fill = if selected { style::ACTIVE_FILL } else { crate::PANEL };
    let stroke = if selected { eframe::egui::Stroke::new(1.0, crate::YELLOW) } else { eframe::egui::Stroke::new(1.0, crate::BORDER) };
    let mut clicked = false;
    eframe::egui::Frame::new().fill(fill).stroke(stroke).inner_margin(eframe::egui::Margin::symmetric(7, 3)).corner_radius(8.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("●").size(8.0).color(if selected { crate::YELLOW } else { accent }));
            if ui.selectable_label(false, RichText::new(format!("{label} ({count})")).size(11.0).strong().color(crate::TEXT)).clicked() { clicked = true; }
        });
    });
    clicked
}
/// Small `generated` chip for rows/detail/export cards marked as generated
/// demo data (orange accent; never an error colour).
fn generated_chip(ui: &mut egui::Ui) {
    use egui::RichText;
    egui::Frame::new()
        .fill(soft_tint(ORANGE))
        .stroke(egui::Stroke::new(1.0, ORANGE))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .corner_radius(5.0)
        .show(ui, |ui| {
            // Never wrap the chip label inside horizontal_wrapped chip rows.
            ui.add(egui::Label::new(RichText::new("generated").size(9.5).strong().color(ORANGE)).extend());
        });
}

/// Unmistakable but non-error banner for a store with `generated.toml`
/// (orange accent, neutral surface tint; never pure red / heavy yellow).
fn generated_banner(ui: &mut egui::Ui, marker: &GeneratedMarker) {
    use crate::{BORDER, MUTED, PANEL, TEXT};
    use egui::RichText;
    egui::Frame::new()
        .fill(PANEL)
        .stroke(egui::Stroke::new(1.0, ORANGE))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .corner_radius(8.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("●").size(10.0).color(ORANGE).background_color(soft_tint(ORANGE)));
                ui.label(
                    RichText::new("GENERATED DEMO DATA")
                        .size(11.5)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new("Generated test data — not real simulation/game captures")
                        .size(10.0)
                        .color(MUTED),
                );
                let mut meta: Vec<String> = Vec::new();
                if !marker.kind.is_empty() {
                    meta.push(format!("kind {}", marker.kind));
                }
                if !marker.purpose.is_empty() {
                    meta.push(format!("purpose {}", marker.purpose));
                }
                if !meta.is_empty() {
                    ui.label(RichText::new(format!("· {}", meta.join(" · "))).size(9.5).color(MUTED));
                }
                if !marker.note.is_empty() {
                    ui.label(RichText::new(format!("· {}", marker.note)).size(9.5).color(MUTED));
                }
                let _ = BORDER;
            });
        });
}

/// Full-width selectable smart-view row: neutral surface, accent dot, count
/// Full-width selectable smart-view row: neutral surface, accent dot, count
/// on the right; selected = neutral ACTIVE_FILL + yellow left bar/border.
fn view_row(ui: &mut egui::Ui, label: &str, count: usize, selected: bool, accent: eframe::egui::Color32) -> bool {
    use crate::{MUTED, PANEL, TEXT, YELLOW};
    use egui::RichText;
    let (fill, _, border) = style::selected_row_colors(selected, PANEL);
    let out = ui
        .scope(|ui| {
            ui.set_width(ui.available_width());
            egui::Frame::new()
                .fill(if selected { fill } else { PANEL })
                .stroke(if selected { egui::Stroke::new(1.0, border) } else { egui::Stroke::NONE })
                .inner_margin(egui::Margin::symmetric(6, 3))
                .corner_radius(6.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").size(8.0).color(if selected { YELLOW } else { accent }));
                        ui.label(RichText::new(label).size(10.5).strong().color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(count.to_string()).size(9.5).color(MUTED));
                        });
                    });
                })
        })
        .inner;
    style::paint_selected_bar(ui, out.response.rect, selected);
    ui.interact(
        out.response.rect,
        ui.make_persistent_id(("data-view-row", label)),
        egui::Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

/// Full-width checkbox-style row for facet values and the Recent toggle:
/// neutral surface, yellow check/left-bar when selected, count right-aligned.
fn check_row(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    count: Option<usize>,
    selected: bool,
) -> bool {
    use crate::{MUTED, PANEL, TEXT, YELLOW};
    use egui::RichText;
    let (fill, _, border) = style::selected_row_colors(selected, PANEL);
    let out = ui
        .scope(|ui| {
            ui.set_width(ui.available_width());
            egui::Frame::new()
                .fill(if selected { fill } else { PANEL })
                .stroke(if selected { egui::Stroke::new(1.0, border) } else { egui::Stroke::NONE })
                .inner_margin(egui::Margin::symmetric(6, 2))
                .corner_radius(5.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if selected { "▣" } else { "▢" })
                                .size(10.0)
                                .color(if selected { YELLOW } else { MUTED }),
                        );
                        ui.label(RichText::new(label).size(10.5).color(TEXT));
                        if let Some(n) = count {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(n.to_string()).size(9.5).color(MUTED));
                            });
                        }
                    });
                })
        })
        .inner;
    style::paint_selected_bar(ui, out.response.rect, selected);
    ui.interact(out.response.rect, ui.make_persistent_id(("data-check-row", id_salt)), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// In-panel source tab (Runs / Datasets / Experiments / Scenarios): neutral
/// surface, yellow border + bottom bar indicator when active (never a yellow
/// fill — yellow fills stay on the real top bar tabs).
fn source_tab(ui: &mut egui::Ui, label: &str, count: usize, active: bool) -> bool {
    use crate::{MUTED, PANEL, TEXT, YELLOW};
    use egui::RichText;
    let (fill, _, border) = style::selected_row_colors(active, PANEL);
    let resp = ui.add(
        egui::Button::new(
            RichText::new(format!("{label}  {count}"))
                .size(12.5)
                .strong()
                .color(if active { TEXT } else { MUTED }),
        )
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(8.0),
    );
    let _ = YELLOW;
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Neutral empty-state card (title in purple + muted monospace hint lines).
fn empty_state_card(ui: &mut egui::Ui, title: &str, lines: &[String]) {
    use crate::{BORDER, MUTED, PURPLE_SOFT, RAISED};
    use egui::RichText;
    egui::Frame::new()
        .fill(RAISED)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::same(16))
        .corner_radius(10.0)
        .show(ui, |ui| {
            ui.label(RichText::new(title).size(14.0).strong().color(PURPLE_SOFT));
            for l in lines {
                ui.label(RichText::new(l).size(11.0).monospace().color(MUTED));
            }
        });
}

/// Fill/text colors for selectable pills/cards: neutral surface + yellow border
/// indicator when selected (never a yellow fill inside panels).
pub fn analysis_pill_colors(selected: bool) -> (eframe::egui::Color32, eframe::egui::Color32) {
    if selected { (style::ACTIVE_FILL, crate::TEXT) } else { (crate::PANEL, crate::MUTED) }
}

/// Neutral chart bar colour for single-series plots (warm gray, not yellow).
pub const PLOT_NEUTRAL: eframe::egui::Color32 = eframe::egui::Color32::from_rgb(0x6E, 0x69, 0x62);
/// Ordered category/series palette (yellow, orange, warm red, purple-soft).
pub const SERIES_PALETTE: [eframe::egui::Color32; 4] = [
    ORANGE,
    WARM_RED,
    crate::PURPLE_SOFT,
    crate::YELLOW,
];

/// Small accent dot for each plot row in the left panel (ordinary accents;
/// pure red never appears here).
pub fn plot_accent_color(kind: PlotKind) -> eframe::egui::Color32 {
    match kind {
        PlotKind::EntitiesOverTime | PlotKind::SplitCounts => ORANGE,
        PlotKind::SpeedOverTime => WARM_RED,
        PlotKind::OutcomeDistribution => WARM_RED,
        PlotKind::SourceBreakdown => ORANGE,
        PlotKind::FieldRanges => crate::PURPLE_SOFT,
    }
}

/// `(bar/series base, secondary series/accent)` colours per plot:
/// - Entities over time: neutral bars + orange cap accents (no yellow wash);
/// - Mean/max speed: orange mean bars + warm-red max line;
/// - Outcome: Won yellow, Lost warm red, Running orange (see `outcome_bar_color`);
/// - Source breakdown / Split counts / Field ranges: category cycle / orange / purple.
pub fn plot_series_colors(kind: PlotKind) -> (eframe::egui::Color32, eframe::egui::Color32) {
    match kind {
        PlotKind::EntitiesOverTime => (PLOT_NEUTRAL, ORANGE),
        PlotKind::SpeedOverTime => (ORANGE, WARM_RED),
        PlotKind::OutcomeDistribution => (crate::YELLOW, WARM_RED),
        PlotKind::SourceBreakdown => (ORANGE, WARM_RED),
        PlotKind::SplitCounts => (ORANGE, ORANGE),
        PlotKind::FieldRanges => (crate::PURPLE_SOFT, crate::PURPLE_SOFT),
    }
}

/// Outcome bar colour: Won = yellow (primary highlight), Lost = warm red,
/// Running = orange, anything else = purple-soft.
pub fn outcome_bar_color(label: &str) -> eframe::egui::Color32 {
    let l = label.to_ascii_lowercase();
    if l.contains("won") || l.contains("win") {
        crate::YELLOW
    } else if l.contains("lost") || l.contains("lose") || l.contains("fail") {
        WARM_RED
    } else if l.contains("run") || l.contains("progress") {
        ORANGE
    } else {
        crate::PURPLE_SOFT
    }
}

/// Cycled category colour for Source breakdown / split series.
pub fn source_series_color(index: usize) -> eframe::egui::Color32 {
    SERIES_PALETTE[index % SERIES_PALETTE.len()]
}

fn plot_subtitle(kind: PlotKind, snap: &AnalysisSnapshot) -> String {
    match kind {
        PlotKind::EntitiesOverTime | PlotKind::SpeedOverTime => format!("{} samples", snap.records),
        PlotKind::OutcomeDistribution => format!("{} outcomes", snap.outcome.values().sum::<u64>()),
        PlotKind::SourceBreakdown => format!("{} sources", snap.sources.len()),
        PlotKind::SplitCounts => format!("{} splits", snap.splits.len()),
        PlotKind::FieldRanges => format!("{} fields", snap.field_ranges.len()),
    }
}

pub struct DataWorkspace {
    pub root: PathBuf,
    pub runs: Vec<RunManifest>,
    pub datasets: Vec<(String, Vec<u32>)>,
    pub experiments: Vec<ExperimentManifest>,
    pub experiment_query: String,
    pub selected_experiment: Option<String>,
    /// Experiment whose runs are included in the new-dataset form.
    pub include_experiment: Option<String>,
    pub selected_runs: BTreeSet<String>,
    pub selected_dataset: Option<(String, u32)>,
    pub loaded_manifest: Option<DatasetManifest>,
    pub tab: DataTab,
    pub status: String,
    pub status_error: bool,
    pub new_name: String,
    pub new_kind: DatasetKind,
    pub new_tags: String,
    pub new_notes: String,
    pub split_choices: BTreeMap<String, SplitChoice>,
    pub export_path: String,
    /// Search/filter state (runs + datasets).
    pub run_query: String,
    pub run_source_filter: Option<RunSource>,
    pub dataset_query: String,
    /// Inspected run (manifest + loaded records for the drill-down panel).
    pub inspected_run: Option<String>,
    pub run_detail: Option<LoadedRun>,
    /// Analysis-layer statistics for the inspected run and selected dataset.
    pub run_stats: Option<RunStats>,
    pub dataset_coverage: Option<DatasetCoverage>,
    /// Detail view is opened over the list; Back returns to the compact list.
    pub opened_run: Option<String>,
    pub opened_dataset: Option<(String, u32)>,
    pub opened_experiment: Option<String>,
    pub show_dataset_creator: bool,
    /// Root `generated.toml` marker when the store is generated demo data.
    pub generated: Option<GeneratedMarker>,
    /// Top-bar Simulation | Game type filter in Data mode.
    pub run_type: DataRunType,
    /// Left smart views + facets state.
    pub smart_view: SmartView,
    pub facets: RunFacets,
    pub left_facets_open: bool,
    /// Facets redesign state: open accordion section, expanded lists, search.
    pub facet_open: Option<String>,
    pub facet_show_all: BTreeSet<String>,
    pub facet_search: BTreeMap<String, String>,
    pub dataset_run_ids: BTreeSet<String>,
    /// Storage | Analysis sub-mode and analysis view state.
    pub data_section: DataSection,
    pub analysis_exports: Vec<AnalysisSnapshot>,
    pub selected_analysis_export: Option<(String, u32)>,
    pub analysis_plot: Option<PlotKind>,
    pub analysis_records: Vec<Record>,
    /// Last analysis load error (missing mark / missing referenced dataset).
    pub analysis_error: Option<String>,
}

impl DataWorkspace {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut ws = Self {
            root: root.into(),
            runs: Vec::new(),
            datasets: Vec::new(),
            experiments: Vec::new(),
            experiment_query: String::new(),
            selected_experiment: None,
            include_experiment: None,
            selected_runs: BTreeSet::new(),
            selected_dataset: None,
            loaded_manifest: None,
            tab: DataTab::Runs,
            status: String::new(),
            status_error: false,
            new_name: String::new(),
            new_kind: DatasetKind::Demonstrations,
            new_tags: String::new(),
            new_notes: String::new(),
            split_choices: BTreeMap::new(),
            export_path: String::new(),
            run_query: String::new(),
            run_source_filter: None,
            dataset_query: String::new(),
            inspected_run: None,
            run_detail: None,
            run_stats: None,
            dataset_coverage: None,
            opened_run: None,
            opened_dataset: None,
            opened_experiment: None,
            show_dataset_creator: false,
            generated: None,
            run_type: DataRunType::Simulation,
            smart_view: SmartView::All,
            facets: RunFacets::default(),
            left_facets_open: true,
            facet_open: None,
            facet_show_all: BTreeSet::new(),
            facet_search: BTreeMap::new(),
            dataset_run_ids: BTreeSet::new(),
            data_section: DataSection::Storage,
            analysis_exports: Vec::new(),
            selected_analysis_export: None,
            analysis_plot: None,
            analysis_records: Vec::new(),
            analysis_error: None,
        };
        ws.refresh();
        ws.analysis_exports = list_analysis_exports(&ws.root);
        // Auto-select the first export + plot so Analysis displays immediately
        // whenever exports exist (empty states only when none).
        ws.ensure_analysis_selection();
        if let Ok(section) = std::env::var("ENGINE_DEBUG_DATA_SECTION") {
            if section == "analysis" {
                ws.data_section = DataSection::Analysis;
                // Type-filtered auto-selection (never pick another type's export).
                ws.ensure_analysis_selection();
            }
        }
        if std::env::var("ENGINE_DEBUG_EXPORT_ANALYSIS").ok().as_deref() == Some("1") {
            if let Some((name, vs)) = ws.datasets.first().cloned() {
                if let Some(v) = vs.iter().max().copied() {
                    let _ = export_for_analysis(&ws.root, &name, v);
                    ws.analysis_exports = list_analysis_exports(&ws.root);
                    ws.data_section = DataSection::Analysis;
                    ws.select_analysis_export(&name, v);
                    let plots: Vec<PlotKind> = ws
                        .analysis_exports
                        .iter()
                        .find(|e| e.name == name && e.version == v)
                        .map(plots_for_snapshot)
                        .unwrap_or_default();
                    ws.analysis_plot = plots.first().copied();
                }
            }
        }
        if let Ok(ty) = std::env::var("ENGINE_DEBUG_DATA_TYPE") {
            if ty.eq_ignore_ascii_case("game") {
                ws.set_run_type(DataRunType::Game);
            }
        }
        if let Ok(name) = std::env::var("ENGINE_DEBUG_FACET_OPEN") {
            ws.facet_open = Some(name);
        }
        if let Ok(tab) = std::env::var("ENGINE_DEBUG_DATA_TAB") {
            match tab.as_str() {
                "datasets" => ws.tab = DataTab::Datasets,
                "experiments" => ws.tab = DataTab::Experiments,
                "scenarios" => ws.tab = DataTab::Scenarios,
                _ => {}
            }
        }
        if std::env::var("ENGINE_DEBUG_OPEN_RUN").ok().as_deref() == Some("1") {
            if let Some(run) = ws.runs.first().cloned() {
                ws.inspect_run(&run.run_id);
                if ws.run_detail.is_some() {
                    open_run_state(&mut ws.opened_run, &run.run_id);
                }
            }
        }
        if std::env::var("ENGINE_DEBUG_OPEN_DATASET").ok().as_deref() == Some("1") {
            if let Some((name, versions)) = ws.datasets.first().cloned() {
                if let Some(v) = versions.iter().copied().max() {
                    ws.select_dataset(&name, v);
                    open_dataset_state(&mut ws.opened_dataset, &name, v);
                }
            }
        }
        // Hidden screenshot/test hook: exercise the Refresh paths once at
        // startup (Storage refresh + Analysis exports/records reload).
        if std::env::var("ENGINE_DEBUG_REFRESH").ok().as_deref() == Some("1") {
            ws.refresh();
            ws.refresh_analysis_exports();
        }
        ws
    }

    pub fn set_status(&mut self, msg: impl Into<String>, error: bool) {
        self.status = msg.into();
        self.status_error = error;
    }

    /// Reload runs and datasets from disk; errors are reported, never panicked.
    pub fn refresh(&mut self) {
        self.generated = load_generated_marker(&self.root);
        let store = RunStore::new(&self.root);
        let mut errors = Vec::new();
        self.runs = match store.list_runs() {
            Ok(runs) => runs,
            Err(err) => {
                errors.push(format!("runs: {err}"));
                Vec::new()
            }
        };
        self.datasets = match list_datasets(&self.root) {
            Ok(ds) => ds,
            Err(err) => {
                errors.push(format!("datasets: {err}"));
                Vec::new()
            }
        };
        let mut dataset_runs: BTreeSet<String> = BTreeSet::new();
        for (name, versions) in &self.datasets {
            for v in versions {
                if let Ok(m) = load_dataset(&self.root, name, *v) {
                    dataset_runs.extend(m.members.iter().map(|mb| mb.run_id.clone()));
                }
            }
        }
        self.dataset_run_ids = dataset_runs;
        let (experiments, experiment_errors) = load_experiments(&self.root);
        self.experiments = experiments;
        errors.extend(experiment_errors);
        let known_experiments: BTreeSet<String> =
            self.experiments.iter().map(|e| e.experiment_id.clone()).collect();
        self.selected_experiment = self
            .selected_experiment
            .take()
            .filter(|id| known_experiments.contains(id));
        self.opened_experiment = self
            .opened_experiment
            .take()
            .filter(|id| known_experiments.contains(id));
        self.include_experiment = self
            .include_experiment
            .take()
            .filter(|id| known_experiments.contains(id));
        let known: BTreeSet<String> = self.runs.iter().map(|r| r.run_id.clone()).collect();
        self.selected_runs.retain(|id| known.contains(id));
        self.opened_run = self.opened_run.take().filter(|id| known.contains(id));
        self.split_choices.retain(|id, _| known.contains(id));
        if let Some(id) = self.inspected_run.clone() {
            if known.contains(&id) {
                match RunStore::new(&self.root).load_run(&id) {
                    Ok(run) => {
                        self.run_detail = Some(run);
                        match run_stats(&self.root, &id) {
                            Ok(stats) => self.run_stats = Some(stats),
                            Err(err) => {
                                errors.push(format!("run stats {id}: {err}"));
                                self.run_stats = None;
                            }
                        }
                    }
                    Err(err) => {
                        errors.push(format!("run {id}: {err}"));
                        self.run_detail = None;
                        self.run_stats = None;
                    }
                }
            } else {
                self.inspected_run = None;
                self.run_detail = None;
                self.run_stats = None;
            }
        }
        if let Some((name, version)) = self.selected_dataset.clone() {
            let still_there = self
                .datasets
                .iter()
                .any(|(n, vs)| *n == name && vs.contains(&version));
            if still_there {
                if self.opened_dataset.as_ref() != Some(&(name.clone(), version)) {
                    // keep opened dataset only when the same version exists
                }
                match load_dataset(&self.root, &name, version) {
                    Ok(m) => {
                        self.loaded_manifest = Some(m);
                        match dataset_coverage(&self.root, &name, version) {
                            Ok(cov) => self.dataset_coverage = Some(cov),
                            Err(err) => {
                                errors.push(format!("coverage {name} v{version}: {err}"));
                                self.dataset_coverage = None;
                            }
                        }
                    }
                    Err(err) => {
                        errors.push(format!("dataset {name} v{version}: {err}"));
                        self.loaded_manifest = None;
                        self.dataset_coverage = None;
                    }
                }
            } else {
                self.selected_dataset = None;
                self.loaded_manifest = None;
                self.dataset_coverage = None;
            }
        }
        if errors.is_empty() {
            self.set_status(
                format!(
                    "{} run(s), {} dataset(s), {} experiment(s) under {}",
                    self.runs.len(),
                    self.datasets.len(),
                    self.experiments.len(),
                    self.root.display()
                ),
                false,
            );
        } else {
            self.set_status(errors.join(" · "), true);
        }
        self.refresh_analysis_exports();
    }

    /// Select and load a dataset version for the manifest panel.
    pub fn select_dataset(&mut self, name: &str, version: u32) {
        self.selected_dataset = Some((name.to_owned(), version));
        match load_dataset(&self.root, name, version) {
            Ok(manifest) => {
                self.loaded_manifest = Some(manifest);
                match dataset_coverage(&self.root, name, version) {
                    Ok(cov) => self.dataset_coverage = Some(cov),
                    Err(err) => {
                        self.dataset_coverage = None;
                        self.set_status(format!("coverage {name} v{version} failed: {err}"), true);
                    }
                }
                self.tab = DataTab::Datasets;
            }
            Err(err) => {
                self.loaded_manifest = None;
                self.dataset_coverage = None;
                self.set_status(format!("load {name} v{version} failed: {err}"), true);
            }
        }
    }

    /// Load one run's manifest + records for the drill-down preview.
    pub fn inspect_run(&mut self, run_id: &str) {
        match RunStore::new(&self.root).load_run(run_id) {
            Ok(run) => {
                let msg = format!(
                    "inspected {}: {} record(s) ({} steps, sample_every {})",
                    run.manifest.run_id,
                    run.records.len(),
                    run.manifest.steps,
                    run.manifest.sample_every
                );
                self.inspected_run = Some(run_id.to_owned());
                self.run_detail = Some(run);
                match run_stats(&self.root, run_id) {
                    Ok(stats) => self.run_stats = Some(stats),
                    Err(err) => {
                        self.run_stats = None;
                        self.set_status(format!("run stats failed: {err}"), true);
                        return;
                    }
                }
                self.set_status(msg, false);
            }
            Err(err) => {
                self.inspected_run = None;
                self.run_detail = None;
                self.run_stats = None;
                self.set_status(format!("inspect {run_id} failed: {err}"), true);
            }
        }
    }

    /// Run ids to include in a new dataset: selected runs plus the chosen
    /// experiment's runs that exist in this store.
    pub fn dataset_run_ids(&self) -> Vec<String> {
        let mut ids: BTreeSet<String> = self.selected_runs.clone();
        if let Some(exp_id) = &self.include_experiment {
            if let Some(exp) = self
                .experiments
                .iter()
                .find(|e| &e.experiment_id == exp_id)
            {
                ids.extend(experiment_runs_in_store(exp, &self.runs));
            }
        }
        ids.into_iter().collect()
    }

    /// Create a new dataset version from the selected runs and save it.
    pub fn create_dataset_from_selection(&mut self) -> bool {
        let run_ids = self.dataset_run_ids();
        let tags = parse_tags(&self.new_tags);
        let result = {
            let name = self.new_name.trim();
            build_and_save_dataset(
                &self.root,
                name,
                self.new_kind,
                &run_ids,
                &self.split_choices,
                &tags,
                self.new_notes.trim(),
            )
        };
        match result {
            Ok(manifest) => {
                let msg = format!(
                    "created {} v{}: {} record(s) from {} run(s) [{}]",
                    manifest.name,
                    manifest.version,
                    manifest.stats.record_count,
                    manifest.stats.run_count,
                    manifest.kind.as_str()
                );
                self.selected_dataset = Some((manifest.name.clone(), manifest.version));
                self.loaded_manifest = Some(manifest);
                self.tab = DataTab::Datasets;
                self.export_path.clear();
                self.refresh();
                self.set_status(msg, false);
                true
            }
            Err(err) => {
                self.set_status(format!("create dataset failed: {err}"), true);
                false
            }
        }
    }

    /// Export the selected dataset as JSONL to `export_path` (or default).
    pub fn export_selected(&mut self) -> bool {
        let Some((name, version)) = self.selected_dataset.clone() else {
            self.set_status("no dataset selected to export", true);
            return false;
        };
        let path = if self.export_path.trim().is_empty() {
            default_export_path(&self.root, &name, version)
        } else {
            PathBuf::from(self.export_path.trim())
        };
        match export_dataset(&self.root, &name, version, &path) {
            Ok(summary) => {
                self.export_path = summary.path.display().to_string();
                self.set_status(
                    format!(
                        "exported {name} v{version} -> {}: {} lines, {} records, {} runs, {} bytes, hash {}",
                        summary.path.display(),
                        summary.line_count,
                        summary.record_count,
                        summary.run_count,
                        summary.bytes,
                        summary.content_hash
                    ),
                    false,
                );
                true
            }
            Err(err) => {
                self.set_status(format!("export failed: {err}"), true);
                false
            }
        }
    }

}

/// True when an analysis export's member dataset contains runs of `ty`
/// (dataset-level inclusion; marks are never mutated, this is a view filter).
pub fn analysis_export_matches_type(snap: &AnalysisSnapshot, ty: DataRunType) -> bool {
    snap.run_types.get(ty.run_type_str()).copied().unwrap_or(0) > 0
}

/// Analysis exports visible for the active `Simulation | Game` type.
pub fn typed_analysis_exports(
    exports: &[AnalysisSnapshot],
    ty: DataRunType,
) -> Vec<AnalysisSnapshot> {
    exports
        .iter()
        .filter(|s| analysis_export_matches_type(s, ty))
        .cloned()
        .collect()
}

/// Neutral empty-state copy for Analysis when the active type has no exports.
pub fn analysis_empty_state(ty: DataRunType) -> (&'static str, Vec<String>) {
    let (title, hint) = match ty {
        DataRunType::Game => (
            "No Game analysis exports yet",
            "switch to Simulation to see its exports, or export a Game dataset: Storage → Datasets → Export for Analysis",
        ),
        DataRunType::Simulation => (
            "No Simulation analysis exports yet",
            "switch to Game to see its exports, or export a Simulation dataset: Storage → Datasets → Export for Analysis",
        ),
    };
    (title, vec![hint.to_owned()])
}

/// Draw the left library pane (runs + datasets tree, refresh).
impl DataWorkspace {
    /// Runs matching the selected `Simulation | Game` type (cloned slice).
    pub fn typed_runs(&self) -> Vec<RunManifest> {
        typed_runs(&self.runs, self.run_type)
    }

    /// Switch the Data type filter; drops incompatible smart views/selection.
    pub fn set_run_type(&mut self, ty: DataRunType) {
        self.run_type = ty;
        if !smart_views_for_type(ty).contains(&self.smart_view) {
            self.smart_view = SmartView::All;
        }
        self.opened_run = None;
        self.selected_runs.clear();
        // Analysis is filtered by the same type switch: drop stale selection
        // and auto-select the first matching export + plot (or empty state).
        self.selected_analysis_export = None;
        self.analysis_plot = None;
        self.analysis_records.clear();
        self.analysis_error = None;
        self.ensure_analysis_selection();
    }

    /// Analysis exports visible for the active `Simulation | Game` type.
    pub fn typed_analysis_exports(&self) -> Vec<AnalysisSnapshot> {
        typed_analysis_exports(&self.analysis_exports, self.run_type)
    }

    /// Reload analysis export marks + the selected export's records/plots
    /// (read-only; used by Storage `Refresh` and Analysis `Refresh`).
    pub fn refresh_analysis_exports(&mut self) {
        self.analysis_exports = list_analysis_exports(&self.root);
        let typed = self.typed_analysis_exports();
        let keep = self
            .selected_analysis_export
            .clone()
            .filter(|(n, v)| typed.iter().any(|e| e.name == *n && e.version == *v));
        if let Some((n, v)) = keep {
            self.select_analysis_export(&n, v);
        } else {
            self.selected_analysis_export = None;
            self.analysis_plot = None;
            self.analysis_records.clear();
            self.analysis_error = None;
        }
        self.ensure_analysis_selection();
    }

    /// Ensure an export + plot are selected when exports exist (Analysis shows
    /// a plot automatically instead of an empty state). Only exports matching
    /// the active `Simulation | Game` type are eligible.
    pub fn ensure_analysis_selection(&mut self) {
        if self.analysis_exports.is_empty() {
            self.analysis_exports = list_analysis_exports(&self.root);
        }
        let typed = self.typed_analysis_exports();
        let valid = self.selected_analysis_export.as_ref().is_some_and(|(n, v)| {
            typed.iter().any(|e| e.name == *n && e.version == *v)
        });
        if !valid {
            self.selected_analysis_export = None;
            self.analysis_records.clear();
            self.analysis_error = None;
            if let Some(e) = typed.first().cloned() {
                self.select_analysis_export(&e.name, e.version);
            }
        }
        let Some(snap) = self.selected_analysis_export.as_ref().and_then(|(n, v)| {
            typed.iter().find(|e| e.name == *n && e.version == *v)
        }) else {
            self.analysis_plot = None;
            return;
        };
        let plots = plots_for_snapshot(snap);
        if self.analysis_plot.is_none_or(|p| !plots.contains(&p)) {
            self.analysis_plot = plots.first().copied();
        }
    }

    pub fn library_ui(&mut self, ui: &mut egui::Ui) {
        use crate::{BORDER, MUTED, PANEL, PURPLE_SOFT, TEXT, YELLOW};
        use eframe::egui;
        use egui::RichText;
        // Store provenance: generated demo marker vs ordinary collected data.
        if self.generated.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("● GENERATED DEMO DATA")
                        .size(9.5)
                        .strong()
                        .color(ORANGE)
                        .background_color(soft_tint(ORANGE)),
                );
                ui.label(RichText::new("not real captures").size(9.0).color(MUTED));
            });
            ui.add_space(2.0);
        } else {
            ui.label(RichText::new("● COLLECTED DATA").size(9.0).strong().color(MUTED));
            ui.add_space(2.0);
        }
        if self.data_section == DataSection::Analysis {
            self.analysis_left_ui(ui);
            return;
        }
        let runs = self.typed_runs();
        let ty = self.run_type;
        let game_empty = ty == DataRunType::Game && runs.is_empty();
        let cc = collected_counts(&runs, &self.datasets);
        let sv = smart_view_counts(&runs, &self.dataset_run_ids);
        let count_of = |v: SmartView| sv.iter().find(|(k, _)| *k == v).map(|(_, c)| *c).unwrap_or(0);
        // ---- type-aware summary (flat surface, compact 2x2 tile grid) ----
        if game_empty {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .inner_margin(egui::Margin::same(8))
                .corner_radius(8.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("No Game runs yet").size(12.0).strong().color(PURPLE_SOFT));
                    ui.label(
                        RichText::new("record one with: headless record <scenario> --game …")
                            .size(9.5)
                            .monospace()
                            .color(MUTED),
                    );
                });
        } else {
            let unassigned = count_of(SmartView::Unassigned);
            let tiles: Vec<(String, &str, eframe::egui::Color32)> = match ty {
                DataRunType::Simulation => vec![
                    (cc.runs.to_string(), "runs", YELLOW),
                    (cc.records.to_string(), "samples", PURPLE_SOFT),
                    (cc.datasets.to_string(), "datasets", PURPLE_SOFT),
                    (unassigned.to_string(), "unassigned", ORANGE),
                ],
                DataRunType::Game => vec![
                    (cc.game_runs.to_string(), "runs", YELLOW),
                    (cc.won.to_string(), "won", YELLOW),
                    (cc.lost.to_string(), "lost", WARM_RED),
                    (cc.running.to_string(), "running", ORANGE),
                ],
            };
            for pair in tiles.chunks(2) {
                ui.horizontal(|ui| {
                    for (value, label, color) in pair {
                        stat_tile(ui, value, label, *color);
                    }
                });
            }
            match ty {
                DataRunType::Simulation => {
                    let smin = runs.iter().map(|r| r.steps).min().unwrap_or(0);
                    let smax = runs.iter().map(|r| r.steps).max().unwrap_or(0);
                    let emin = runs.iter().map(|r| r.entity_count).min().unwrap_or(0);
                    let emax = runs.iter().map(|r| r.entity_count).max().unwrap_or(0);
                    let seeds: BTreeSet<u64> = runs.iter().map(|r| r.seed).collect();
                    let scen: BTreeSet<String> =
                        runs.iter().map(|r| scenario_short(&r.scenario_path)).collect();
                    let schemas: BTreeSet<&str> = runs
                        .iter()
                        .map(|r| r.record_schema.as_str())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let schema = schemas.iter().next().copied().unwrap_or("—");
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("steps {smin}–{smax} · entities {emin}–{emax}"))
                            .size(9.5)
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!(
                            "scenarios {} · seeds {} · sources {}",
                            scen.len(),
                            seeds.len(),
                            cc.sources
                        ))
                        .size(9.5)
                        .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!(
                            "fields 12 ({schema}) · coverage {}/12",
                            if schemas.is_empty() { 0 } else { 12 }
                        ))
                        .size(9.5)
                        .color(MUTED),
                    );
                }
                DataRunType::Game => {
                    let decided = cc.won + cc.lost;
                    let wr = if decided > 0 {
                        cc.won as f32 / decided as f32 * 100.0
                    } else {
                        0.0
                    };
                    let tags: BTreeSet<&str> = runs.iter().flat_map(|r| r.tags.iter().map(String::as_str)).collect();
                    let scen: BTreeSet<String> =
                        runs.iter().map(|r| scenario_short(&r.scenario_path)).collect();
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!(
                            "win rate {:.0}% · running {} · tagged {}",
                            wr, cc.running,
                            runs.iter().filter(|r| !r.tags.is_empty()).count()
                        ))
                        .size(9.5)
                        .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!(
                            "scenarios {} · sources {} · tags {}",
                            scen.len(),
                            cc.sources,
                            tags.len()
                        ))
                        .size(9.5)
                        .color(MUTED),
                    );
                }
            }
        }
        if game_empty {
            // No gap alarms / empty filter panels for an unpopulated type.
        } else {
            // ---- Smart views (flat rows; Game/Simulation views dropped) ----
            styled_section_header(ui, "Smart views", None, ORANGE);
            let mut pick_view = None;
            for view in smart_views_for_type(ty) {
                let count = count_of(*view);
                if view_row(ui, view.label(), count, self.smart_view == *view, view_accent_color(*view)) {
                    pick_view = Some(*view);
                }
            }
            if let Some(v) = pick_view {
                self.smart_view = v;
                self.tab = DataTab::Runs;
                self.opened_run = None;
            }

            // ---- Facets redesign: collapsible rows, search > 8, top 6 + more ----
            styled_section_header(ui, "Facets", None, ORANGE);
            let facet_counts = facet_value_counts(&runs);
            let mut toggled: Option<(String, String)> = None;
            for (name, values) in &facet_counts {
                let selected_set: &BTreeSet<String> = match *name {
                    "Source" => &self.facets.sources,
                    "Scenario" => &self.facets.scenarios,
                    "Outcome" => &self.facets.outcomes,
                    _ => &self.facets.tags,
                };
                let open = self.facet_open.as_deref() == Some(*name);
                let accent = match *name {
                    "Outcome" => WARM_RED,
                    "Source" => PURPLE_SOFT,
                    _ => ORANGE,
                };
                // Header row: arrow + purple title + count badge (click toggles).
                let mut header_clicked = false;
                let out = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .corner_radius(5.0)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if open { "▾" } else { "▸" }).size(9.5).color(MUTED));
                            ui.label(
                                RichText::new(name.to_uppercase())
                                    .size(10.5)
                                    .strong()
                                    .color(PURPLE_SOFT),
                            );
                            let (n, col) = if selected_set.is_empty() {
                                (values.len(), accent)
                            } else {
                                (selected_set.len(), ORANGE)
                            };
                            style::tint_badge(ui, format!("{n}"), col);
                            if !selected_set.is_empty() {
                                ui.label(
                                    RichText::new(format!("{} selected", selected_set.len()))
                                        .size(9.0)
                                        .color(MUTED),
                                );
                            }
                        });
                    });
                let hresp = ui.interact(
                    out.response.rect,
                    ui.make_persistent_id(("facet-header", *name)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
                if hresp.clicked() {
                    header_clicked = true;
                }
                let _ = header_clicked;
                if ui.input(|i| i.pointer.any_click() && hresp.hovered()) {
                    // handled by hresp.clicked() above
                }
                if hresp.clicked() {
                    self.facet_open = if open { None } else { Some((*name).to_owned()) };
                }
                if !open {
                    continue;
                }
                // Search when the facet has more than 8 values.
                if values.len() > 8 {
                    let q = self.facet_search.entry((*name).to_owned()).or_default();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("find").size(9.5).color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(q)
                                .hint_text(format!("search {}…", name.to_lowercase()))
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
                let search = self.facet_search.get(*name).cloned().unwrap_or_default();
                let show_all = self.facet_show_all.contains(*name);
                let (rows, hidden) = facet_visible_values(values, selected_set, show_all, &search);
                for (val, count, on) in &rows {
                    if check_row(
                        ui,
                        (*name, val.clone()),
                        val,
                        Some(*count),
                        *on,
                    ) {
                        toggled = Some(((*name).to_owned(), val.clone()));
                    }
                }
                if hidden > 0 {
                    if style::neutral_small_button(ui, format!("+{hidden} more")).clicked() {
                        self.facet_show_all.insert((*name).to_owned());
                    }
                } else if show_all && values.len() > 6 && search.trim().is_empty() {
                    if style::neutral_small_button(ui, "Show fewer").clicked() {
                        self.facet_show_all.remove(*name);
                    }
                }
                ui.add_space(2.0);
            }
            if let Some((name, val)) = toggled {
                let set = match name.as_str() {
                    "Source" => &mut self.facets.sources,
                    "Scenario" => &mut self.facets.scenarios,
                    "Outcome" => &mut self.facets.outcomes,
                    _ => &mut self.facets.tags,
                };
                if !set.remove(&val) {
                    set.insert(val);
                }
                self.tab = DataTab::Runs;
                self.opened_run = None;
            }
            if check_row(ui, "recent-20", "Recent (last 20)", None, self.facets.recent) {
                self.facets.recent = !self.facets.recent;
                self.tab = DataTab::Runs;
            }

            // ---- Needed (type-aware; neutral item cards with accent bar) ----
            styled_section_header(ui, "Needed", None, WARM_RED);
            let splits: Vec<(String, u32, BTreeMap<String, u64>)> = self
                .datasets
                .iter()
                .filter_map(|(n, vs)| {
                    let v = *vs.iter().max()?;
                    let m = load_dataset(&self.root, n, v).ok()?;
                    Some((n.clone(), v, m.stats.split_record_counts.clone()))
                })
                .collect();
            let gaps = needed_gaps(&runs, &splits, &repo_scenario_names(), ty);
            let mut gap_action: Option<NeedsAction> = None;
            if gaps.is_empty() {
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .inner_margin(egui::Margin::symmetric(7, 4))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("● nothing needed")
                                .size(10.5)
                                .color(YELLOW)
                                .background_color(soft_tint(YELLOW)),
                        );
                    });
            }
            for gap in gaps {
                let color = gap_color(&gap.label);
                let out = egui::Frame::new()
                    .fill(PANEL)
                    .stroke(egui::Stroke::new(1.0, BORDER))
                    .inner_margin(egui::Margin::symmetric(7, 4))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("•")
                                    .size(10.5)
                                    .strong()
                                    .color(color)
                                    .background_color(soft_tint(color)),
                            );
                            if ui
                                .selectable_label(false, RichText::new(&gap.label).size(10.5).color(TEXT))
                                .clicked()
                            {
                                gap_action = Some(gap.action.clone());
                            }
                        });
                    });
                let r = out.response.rect;
                let dim = eframe::egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 170);
                ui.painter().rect_filled(
                    eframe::egui::Rect::from_min_size(
                        r.min + eframe::egui::vec2(0.0, 3.0),
                        eframe::egui::vec2(2.0, (r.height() - 6.0).max(4.0)),
                    ),
                    1.0,
                    dim,
                );
            }
            if let Some(action) = gap_action {
                match action {
                    NeedsAction::Filter(v) => {
                        self.smart_view = v;
                        self.tab = DataTab::Runs;
                        self.opened_run = None;
                    }
                    NeedsAction::FilterScenario(stem) => {
                        self.facets.scenarios.clear();
                        self.facets.scenarios.insert(stem);
                        self.smart_view = SmartView::All;
                        self.tab = DataTab::Runs;
                    }
                    NeedsAction::OpenDataset(name, ver) => {
                        self.select_dataset(&name, ver);
                        open_dataset_state(&mut self.opened_dataset, &name, ver);
                        self.tab = DataTab::Datasets;
                    }
                    NeedsAction::OpenDatasets => {
                        self.tab = DataTab::Datasets;
                    }
                }
            }
        }
        // ---- footer: root path (muted) + storage actions (single item card) ----
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(PANEL)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(7))
            .corner_radius(8.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(self.root.display().to_string())
                        .size(9.5)
                        .monospace()
                        .color(MUTED),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Open data folder").clicked() {
                        let cmd = crate::palette::open_path_command(&self.root);
                        let _ = cmd
                            .to_command()
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn();
                    }
                    if ui.small_button("Verify store").clicked() {
                        match verify_store(&self.root) {
                            Ok(rep) => self.set_status(
                                format!(
                                    "verify: {} ok / {} failed ({} runs, {} datasets)",
                                    rep.ok_count, rep.failed_count, rep.run_count, rep.dataset_count
                                ),
                                !rep.ok,
                            ),
                            Err(err) => self.set_status(format!("verify failed: {err}"), true),
                        }
                    }
                    if ui.small_button("Refresh").clicked() {
                        self.refresh();
                    }
                });
            });
    }

    /// Draw the center data workspace (runs table / dataset manifest + actions).
    /// Storage starts with the source switcher (`Runs │ Datasets │ Experiments │
    /// Scenarios` with counts) where the old redundant `Data Analysis / Storage`
    /// heading used to be.
    pub fn workspace_ui(&mut self, ui: &mut egui::Ui) {
        use crate::{MUTED, TEXT};
        use eframe::egui;
        use egui::RichText;
        if let Some(marker) = &self.generated {
            generated_banner(ui, marker);
            ui.add_space(4.0);
        }
        if self.data_section == DataSection::Analysis {
            self.analysis_ui(ui);
            return;
        }
        let typed = self.typed_runs();
        // ---- source switcher row (in-panel tabs: neutral + yellow indicator) ----
        ui.horizontal_wrapped(|ui| {
            let scenario_count = repo_scenario_names().len();
            for (label, count, target) in [
                ("Runs", typed.len(), DataTab::Runs),
                ("Datasets", self.datasets.len(), DataTab::Datasets),
                ("Experiments", self.experiments.len(), DataTab::Experiments),
                ("Scenarios", scenario_count, DataTab::Scenarios),
            ] {
                if source_tab(ui, label, count, self.tab == target) {
                    self.tab = target;
                    self.opened_run = None;
                    self.opened_dataset = None;
                    self.opened_experiment = None;
                }
            }
            // type tag on the right (muted; the top bar holds the real switch)
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(self.run_type.label().to_uppercase())
                        .size(9.5)
                        .strong()
                        .color(MUTED),
                );
            });
        });
        ui.add_space(2.0);
        let mut clear_all = false;
        let mut remove_chip: Option<(String, String)> = None;
        ui.horizontal_wrapped(|ui| {
            let chips = active_filter_chips(self.smart_view, &self.facets);
            for (kind, value) in &chips {
                let label = match kind.as_str() {
                    "smart" => format!("view: {value} ×"),
                    "type" => format!("type: {value} ×"),
                    "source" => format!("source: {value} ×"),
                    "scenario" => format!("scenario: {value} ×"),
                    "outcome" => format!("outcome: {value} ×"),
                    "tag" => format!("tag: {value} ×"),
                    _ => format!("{kind}: {value} ×"),
                };
                if ui.small_button(label).clicked() {
                    remove_chip = Some((kind.clone(), value.clone()));
                }
            }
            // Search box bound to the active source list.
            match self.tab {
                DataTab::Runs => {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.run_query)
                            .hint_text("search runs…")
                            .desired_width(200.0),
                    );
                }
                DataTab::Datasets => {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.dataset_query)
                            .hint_text("search datasets…")
                            .desired_width(200.0),
                    );
                }
                DataTab::Experiments => {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.experiment_query)
                            .hint_text("search experiments…")
                            .desired_width(200.0),
                    );
                }
                DataTab::Scenarios => {}
            }
            if !chips.is_empty() || !self.run_query.is_empty() {
                if ui.small_button("Clear").clicked() {
                    clear_all = true;
                }
            }
            if self.tab == DataTab::Datasets {
                if ui.button("+ New dataset").clicked() {
                    self.show_dataset_creator = !self.show_dataset_creator;
                }
            }
        });
        if let Some((k, v)) = remove_chip {
            remove_filter_chip(&k, &v, &mut self.smart_view, &mut self.facets);
        }
        if clear_all {
            self.run_query.clear();
            self.facets = RunFacets::default();
            self.smart_view = SmartView::All;
        }
        let status_rt = RichText::new(&self.status).size(11.5);
        ui.label(if self.status_error {
            style::error_text(status_rt)
        } else {
            status_rt.color(TEXT)
        });
        ui.separator();
        match self.tab {
            DataTab::Runs => self.runs_ui(ui),
            DataTab::Datasets => self.datasets_ui(ui),
            DataTab::Experiments => self.experiments_ui(ui),
            DataTab::Scenarios => self.scenarios_ui(ui),
        }
    }

    fn scenarios_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use eframe::egui;
        use egui::RichText;
        let names = repo_scenario_names();
        let rows = scenario_sources(&names, &self.runs);
        let frame = egui::Frame::new()
            .fill(crate::PANEL)
            .stroke(egui::Stroke::new(1.0, crate::BORDER))
            .inner_margin(egui::Margin::same(8))
            .corner_radius(10.0);
        let mut clicked: Option<String> = None;
        frame.show(ui, |ui| {
            compact_header(ui, "SCENARIOS", rows.len());
            ui.separator();
            compact_scroll_config()
                .id_salt("scenarios_list")
                .show(ui, |ui| {
                    for (idx, (stem, count)) in rows.iter().enumerate() {
                        let active = self.facets.scenarios.contains(stem);
                        let text = if *count == 0 {
                            format!("{stem} · no data")
                        } else {
                            format!("{stem} · {count} run(s)")
                        };
                        if ui
                            .selectable_label(
                                active,
                                RichText::new(text)
                                    .size(11.5)
                                    .monospace()
                                    .color(if *count == 0 { crate::MUTED } else { crate::TEXT }),
                            )
                            .clicked()
                        {
                            clicked = Some(stem.clone());
                        }
                        if idx + 1 < rows.len() {
                            ui.separator();
                        }
                    }
                });
        });
        if let Some(stem) = clicked {
            self.facets.scenarios.clear();
            self.facets.scenarios.insert(stem);
            self.smart_view = SmartView::All;
            self.tab = DataTab::Runs;
        }
    }
}

impl DataWorkspace {
    fn empty_hint(&self, ui: &mut eframe::egui::Ui) {
        empty_state_card(
            ui,
            "No runs yet",
            &[
                self.root.join("runs").display().to_string(),
                format!(
                    "cargo run -q -p headless -- record scenarios/demo.toml --out {} --steps 20",
                    self.root.display()
                ),
            ],
        );
    }

    /// Graceful neutral empty state for the unpopulated Game data type.
    fn empty_game_hint(&self, ui: &mut eframe::egui::Ui) {
        empty_state_card(
            ui,
            "No Game runs yet",
            &[
                format!("record from a scenario with [objective]: headless record <scenario> --game --out {}", self.root.display()),
                "or switch the top-bar type back to Simulation.".to_owned(),
            ],
        );
    }

    fn runs_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PANEL, PURPLE_SOFT, TEXT};
        use eframe::egui;
        use egui::RichText;

        if let Some(id) = self.opened_run.clone() {
            ui.horizontal(|ui| {
                if ui.button("← Back").clicked() {
                    back_run_state(&mut self.opened_run);
                    self.inspected_run = None;
                    self.run_detail = None;
                    self.run_stats = None;
                }
                ui.label(
                    RichText::new(format!("RUN · {id}"))
                        .size(12.0)
                        .strong()
                        .monospace()
                        .color(PURPLE_SOFT),
                );
            });
            self.run_detail_ui(ui);
            if self.inspected_run.is_none() {
                self.opened_run = None;
            }
            return;
        }
        let typed = self.typed_runs();
        if typed.is_empty() {
            if self.run_type == DataRunType::Game {
                self.empty_game_hint(ui);
            } else {
                self.empty_hint(ui);
            }
            return;
        }
        let filtered: Vec<RunManifest> = filter_runs_smart(
            &typed,
            &self.run_query,
            self.smart_view,
            &self.facets,
            &self.dataset_run_ids,
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("search").size(11.0).color(MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.run_query)
                    .hint_text("search runs…")
                    .desired_width(260.0),
            );
            if ui.button("Clear filters").clicked() {
                self.run_query.clear();
                self.facets = RunFacets::default();
                self.smart_view = SmartView::All;
                self.run_source_filter = None;
            }
            ui.label(
                RichText::new(format!("{} of {} match", filtered.len(), typed.len()))
                    .size(11.0)
                    .color(MUTED),
            );
            ui.label(
                RichText::new(format!("{} selected", self.selected_runs.len()))
                    .size(11.0)
                    .color(if self.selected_runs.is_empty() { MUTED } else { TEXT }),
            );
            if ui.button("Select all").clicked() {
                for run in &filtered {
                    self.selected_runs.insert(run.run_id.clone());
                }
            }
            if ui.button("Clear selection").clicked() {
                self.selected_runs.clear();
            }
        });
        ui.add_space(4.0);
        let mut open_run: Option<String> = None;
        let frame = egui::Frame::new()
            .fill(PANEL)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(8))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            compact_header(ui, "RUNS", filtered.len());
            ui.separator();
            if filtered.is_empty() {
                ui.label(RichText::new("no matches").size(11.5).color(MUTED));
                return;
            }
            compact_scroll_config()
                .id_salt("runs_list")
                .show(ui, |ui| {
                    for (idx, run) in filtered.iter().enumerate() {
                        let row = compact_run_row(run);
                        ui.horizontal_wrapped(|ui| {
                            let mut checked = self.selected_runs.contains(&run.run_id);
                            if ui.checkbox(&mut checked, "").changed() {
                                if checked {
                                    self.selected_runs.insert(run.run_id.clone());
                                } else {
                                    self.selected_runs.remove(&run.run_id);
                                }
                            }
                            if ui
                                .selectable_label(
                                    false,
                                    RichText::new(format!(
                                        "{} · {} · {} · {} · seed {} · {} steps · {} ent · {}",
                                        row.name,
                                        row.run_type,
                                        row.source,
                                        row.scenario,
                                        row.seed,
                                        row.steps,
                                        row.entities,
                                        row.outcome
                                    ))
                                    .size(11.5)
                                    .monospace()
                                    .color(TEXT),
                                )
                                .clicked()
                            {
                                open_run = Some(row.id.clone());
                            }
                            // Chip first so horizontal_wrapped moves it to the
                            // next line cleanly instead of overflowing the row.
                            if tags_generated(&row.tags) {
                                generated_chip(ui);
                            }
                            for t in visible_tag_chips(&row.tags) {
                                compact_badge(ui, t, PURPLE_SOFT);
                            }
                        });
                        if run.tags.is_empty() {
                            ui.add_space(2.0);
                        }
                        if idx + 1 < filtered.len() {
                            ui.separator();
                        }
                    }
                });
        });
        if let Some(id) = open_run {
            self.inspect_run(&id);
            if self.run_detail.is_some() {
                open_run_state(&mut self.opened_run, &id);
            }
        }
    }

    /// Drill-down of the inspected run: manifest fields, schema, record preview.
    fn run_detail_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PURPLE_SOFT, RAISED, TEXT};
        use eframe::egui;
        use egui::RichText;

        let Some(detail) = self.run_detail.clone() else {
            return;
        };
        let stats = self.run_stats.clone();
        let series = extract_run_series(&detail.records);
        let m = &detail.manifest;
        ui.add_space(8.0);
        ui.separator();
        let mut close = false;
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("COLLECTED DATA · {}", m.run_id))
                        .size(12.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
                if tags_generated(&m.tags) {
                    generated_chip(ui);
                }
                if ui.small_button("Close").clicked() {
                    close = true;
                }
            });
            egui::Grid::new(format!("run_detail_{}", m.run_id))
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    crate::stat_row(
                        ui,
                        "scenario",
                        if m.scenario_path.is_empty() {
                            "—".to_owned()
                        } else {
                            m.scenario_path.clone()
                        },
                    );
                    crate::stat_row(
                        ui,
                        "source / seed",
                        format!("{} / {}", m.source.as_str(), m.seed),
                    );
                    crate::stat_row(
                        ui,
                        "steps / samples",
                        format!(
                            "{} steps · {} samples (every {} step(s))",
                            m.steps, m.sample_count, m.sample_every
                        ),
                    );
                    crate::stat_row(
                        ui,
                        "entities / timestep",
                        format!("{} entities · {:.4} s per step", m.entity_count, m.fixed_dt),
                    );
                    crate::stat_row(
                        ui,
                        "final state hash",
                        m.final_state_hash.clone(),
                    );
                    crate::stat_row(
                        ui,
                        "initial hash / scenario hash",
                        format!("{} / {}", m.initial_state_hash, m.scenario_hash),
                    );
                    crate::stat_row(
                        ui,
                        "data file",
                        format!("{} (hash {})", m.data_file, m.data_hash),
                    );
                    crate::stat_row(
                        ui,
                        "engine / record schema",
                        format!(
                            "engine {} · manifest v{} · {}",
                            m.engine_version, m.format_version, m.record_schema
                        ),
                    );
                    crate::stat_row(
                        ui,
                        "tags / notes",
                        format!(
                            "{} / {}",
                            if m.tags.is_empty() {
                                "—".to_owned()
                            } else {
                                m.tags.join(", ")
                            },
                            if m.notes.is_empty() { "—" } else { &m.notes }
                        ),
                    );
                    crate::stat_row(
                        ui,
                        "available from",
                        format!(
                            "{} ({} record(s) in memory)",
                            detail.dir.display(),
                            detail.records.len()
                        ),
                    );
                });
            if let Some(stats) = &stats {
                ui.add_space(4.0);
                ui.separator();
                ui.label(
                    RichText::new("RUN STATISTICS")
                        .size(11.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
                egui::Grid::new(format!("run_stats_grid_{}", m.run_id))
                    .num_columns(2)
                    .spacing([12.0, 3.0])
                    .show(ui, |ui| {
                        crate::stat_row(
                            ui,
                            "samples / span",
                            format!(
                                "{} · {}",
                                stats.sample_count,
                                format_run_span(stats)
                            ),
                        );
                        crate::stat_row(
                            ui,
                            "entity count (min / max / last)",
                            format!(
                                "{} / {} / {}",
                                stats.entity_count_min,
                                stats.entity_count_max,
                                stats.entity_count_last
                            ),
                        );
                        crate::stat_row(
                            ui,
                            "mean speed (min / mean / max)",
                            format_numeric_summary(&stats.mean_speed),
                        );
                        crate::stat_row(
                            ui,
                            "max speed (min / mean / max)",
                            format_numeric_summary(&stats.max_speed),
                        );
                        crate::stat_row(
                            ui,
                            "state hashes",
                            format!(
                                "{} distinct · {} changes",
                                stats.state_hash_distinct, stats.state_hash_changes
                            ),
                        );
                        crate::stat_row(
                            ui,
                            "events",
                            format_event_counts(
                                stats.event_count,
                                &stats.event_counts,
                                stats.events_dropped,
                            ),
                        );
                        if let Some(game) = &stats.game {
                            crate::stat_row(ui, "game", format_game_meta(game));
                        }
                        crate::stat_row(
                            ui,
                            "dataset refs",
                            if stats.datasets.is_empty() {
                                "—".to_owned()
                            } else {
                                stats
                                    .datasets
                                    .iter()
                                    .map(|d| {
                                        format!(
                                            "{} v{} [{}]",
                                            d.dataset,
                                            d.version,
                                            d.splits.join("/")
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            },
                        );
                    });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for field in ["px", "py", "pz", "vx", "vy", "vz", "size", "speed"] {
                        if let Some(summary) = stats.entity_fields.get(field) {
                            crate::info_chip(
                                ui,
                                field,
                                format_numeric_summary(summary),
                            );
                        }
                    }
                });
                ui.add_space(4.0);
                run_charts_ui(ui, &series);
            }
            ui.add_space(4.0);
            ui.separator();
            ui.label(
                RichText::new(format!("COLLECTED RECORDS · {} total", detail.records.len()))
                    .size(11.0)
                    .strong()
                    .color(PURPLE_SOFT),
            )
            .on_hover_text(
                "fields: schema, step, sim_tick, time, state_hash, mean_speed, max_speed, entity_count, entities[]{id, px, py, pz, vx, vy, vz, size, speed}, events[], events_dropped, actions[]",
            );
            if detail.records.is_empty() {
                ui.label(RichText::new("no records in this run").size(11.0).color(MUTED));
            }
            let indices = preview_record_indices(detail.records.len(), 3, 3);
            for (pos, idx) in indices.iter().enumerate() {
                if pos > 0 && *idx > indices[pos - 1] + 1 {
                    ui.label(
                        RichText::new(format!(
                            "… {} record(s) omitted …",
                            *idx - indices[pos - 1] - 1
                        ))
                        .size(10.5)
                        .color(MUTED),
                    );
                }
                let rec = &detail.records[*idx];
                ui.label(
                    RichText::new(format_record_summary(rec))
                        .size(11.0)
                        .monospace()
                        .color(TEXT),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "entities: {}",
                            format_entity_sample(rec, 2)
                        ))
                        .size(10.5)
                        .monospace()
                        .color(MUTED),
                    );
                });
            }
        });
        if close {
            self.inspected_run = None;
            self.run_detail = None;
            self.run_stats = None;
            self.opened_run = None;
        }
    }
}

impl DataWorkspace {
    fn experiments_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PURPLE_SOFT, RAISED, TEXT, YELLOW};
        use eframe::egui;
        use egui::RichText;

        let filtered: Vec<ExperimentManifest> =
            filter_experiments(&self.experiments, &self.experiment_query)
                .into_iter()
                .cloned()
                .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("search").size(11.0).color(MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.experiment_query)
                    .hint_text("search experiments…")
                    .desired_width(260.0),
            )
            .on_hover_text("matches id, name, status, base, tags, notes, variants, run ids; also status:completed, tag:demo, id:…");
            if ui.button("Clear filters").clicked() {
                self.experiment_query.clear();
            }
            ui.label(
                RichText::new(format!(
                    "showing {} of {}",
                    filtered.len(),
                    self.experiments.len()
                ))
                .size(11.0)
                .color(MUTED),
            );
        });
        ui.add_space(4.0);
        if let Some(id) = self.opened_experiment.clone() {
            ui.horizontal(|ui| {
                if ui.button("← Back").clicked() {
                    back_experiment_state(&mut self.opened_experiment);
                    self.selected_experiment = None;
                }
                ui.label(
                    RichText::new(format!("EXPERIMENT · {id}"))
                        .size(12.0)
                        .strong()
                        .monospace()
                        .color(PURPLE_SOFT),
                );
            });
            self.selected_experiment = Some(id);
        } else {
        if self.experiments.is_empty() {
            ui.label(RichText::new("No experiments").size(12.0).color(MUTED));
            ui.label(
                RichText::new(format!("{}", self.root.join("experiments").display()))
                    .size(10.5)
                    .monospace()
                    .color(MUTED),
            );
            return;
        }
        let mut open_id: Option<String> = None;
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(8))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            compact_header(ui, "EXPERIMENTS", filtered.len());
            ui.separator();
            if filtered.is_empty() {
                ui.label(RichText::new("no matches").size(11.5).color(MUTED));
                return;
            }
            compact_scroll_config()
                .id_salt("experiments_list")
                .show(ui, |ui| {
        for (idx, exp) in filtered.iter().enumerate() {
            let selected = self.selected_experiment.as_deref() == Some(exp.experiment_id.as_str());
            let _ = selected;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(
                        false,
                        RichText::new(format!(
                            "{} · {} · {} variants · {} runs · base {}",
                            exp.experiment_id,
                            exp.status.as_str(),
                            exp.variant_count,
                            exp.run_ids.len(),
                            exp.base_scenario
                        ))
                        .size(11.5)
                        .monospace()
                        .color(TEXT),
                    )
                    .clicked()
                {
                    open_id = Some(exp.experiment_id.clone());
                }
            });
            if idx + 1 < filtered.len() {
                ui.separator();
            }
        }
                });
        });
        if let Some(id) = open_id {
            self.selected_experiment = Some(id.clone());
            open_experiment_state(&mut self.opened_experiment, &id);
        }
        return;
        }
        let Some(selected_id) = self.opened_experiment.clone().or_else(|| self.selected_experiment.clone()) else {
            return;
        };
        let Some(exp) = self
            .experiments
            .iter()
            .find(|e| e.experiment_id == selected_id)
            .cloned()
        else {
            return;
        };
        ui.separator();
        let known_runs: BTreeSet<String> = self.runs.iter().map(|r| r.run_id.clone()).collect();
        let mut close = false;
        let mut use_for_dataset = false;
        let mut open_run: Option<String> = None;
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("EXPERIMENT · {}", exp.experiment_id))
                        .size(12.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
                if tags_generated(&exp.tags) {
                    generated_chip(ui);
                }
                let exp_rt = RichText::new(exp.status.as_str()).size(11.0);
                ui.label(if exp.status == ExperimentStatus::Completed {
                    exp_rt.color(YELLOW)
                } else {
                    // Failed experiment = failure/error status (pure red).
                    style::error_text(exp_rt)
                });
                if ui.small_button("Use runs for dataset").clicked() {
                    use_for_dataset = true;
                }
                if ui.small_button("Close").clicked() {
                    close = true;
                }
            });
            egui::Grid::new(format!("experiment_grid_{}", exp.experiment_id))
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    crate::stat_row(ui, "name", if exp.name.is_empty() { "—".to_owned() } else { exp.name.clone() });
                    crate::stat_row(ui, "base scenario", exp.base_scenario.clone());
                    crate::stat_row(ui, "base hash", exp.base_scenario_hash.clone());
                    crate::stat_row(
                        ui,
                        "steps / sample_every",
                        format!("{} / {}", exp.steps, exp.sample_every),
                    );
                    crate::stat_row(
                        ui,
                        "variants / runs",
                        format!("{} / {}", exp.variant_count, exp.run_ids.len()),
                    );
                    crate::stat_row(
                        ui,
                        "tags / notes",
                        format!(
                            "{} / {}",
                            if exp.tags.is_empty() { "—".to_owned() } else { exp.tags.join(", ") },
                            if exp.notes.is_empty() { "—" } else { &exp.notes }
                        ),
                    );
                    let present = experiment_runs_in_store(&exp, &self.runs).len();
                    crate::stat_row(
                        ui,
                        "runs in store",
                        format!("{} / {}", present, exp.run_ids.len()),
                    );
                });
            ui.add_space(4.0);
            ui.separator();
            ui.label(
                RichText::new(format!("VARIANTS · {}", exp.variants.len()))
                    .size(11.0)
                    .strong()
                    .color(PURPLE_SOFT),
            );
            for v in &exp.variants {
                let exists = known_runs.contains(&v.run_id);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("#{} {}", v.index, v.name))
                            .size(11.0)
                            .monospace()
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(
                        RichText::new(v.origin.as_str())
                            .size(10.5)
                            .color(PURPLE_SOFT),
                    );
                    ui.label(
                        RichText::new(format!("seed {}", v.seed))
                            .size(10.5)
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format_variant_overrides(&v.overrides))
                            .size(10.5)
                            .monospace()
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!("final {}", v.final_state_hash))
                            .size(10.5)
                            .monospace()
                            .color(TEXT),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            v.run_id,
                            if exists { "in store" } else { "missing" }
                        ))
                        .size(10.5)
                        .monospace()
                        .color(if exists { TEXT } else { MUTED }),
                    );
                    if exists && ui.small_button("Open in Runs").clicked() {
                        open_run = Some(v.run_id.clone());
                    }
                });
            }
        });
        if close {
            self.selected_experiment = None;
            self.opened_experiment = None;
        }
        if use_for_dataset {
            self.include_experiment = Some(exp.experiment_id.clone());
            self.tab = DataTab::Datasets;
            self.set_status(
                format!("dataset form includes experiment {}", exp.experiment_id),
                false,
            );
        } else if let Some(run_id) = open_run {
            self.selected_runs.insert(run_id.clone());
            self.tab = DataTab::Runs;
            self.inspect_run(&run_id);
            if self.run_detail.is_some() {
                open_run_state(&mut self.opened_run, &run_id);
            }
        }
    }

    fn datasets_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PANEL, PURPLE_SOFT, TEXT};
        use eframe::egui;
        use egui::RichText;

        if let Some((name, version)) = self.opened_dataset.clone() {
            ui.horizontal(|ui| {
                if ui.button("← Back").clicked() {
                    back_dataset_state(&mut self.opened_dataset);
                }
                ui.label(
                    RichText::new(format!("DATASET · {name} v{version}"))
                        .size(12.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
            });
            if self.opened_dataset.is_some() {
                if self.loaded_manifest.as_ref().map(|m| (m.name.clone(), m.version))
                    != Some((name.clone(), version))
                {
                    self.select_dataset(&name, version);
                }
                self.manifest_ui(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("export path").size(11.0).color(MUTED));
                    let default = default_export_path(&self.root, &name, version);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.export_path)
                            .hint_text(default.display().to_string())
                            .desired_width(300.0),
                    );
                    if ui.button("Export JSONL").clicked() {
                        self.export_selected();
                    }
                    if ui.button("Export for Analysis").clicked() {
                        self.export_dataset_for_analysis(&name, version);
                    }
                });
                // Analysis is use-only: removing/unmarking the export lives here
                // in Storage dataset detail (next to Export for Analysis).
                let exported = self
                    .analysis_exports
                    .iter()
                    .any(|e| e.name == name && e.version == version);
                ui.horizontal_wrapped(|ui| {
                    if exported {
                        ui.label(
                            RichText::new("Exported for Analysis")
                                .size(10.5)
                                .strong()
                                .color(ORANGE),
                        );
                        if style::neutral_small_button(ui, "Remove from Analysis").clicked() {
                            match remove_analysis_export(&self.root, &name, version) {
                                Ok(()) => {
                                    self.refresh_analysis_exports();
                                    self.set_status(
                                        format!("removed {name} v{version} from Analysis"),
                                        false,
                                    );
                                }
                                Err(err) => self.set_status(
                                    format!("remove from analysis failed: {err}"),
                                    true,
                                ),
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new("not exported for Analysis").size(10.0).color(MUTED),
                        );
                    }
                });
            }
            return;
        }
        let datasets = self.datasets.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("search").size(11.0).color(MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.dataset_query)
                    .hint_text("search datasets…")
                    .desired_width(240.0),
            );
            if ui.button("Clear filters").clicked() {
                self.dataset_query.clear();
            }
            if ui.button("New dataset").clicked() {
                self.show_dataset_creator = !self.show_dataset_creator;
            }
        });
        let filtered = filter_datasets(&self.root, &datasets, &self.dataset_query);
        let mut open_ds: Option<(String, u32)> = None;
        let frame = egui::Frame::new()
            .fill(PANEL)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(8))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            compact_header(ui, "DATASETS", filtered.len());
            ui.separator();
            if self.datasets.is_empty() {
                ui.label(RichText::new("No datasets yet").size(11.5).color(MUTED));
                return;
            }
            if filtered.is_empty() {
                ui.label(RichText::new("no matches").size(11.5).color(MUTED));
                return;
            }
            compact_scroll_config()
                .id_salt("datasets_list")
                .show(ui, |ui| {
                    for (idx, (name, versions)) in filtered.iter().enumerate() {
                        let Some(latest) = versions.iter().copied().max() else { continue };
                        let Ok(m) = load_dataset(&self.root, name, latest) else { continue };
                        let row = compact_dataset_row(&m);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(
                                    false,
                                    RichText::new(format!(
                                        "{} · v{} · {} · {} runs · {} recs",
                                        row.name, row.latest_version, row.kind, row.runs, row.records
                                    ))
                                    .size(11.5)
                                    .monospace()
                                    .color(TEXT),
                                )
                                .clicked()
                            {
                                open_ds = Some((row.name.clone(), row.latest_version));
                            }
                            // Chip first so horizontal_wrapped moves it to the
                            // next line cleanly instead of overflowing the row.
                            if tags_generated(&row.tags) {
                                generated_chip(ui);
                            }
                            for t in visible_tag_chips(&row.tags) {
                                compact_badge(ui, t, PURPLE_SOFT);
                            }
                        });
                        if idx + 1 < filtered.len() {
                            ui.separator();
                        }
                    }
                });
        });
        if self.show_dataset_creator {
            ui.add_space(8.0);
            ui.separator();
            self.new_dataset_form_ui(ui);
        }
        if let Some((name, ver)) = open_ds {
            self.select_dataset(&name, ver);
            open_dataset_state(&mut self.opened_dataset, &name, ver);
        }
    }

}

fn fmt_member(m: &MemberRef) -> String {
    let slice = match (m.step_start, m.step_end) {
        (None, None) => "all".to_owned(),
        (Some(s), None) => format!("{s}.."),
        (None, Some(e)) => format!("..={e}"),
        (Some(s), Some(e)) => format!("{s}..={e}"),
    };
    format!("{} [{slice}]", m.run_id)
}

fn join_limited(items: &[String], limit: usize) -> String {
    if items.is_empty() {
        return "—".to_owned();
    }
    let mut shown: Vec<String> = items.iter().take(limit).cloned().collect();
    if items.len() > limit {
        shown.push(format!("+{} more", items.len() - limit));
    }
    shown.join(", ")
}

impl DataWorkspace {
    pub fn select_analysis_export(&mut self, name: &str, version: u32) {
        self.selected_analysis_export = Some((name.to_owned(), version));
        // Zero-copy backend: records come from the referenced dataset version via
        // engine-data; missing mark/dataset becomes a clear error state.
        match load_export_records(&self.root, name, version) {
            Ok(records) => {
                self.analysis_records = records;
                self.analysis_error = None;
            }
            Err(err) => {
                self.analysis_records.clear();
                self.analysis_error = Some(format!("analysis export {name} v{version}: {err}"));
            }
        }
        let plots = self
            .analysis_exports
            .iter()
            .find(|e| e.name == name && e.version == version)
            .map(plots_for_snapshot)
            .unwrap_or_default();
        if self.analysis_plot.is_none_or(|p| !plots.contains(&p)) {
            self.analysis_plot = plots.first().copied();
        }
    }

    pub fn export_dataset_for_analysis(&mut self, name: &str, version: u32) -> bool {
        match export_for_analysis(&self.root, name, version) {
            Ok(res) => {
                let replaced = res.replaced;
                self.analysis_exports = list_analysis_exports(&self.root);
                let matches_active = self
                    .analysis_exports
                    .iter()
                    .find(|e| e.name == name && e.version == version)
                    .is_some_and(|s| analysis_export_matches_type(s, self.run_type));
                if matches_active {
                    self.select_analysis_export(name, version);
                } else {
                    self.selected_analysis_export = None;
                    self.analysis_plot = None;
                    self.analysis_records.clear();
                    self.analysis_error = None;
                    self.ensure_analysis_selection();
                }
                self.set_status(
                    format!(
                        "analysis export {} v{}: {} records, {} bytes{}",
                        name,
                        version,
                        res.snapshot.records,
                        res.snapshot.bytes,
                        if replaced { " (replaced)" } else { "" }
                    ),
                    false,
                );
                true
            }
            Err(err) => {
                self.set_status(format!("analysis export failed: {err}"), true);
                false
            }
        }
    }

    fn analysis_left_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PANEL, PURPLE_SOFT, YELLOW};
        use eframe::egui;
        use egui::RichText;
        let card = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .inner_margin(egui::Margin::same(8))
                .corner_radius(10.0)
                .show(ui, add);
        };
        let store_generated = self.generated.is_some();
        let typed_exports = self.typed_analysis_exports();
        let ty_label = self.run_type.label();
        // ---- Section 1: Data Storage for Analysis (use-only: exports + Refresh) ----
        card(ui, &mut |ui| {
            styled_section_header(
                ui,
                "Data Storage for Analysis",
                Some(typed_exports.len()),
                PURPLE_SOFT,
            );
            ui.horizontal_wrapped(|ui| {
                if style::neutral_small_button(ui, "Refresh").clicked() {
                    self.refresh_analysis_exports();
                }
            });
            if typed_exports.is_empty() {
                if self.analysis_exports.is_empty() {
                    ui.label(RichText::new("no analysis exports").size(11.0).color(MUTED));
                    ui.label(
                        RichText::new("Storage → Datasets → Export for Analysis")
                            .size(9.5)
                            .color(MUTED),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("No {ty_label} analysis exports yet"))
                            .size(11.0)
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new("switch type or export a matching dataset")
                            .size(9.5)
                            .color(MUTED),
                    );
                }
            } else {
                compact_scroll_config()
                    .id_salt("analysis_exports_scroll")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let exports = typed_exports.clone();
                        for e in &exports {
                            let sel = self.selected_analysis_export == Some((e.name.clone(), e.version));
                            let (fill, text_col) = analysis_pill_colors(sel);
                            // Neutral row; selected = yellow border + left bar.
                            let stroke = egui::Stroke::new(1.0, if sel { YELLOW } else { BORDER });
                            let out = egui::Frame::new()
                                .fill(fill)
                                .stroke(stroke)
                                .inner_margin(egui::Margin::symmetric(7, 5))
                                .corner_radius(8.0)
                                .show(ui, |ui| {
                                    let resp = ui.selectable_label(
                                        false,
                                        RichText::new(format!("{} v{}", e.name, e.version))
                                            .size(11.5)
                                            .strong()
                                            .color(text_col),
                                    );
                                    if resp.clicked() {
                                        self.select_analysis_export(&e.name, e.version);
                                        self.ensure_analysis_selection();
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        style::tint_badge(ui, e.kind.clone(), PURPLE_SOFT);
                                        style::tint_badge(ui, format!("{} recs", e.records), ORANGE);
                                        style::tint_badge(ui, format!("{} B", e.bytes), WARM_RED);
                                        // Exports carry no dataset tags in the
                                        // snapshot; the root marker covers them.
                                        if store_generated {
                                            generated_chip(ui);
                                        }
                                    });
                                });
                            style::paint_selected_bar(ui, out.response.rect, sel);
                            ui.add_space(3.0);
                        }
                    });
            }
        });
        ui.add_space(8.0);
        // ---- Section 2: Plots (separate container, own header) ----
        card(ui, &mut |ui| {
            let snap = self.selected_analysis_export.as_ref().and_then(|(n, v)| {
                typed_exports
                    .iter()
                    .find(|e| e.name == *n && e.version == *v)
                    .cloned()
            });
            let plots: Vec<PlotKind> = snap.as_ref().map(plots_for_snapshot).unwrap_or_default();
            styled_section_header(ui, "Plots", Some(plots.len()), YELLOW);
            if snap.is_none() {
                ui.label(
                    RichText::new(format!("no {ty_label} export selected"))
                        .size(11.0)
                        .color(MUTED),
                );
            } else if plots.is_empty() {
                ui.label(RichText::new("no plots for this export").size(11.0).color(MUTED));
            } else if let Some(snap) = &snap {
                compact_scroll_config()
                    .id_salt("analysis_plots_scroll")
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for p in &plots {
                            let sel = self.analysis_plot == Some(*p);
                            let (fill, text_col) = analysis_pill_colors(sel);
                            let accent = plot_accent_color(*p);
                            let stroke = egui::Stroke::new(1.0, if sel { YELLOW } else { BORDER });
                            let out = egui::Frame::new()
                                .fill(fill)
                                .stroke(stroke)
                                .inner_margin(egui::Margin::symmetric(7, 4))
                                .corner_radius(8.0)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("●").size(8.0).color(if sel { YELLOW } else { accent }));
                                        if ui
                                            .selectable_label(
                                                false,
                                                RichText::new(p.title()).size(11.0).strong().color(text_col),
                                            )
                                            .clicked()
                                        {
                                            self.analysis_plot = Some(*p);
                                        }
                                        ui.label(
                                            RichText::new(plot_subtitle(*p, snap))
                                                .size(9.5)
                                                .color(MUTED)
                                                .background_color(soft_tint(crate::BORDER)),
                                        );
                                    });
                                });
                            style::paint_selected_bar(ui, out.response.rect, sel);
                            ui.add_space(2.0);
                        }
                    });
            }
        });
    }

    fn analysis_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PANEL, PURPLE_SOFT, RAISED, TEXT};
        use eframe::egui;
        use egui::RichText;
        let typed_exports = self.typed_analysis_exports();
        let selected = self
            .selected_analysis_export
            .clone()
            .filter(|(n, v)| typed_exports.iter().any(|e| e.name == *n && e.version == *v));
        let Some((name, ver)) = selected else {
            let (title, lines) = analysis_empty_state(self.run_type);
            empty_state_card(ui, title, &lines);
            return;
        };
        let Some(snap) = typed_exports
            .iter()
            .find(|e| e.name == name && e.version == ver)
            .cloned()
        else {
            let (title, lines) = analysis_empty_state(self.run_type);
            empty_state_card(ui, title, &lines);
            return;
        };
        if let Some(err) = &self.analysis_error {
            egui::Frame::new()
                .fill(crate::RAISED)
                .stroke(egui::Stroke::new(1.0, BORDER))
                .inner_margin(egui::Margin::same(12))
                .corner_radius(8.0)
                .show(ui, |ui| {
                    ui.label(style::error_text(
                        RichText::new(format!("Analysis data unavailable · {err}")).size(11.5),
                    ));
                    ui.label(
                        RichText::new(
                            "Re-export from Storage → Datasets, or remove the stale export there.",
                        )
                        .size(10.5)
                        .color(MUTED),
                    );
                });
            return;
        }
        let Some(plot) = self.analysis_plot else {
            ui.label(RichText::new("Select a plot on the left").size(11.5).color(MUTED));
            return;
        };
        // Legend items (series colours) shown under the plot title.
        let source_legend: Vec<(String, egui::Color32)> = snap
            .sources
            .keys()
            .enumerate()
            .map(|(i, k)| (k.clone(), source_series_color(i)))
            .collect();
        let legend: Vec<(String, egui::Color32)> = match plot {
            PlotKind::EntitiesOverTime => vec![
                ("entities".to_owned(), PLOT_NEUTRAL),
                ("accent".to_owned(), ORANGE),
            ],
            PlotKind::SpeedOverTime => vec![
                ("mean".to_owned(), ORANGE),
                ("max".to_owned(), WARM_RED),
            ],
            PlotKind::OutcomeDistribution => vec![
                ("won".to_owned(), crate::YELLOW),
                ("lost".to_owned(), WARM_RED),
                ("running".to_owned(), ORANGE),
            ],
            PlotKind::SourceBreakdown => source_legend.clone(),
            PlotKind::SplitCounts => vec![("split records".to_owned(), ORANGE)],
            PlotKind::FieldRanges => vec![("range".to_owned(), crate::PURPLE_SOFT)],
        };
        ui.horizontal_top(|ui| {
            let right_w = 230.0;
            let canvas_w = (ui.available_width() - right_w - 12.0).max(200.0);
            ui.allocate_ui_with_layout(
                egui::vec2(canvas_w, 460.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let frame = egui::Frame::new()
                        .fill(RAISED)
                        .stroke(egui::Stroke::new(1.0, BORDER))
                        .inner_margin(egui::Margin::same(12))
                        .corner_radius(10.0);
                    frame.show(ui, |ui| {
                        ui.label(RichText::new(plot.title()).size(13.0).strong().color(PURPLE_SOFT));
                        // Series legend: colour chip + muted label.
                        ui.horizontal_wrapped(|ui| {
                            for (label, color) in &legend {
                                let (chip, _) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(chip, 1.5, *color);
                                ui.label(RichText::new(label).size(9.5).color(MUTED));
                                ui.add_space(4.0);
                            }
                        });
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 370.0),
                            egui::Sense::hover(),
                        );
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 8.0, PANEL);
                        painter.rect_stroke(
                            rect,
                            8.0,
                            egui::Stroke::new(1.0, BORDER),
                            egui::StrokeKind::Inside,
                        );
                        let inner = rect.shrink2(egui::vec2(44.0, 26.0));
                        // Axis frame.
                        painter.line_segment([inner.left_bottom(), inner.left_top()], egui::Stroke::new(1.0, MUTED));
                        painter.line_segment([inner.left_bottom(), inner.right_bottom()], egui::Stroke::new(1.0, MUTED));
                        // Bars: colour chosen per item; optional 2px top accent cap.
                        let draw_bars = |items: &[(String, f64)],
                                         painter: &egui::Painter,
                                         color_of: &dyn Fn(&str, usize) -> egui::Color32,
                                         cap: Option<egui::Color32>,
                                         unit: &str| {
                            if items.is_empty() {
                                return;
                            }
                            let max = items.iter().map(|(_, v)| *v).fold(0.0f64, f64::max).max(1.0);
                            let n = items.len() as f32;
                            let bw = inner.width() / n;
                            for (i, (label, v)) in items.iter().enumerate() {
                                let h = (v / max) as f32 * (inner.height() - 18.0);
                                let x = inner.left() + i as f32 * bw + bw * 0.18;
                                let bar = egui::Rect::from_min_max(
                                    egui::pos2(x, inner.bottom() - h),
                                    egui::pos2(x + bw * 0.64, inner.bottom()),
                                );
                                painter.rect_filled(bar, 3.0, color_of(label, i));
                                if let Some(c) = cap {
                                    let edge = egui::Rect::from_min_max(
                                        bar.min,
                                        egui::pos2(bar.max.x, bar.min.y + 2.0),
                                    );
                                    painter.rect_filled(edge, 1.0, c);
                                }
                                painter.text(
                                    egui::pos2(bar.center().x, bar.top() - 3.0),
                                    egui::Align2::CENTER_BOTTOM,
                                    format!("{v:.0}{unit}"),
                                    egui::FontId::monospace(10.0),
                                    TEXT,
                                );
                                painter.text(
                                    egui::pos2(bar.center().x, inner.bottom() + 4.0),
                                    egui::Align2::CENTER_TOP,
                                    label.chars().take(10).collect::<String>(),
                                    egui::FontId::monospace(9.5),
                                    MUTED,
                                );
                            }
                        };
                        match plot {
                            PlotKind::EntitiesOverTime => {
                                let (steps, vals) = entity_series(&self.analysis_records);
                                let items: Vec<(String, f64)> = steps
                                    .iter()
                                    .zip(vals.iter())
                                    .map(|(s, v)| (format!("{s}"), *v))
                                    .collect();
                                // Neutral bars + orange cap accents (no yellow wash).
                                let (base, cap) = plot_series_colors(plot);
                                draw_bars(&items, &painter, &|_, _| base, Some(cap), "");
                            }
                            PlotKind::SpeedOverTime => {
                                let (steps, mean, max) = speed_series(&self.analysis_records);
                                let (base, line_col) = plot_series_colors(plot);
                                draw_bars(
                                    &steps
                                        .iter()
                                        .zip(mean.iter())
                                        .map(|(s, v)| (format!("{s}"), *v as f64))
                                        .collect::<Vec<_>>(),
                                    &painter,
                                    &|_, _| base,
                                    None,
                                    "",
                                );
                                let pts: Vec<egui::Pos2> = {
                                    let vmax = max.iter().cloned().fold(0.0f32, f32::max).max(0.01);
                                    steps
                                        .iter()
                                        .enumerate()
                                        .map(|(i, _)| {
                                            let x = inner.left()
                                                + (i as f32 / (steps.len().max(1) as f32 - 1.0).max(1.0))
                                                    * inner.width();
                                            let y = inner.bottom()
                                                - (max[i] / vmax) * (inner.height() - 18.0);
                                            egui::pos2(x, y)
                                        })
                                        .collect()
                                };
                                for w in pts.windows(2) {
                                    painter.line_segment([w[0], w[1]], egui::Stroke::new(2.0, line_col));
                                }
                            }
                            PlotKind::OutcomeDistribution => {
                                // Won = yellow, Lost = warm red, Running = orange.
                                draw_bars(
                                    &bars(&snap.outcome),
                                    &painter,
                                    &|label, _| outcome_bar_color(label),
                                    None,
                                    "",
                                );
                                if let Some(wr) = snap.win_rate {
                                    painter.text(
                                        inner.right_top(),
                                        egui::Align2::RIGHT_TOP,
                                        format!("win rate {:.0}%", wr * 100.0),
                                        egui::FontId::monospace(11.0),
                                        TEXT,
                                    );
                                }
                            }
                            PlotKind::SourceBreakdown => draw_bars(
                                &bars(&snap.sources),
                                &painter,
                                &|_, i| source_series_color(i),
                                None,
                                "",
                            ),
                            PlotKind::SplitCounts => {
                                let (base, _) = plot_series_colors(plot);
                                draw_bars(&bars(&snap.splits), &painter, &|_, _| base, None, "");
                            }
                            PlotKind::FieldRanges => {
                                let items: Vec<(String, f64)> = snap
                                    .field_ranges
                                    .iter()
                                    .map(|(k, (a, b))| (k.clone(), (*b - *a) as f64))
                                    .collect();
                                let (base, _) = plot_series_colors(plot);
                                draw_bars(&items, &painter, &|_, _| base, None, "");
                            }
                        }
                    });
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 460.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let frame = egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, BORDER))
                        .inner_margin(egui::Margin::same(8))
                        .corner_radius(8.0);
                    frame.show(ui, |ui| {
                        ui.label(RichText::new("CONFIGS").size(11.0).strong().color(PURPLE_SOFT));
                        ui.label(RichText::new(format!("export · {} v{}", snap.name, snap.version)).size(11.0).color(MUTED));
                        ui.label(RichText::new(format!("kind · {}", snap.kind)).size(10.5).monospace().color(TEXT));
                        ui.label(RichText::new(format!("runs · {}", snap.runs)).size(10.5).monospace().color(TEXT));
                        ui.label(RichText::new(format!("records · {}", snap.records)).size(10.5).monospace().color(TEXT));
                        ui.label(RichText::new(format!("bytes · {}", snap.bytes)).size(10.5).monospace().color(TEXT));
                        ui.label(RichText::new(format!("plot · {}", plot.title())).size(10.5).monospace().color(TEXT));
                        if !snap.run_types.is_empty() {
                            ui.label(RichText::new(format!("types · {:?}", snap.run_types)).size(10.0).monospace().color(MUTED));
                        }
                        ui.add_space(4.0);
                        for (label, color) in &legend {
                            ui.horizontal(|ui| {
                                let (chip, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().rect_filled(chip, 1.5, *color);
                                ui.label(RichText::new(label).size(9.5).color(MUTED));
                            });
                        }
                    });
                },
            );
        });
        let _ = (PURPLE_SOFT, ORANGE);
    }

    fn manifest_ui(&self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PURPLE_SOFT, RAISED};
        use eframe::egui;
        use egui::RichText;

        let Some(m) = self.loaded_manifest.clone() else {
            return;
        };
        let coverage = self.dataset_coverage.clone();
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} v{}", m.name, m.version))
                        .size(14.0)
                        .strong()
                        .color(PURPLE_SOFT),
                );
                if tags_generated(&m.tags) {
                    generated_chip(ui);
                }
                ui.label(
                    RichText::new(m.kind.as_str())
                        .size(11.5)
                        .color(crate::PURPLE_SOFT),
                );
            });
            ui.label(
                RichText::new(format!(
                    "tags: {} · notes: {}",
                    if m.tags.is_empty() {
                        "—".to_owned()
                    } else {
                        m.tags.join(", ")
                    },
                    if m.notes.is_empty() { "—" } else { &m.notes }
                ))
                .size(11.0)
                .color(MUTED),
            );
            let split_counts = ["train", "val", "test"]
                .iter()
                .map(|s| {
                    format!(
                        "{s} {}",
                        m.stats.split_record_counts.get(*s).copied().unwrap_or(0)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            egui::Grid::new(format!("manifest_stats_{}_{}", m.name, m.version))
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    crate::stat_row(
                        ui,
                        "stats",
                        format!(
                            "{} run(s) · {} record(s) · {} entity at start",
                            m.stats.run_count, m.stats.record_count, m.stats.entity_count_at_start
                        ),
                    );
                    crate::stat_row(ui, "split records", split_counts);
                    crate::stat_row(
                        ui,
                        "lineage runs",
                        join_limited(&m.lineage.run_ids, 4),
                    );
                    crate::stat_row(
                        ui,
                        "scenario hashes",
                        join_limited(&m.lineage.scenario_hashes, 3),
                    );
                    crate::stat_row(
                        ui,
                        "final hashes",
                        join_limited(&m.lineage.final_state_hashes, 3),
                    );
                    let members: Vec<String> = m.members.iter().map(fmt_member).collect();
                    crate::stat_row(ui, "members", join_limited(&members, 8));
                    for (label, refs) in [
                        ("split train", &m.splits.train),
                        ("split val", &m.splits.val),
                        ("split test", &m.splits.test),
                    ] {
                        let items: Vec<String> = refs.iter().map(fmt_member).collect();
                        crate::stat_row(ui, label, join_limited(&items, 8));
                    }
                    crate::stat_row(ui, "record schema", m.record_schema.clone());
                });
            if let Some(cov) = &coverage {
                if cov.name == m.name && cov.version == m.version {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(
                        RichText::new("DATASET COVERAGE")
                            .size(11.0)
                            .strong()
                            .color(crate::PURPLE_SOFT),
                    );
                    let seeds: Vec<String> =
                        cov.seeds.iter().map(|s| s.to_string()).collect();
                    let sources: String = if cov.run_sources.is_empty() {
                        "—".to_owned()
                    } else {
                        cov.run_sources
                            .iter()
                            .map(|(k, v)| format!("{k} {v}"))
                            .collect::<Vec<_>>()
                            .join(" · ")
                    };
                    egui::Grid::new(format!("dataset_coverage_{}_{}", m.name, m.version))
                        .num_columns(2)
                        .spacing([12.0, 3.0])
                        .show(ui, |ui| {
                            crate::stat_row(
                                ui,
                                "runs / records",
                                format!("{} / {}", cov.run_count, cov.record_count),
                            );
                            for (split, sc) in &cov.splits {
                                let steps = match (sc.step_min, sc.step_max) {
                                    (Some(a), Some(b)) => format!("steps {a}..={b}"),
                                    _ => "steps —".to_owned(),
                                };
                                crate::stat_row(
                                    ui,
                                    &format!("split {split}"),
                                    format!(
                                        "{} runs · {} records · {steps}",
                                        sc.run_count, sc.record_count
                                    ),
                                );
                            }
                            crate::stat_row(
                                ui,
                                "seeds",
                                join_limited(&seeds, 12),
                            );
                            let step_range = match (cov.step_min, cov.step_max) {
                                (Some(a), Some(b)) => format!("{a}..={b}"),
                                _ => "—".to_owned(),
                            };
                            let run_steps = match (cov.run_steps_min, cov.run_steps_max) {
                                (Some(a), Some(b)) => format!("{a}..={b}"),
                                _ => "—".to_owned(),
                            };
                            crate::stat_row(
                                ui,
                                "steps (records / runs)",
                                format!("{step_range} / {run_steps}"),
                            );
                            crate::stat_row(
                                ui,
                                "entity count (min / max)",
                                format!("{} / {}", cov.entity_count_min, cov.entity_count_max),
                            );
                            crate::stat_row(ui, "sources", sources);
                            if let Some(games) = &cov.games {
                                crate::stat_row(ui, "games", format_game_summary(games));
                            }
                        });
                }
            }
        });
    }

    fn new_dataset_form_ui(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::{BORDER, MUTED, PURPLE, RAISED, TEXT};
        use eframe::egui;
        use egui::RichText;

        const KINDS: [DatasetKind; 5] = [
            DatasetKind::RlTransitions,
            DatasetKind::Demonstrations,
            DatasetKind::SupervisedPairs,
            DatasetKind::Evaluation,
            DatasetKind::Other,
        ];
        let selected_ids = self.dataset_run_ids();
        let experiments: Vec<(String, usize, usize)> = self
            .experiments
            .iter()
            .map(|e| {
                (
                    e.experiment_id.clone(),
                    experiment_runs_in_store(e, &self.runs).len(),
                    e.run_ids.len(),
                )
            })
            .collect();
        let frame = egui::Frame::new()
            .fill(RAISED)
            .stroke(egui::Stroke::new(1.0, BORDER))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(10.0);
        frame.show(ui, |ui| {
            ui.label(
                RichText::new("NEW DATASET")
                    .size(11.0)
                    .strong()
                    .color(PURPLE),
            );
            ui.label(
                RichText::new(format!("{} run(s) for dataset", selected_ids.len()))
                    .size(11.0)
                    .color(MUTED),
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("name").size(11.5).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_name)
                        .hint_text("name")
                        .desired_width(200.0),
                );
                egui::ComboBox::from_id_salt("new_dataset_kind")
                    .selected_text(self.new_kind.as_str())
                    .show_ui(ui, |ui| {
                        for kind in KINDS {
                            ui.selectable_value(&mut self.new_kind, kind, kind.as_str());
                        }
                    });
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("experiment").size(11.5).color(MUTED));
                let mut include = self.include_experiment.clone();
                egui::ComboBox::from_id_salt("new_dataset_experiment")
                    .selected_text(include.as_deref().unwrap_or("none"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut include, None, "none");
                        for (id, present, total) in &experiments {
                            ui.selectable_value(
                                &mut include,
                                Some(id.clone()),
                                format!("{id} ({present}/{total} runs)"),
                            );
                        }
                    });
                if include != self.include_experiment {
                    self.include_experiment = include.clone();
                }
                if self.include_experiment.is_some() && ui.small_button("Clear").clicked() {
                    self.include_experiment = None;
                }
            });
            if !selected_ids.is_empty() {
                ui.label(RichText::new("splits").size(11.0).color(MUTED))
                    .on_hover_text("auto: 70/15/15 by sorted run");
                let ids: Vec<String> = selected_ids.clone();
                egui::ScrollArea::vertical()
                    .id_salt("new_dataset_splits")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for id in &ids {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(id).size(11.0).monospace().color(TEXT));
                                let current = self
                                    .split_choices
                                    .get(id)
                                    .copied()
                                    .unwrap_or(SplitChoice::Auto);
                                let mut choice = current;
                                egui::ComboBox::from_id_salt(format!("split_choice_{id}"))
                                    .selected_text(choice.label())
                                    .show_ui(ui, |ui| {
                                        for candidate in SplitChoice::ALL {
                                            ui.selectable_value(
                                                &mut choice,
                                                candidate,
                                                candidate.label(),
                                            );
                                        }
                                    });
                                if choice != current {
                                    self.split_choices.insert(id.clone(), choice);
                                }
                            });
                        }
                    });
            } else {
                ui.label(
                    RichText::new("select runs or an experiment")
                        .size(11.0)
                        .color(MUTED),
                );
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("tags").size(11.5).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_tags)
                        .hint_text("tags")
                        .desired_width(220.0),
                );
            });
            ui.add(
                egui::TextEdit::multiline(&mut self.new_notes)
                    .hint_text("notes")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            if ui
                .add_enabled(
                    !selected_ids.is_empty(),
                    egui::Button::new("New dataset"),
                )
                .clicked()
            {
                self.create_dataset_from_selection();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::Scenario;
    use engine_core::{Distribution, Region, SpawnRule};
    use engine_data::{EntityRecord, RecorderConfig};

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "engine_app_data_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_scenario(seed: u64) -> Scenario {
        let mut s = Scenario::default();
        s.seed = seed;
        s.fixed_dt = 1.0 / 60.0;
        s.half_extent = 1.0;
        s.spawn_rules.push(SpawnRule {
            kind: "particle".into(),
            count: 4,
            region: Region::Box {
                min: [-0.5, -0.5, -0.5],
                max: [0.5, 0.5, 0.5],
            },
            distribution: Distribution::Uniform,
            overrides: Default::default(),
        });
        s
    }

    fn record_test_run(root: &Path, seed: u64, steps: u64) -> String {
        let scenario = test_scenario(seed);
        let cfg = RecorderConfig {
            steps,
            sample_every: 1,
            source: RunSource::Manual,
            scenario_path: "scenarios/test.toml".into(),
            ..Default::default()
        };
        RunStore::new(root)
            .record(&scenario, &cfg)
            .unwrap()
            .manifest
            .run_id
    }

    #[test]
    fn tags_parse_and_auto_split_are_deterministic() {
        assert_eq!(
            parse_tags(" b, a  a ,, c "),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert!(parse_tags("  , ").is_empty());
        assert_eq!(auto_split_choice(0, 1), SplitChoice::Train);
        let choices: Vec<SplitChoice> = (0..20).map(|i| auto_split_choice(i, 20)).collect();
        assert_eq!(choices.iter().filter(|c| **c == SplitChoice::Train).count(), 14);
        assert_eq!(choices.iter().filter(|c| **c == SplitChoice::Val).count(), 3);
        assert_eq!(choices.iter().filter(|c| **c == SplitChoice::Test).count(), 3);
        let ids = vec!["run-b".to_string(), "run-a".to_string(), "run-a".to_string()];
        let mut explicit = BTreeMap::new();
        explicit.insert("run-a".to_string(), SplitChoice::Test);
        explicit.insert("run-b".to_string(), SplitChoice::Train);
        let splits = assign_splits(&ids, &explicit);
        assert_eq!(splits.test.len(), 1);
        assert_eq!(splits.test[0].run_id, "run-a");
        assert_eq!(splits.train.len(), 1);
        assert_eq!(splits.train[0].run_id, "run-b");
    }

    #[test]
    fn workspace_refreshes_creates_datasets_exports_and_records() {
        let root = temp_root("flow");
        let run_a = record_test_run(&root, 42, 5);
        let run_b = record_test_run(&root, 7, 5);

        let mut ws = DataWorkspace::new(&root);
        assert_eq!(ws.runs.len(), 2);
        assert!(ws.datasets.is_empty());
        assert!(!ws.status_error, "status: {}", ws.status);

        // Run drill-down loads manifest + records from the real store.
        ws.inspect_run(&run_a);
        let detail = ws.run_detail.as_ref().expect("run detail loaded");
        assert_eq!(detail.manifest.run_id, run_a);
        assert_eq!(detail.records.len(), 6);
        assert_eq!(ws.inspected_run.as_deref(), Some(run_a.as_str()));
        let stats = ws.run_stats.as_ref().expect("run stats loaded");
        assert_eq!(stats.sample_count, 6);
        assert_eq!(stats.step_min, 0);
        assert_eq!(stats.step_max, 5);
        assert_eq!(stats.step_span, 5);
        assert!(stats.entity_fields.contains_key("px"));
        assert!(stats.entity_fields.contains_key("speed"));
        let series = extract_run_series(&detail.records);
        assert_eq!(series.len(), 6);
        assert_eq!(series[0].step, 0);
        assert_eq!(series[5].step, 5);
        ws.inspect_run("missing-run");
        assert!(ws.status_error);
        assert!(ws.run_detail.is_none());
        assert!(ws.run_stats.is_none());

        ws.selected_runs.insert(run_a.clone());
        ws.selected_runs.insert(run_b.clone());
        ws.new_name = "demo-set".into();
        ws.new_kind = DatasetKind::Evaluation;
        ws.new_tags = "tag2, tag1 tag2".into();
        ws.new_notes = "unit test dataset".into();
        ws.split_choices.insert(run_a.clone(), SplitChoice::Test);
        ws.split_choices.insert(run_b.clone(), SplitChoice::Train);
        assert!(ws.create_dataset_from_selection(), "status: {}", ws.status);
        let manifest = ws.loaded_manifest.clone().unwrap();
        assert_eq!(manifest.name, "demo-set");
        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.kind, DatasetKind::Evaluation);
        assert_eq!(manifest.tags, vec!["tag1".to_string(), "tag2".to_string()]);
        assert_eq!(manifest.stats.run_count, 2);
        assert_eq!(manifest.stats.record_count, 12);
        assert_eq!(manifest.splits.test.len(), 1);
        assert_eq!(manifest.splits.test[0].run_id, run_a);
        assert_eq!(manifest.splits.train[0].run_id, run_b);
        assert_eq!(manifest.lineage.run_ids.len(), 2);
        let on_disk = load_dataset(&root, "demo-set", 1).unwrap();
        assert_eq!(on_disk, manifest);
        let coverage = ws.dataset_coverage.as_ref().expect("coverage loaded");
        assert_eq!(coverage.run_count, 2);
        assert_eq!(coverage.record_count, 12);
        assert_eq!(coverage.seeds, vec![7, 42]);
        assert_eq!(coverage.splits["train"].record_count, 6);
        assert_eq!(coverage.splits["test"].record_count, 6);
        assert_eq!(coverage.step_min, Some(0));
        assert_eq!(coverage.step_max, Some(5));
        assert_eq!(coverage.entity_count_min, 4);

        ws.export_path.clear();
        assert!(ws.export_selected(), "status: {}", ws.status);
        let export = default_export_path(&root, "demo-set", 1);
        assert!(export.is_file());
        let text = std::fs::read_to_string(&export).unwrap();
        assert_eq!(text.lines().count() as u64, manifest.stats.record_count);
        assert!(text.lines().all(|l| l.contains("\"split\"")));

        // Creating again bumps the dataset version.
        ws.new_tags.clear();
        assert!(ws.create_dataset_from_selection(), "status: {}", ws.status);
        assert_eq!(ws.loaded_manifest.as_ref().unwrap().version, 2);
        ws.refresh();
        assert_eq!(ws.datasets, vec![("demo-set".to_string(), vec![1, 2])]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_selection_and_bad_names_report_errors() {
        let root = temp_root("errors");
        let mut ws = DataWorkspace::new(&root);
        assert!(ws.runs.is_empty());
        ws.new_name = "x".into();
        assert!(!ws.create_dataset_from_selection());
        assert!(ws.status_error);
        assert!(!ws.export_selected());
        assert!(ws.status_error);
        let run = record_test_run(&root, 1, 2);
        ws.selected_runs.insert(run);
        ws.new_name = "../bad".into();
        assert!(!ws.create_dataset_from_selection());
        assert!(ws.status_error);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn run_search_matches_fields_and_source_filter() {
        let root = temp_root("runfilter");
        let scenario = test_scenario(42);
        let cfg = RecorderConfig {
            steps: 20,
            source: RunSource::HumanDemo,
            tags: vec!["demo".into(), "gui".into()],
            notes: "human demonstration run".into(),
            scenario_path: "scenarios/demo.toml".into(),
            ..Default::default()
        };
        let human_id = RunStore::new(&root)
            .record(&scenario, &cfg)
            .unwrap()
            .manifest
            .run_id;
        let manual_id = record_test_run(&root, 7, 5);
        let runs = RunStore::new(&root).list_runs().unwrap();
        assert_eq!(runs.len(), 2);

        let ids = |q: &str, src: Option<RunSource>| -> Vec<String> {
            filter_runs(&runs, q, src)
                .into_iter()
                .map(|r| r.run_id.clone())
                .collect()
        };
        assert!(ids("demo", None).contains(&human_id));
        assert!(!ids("demo", None).contains(&manual_id));
        assert_eq!(ids("source:human_demo", None), vec![human_id.clone()]);
        assert_eq!(ids("tag:gui", None), vec![human_id.clone()]);
        assert_eq!(ids("scenario:demo.toml", None), vec![human_id.clone()]);
        assert_eq!(ids("notes:human", None), vec![human_id.clone()]);
        assert_eq!(ids("seed:7", None), vec![manual_id.clone()]);
        assert_eq!(ids("steps:20", None), vec![human_id.clone()]);
        assert_eq!(
            ids(&format!("id:{manual_id}"), None),
            vec![manual_id.clone()]
        );
        assert_eq!(ids("source:human demo tag:gui", None).len(), 1);
        assert!(ids("nope-not-found", None).is_empty());
        assert_eq!(ids("", Some(RunSource::Manual)), vec![manual_id.clone()]);
        assert_eq!(ids("", Some(RunSource::HumanDemo)), vec![human_id.clone()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dataset_search_matches_name_kind_and_tags() {
        let root = temp_root("dsfilter");
        let run = record_test_run(&root, 3, 4);
        let ids = vec![run];
        let eval = build_and_save_dataset(
            &root,
            "eval-set",
            DatasetKind::Evaluation,
            &ids,
            &BTreeMap::new(),
            &["holdout".to_string()],
            "final eval suite",
        )
        .unwrap();
        let train = build_and_save_dataset(
            &root,
            "train-set",
            DatasetKind::Demonstrations,
            &ids,
            &BTreeMap::new(),
            &["demo".to_string()],
            "human demos",
        )
        .unwrap();
        // Second version of eval-set should also be found.
        build_and_save_dataset(
            &root,
            "eval-set",
            DatasetKind::Evaluation,
            &ids,
            &BTreeMap::new(),
            &["holdout".to_string()],
            "final eval suite",
        )
        .unwrap();
        let datasets = list_datasets(&root).unwrap();
        assert_eq!(
            filter_datasets(&root, &datasets, "").len(),
            2
        );
        assert_eq!(
            filter_datasets(&root, &datasets, "eval"),
            vec![("eval-set".to_string(), vec![1, 2])]
        );
        assert_eq!(
            filter_datasets(&root, &datasets, "kind:demonstrations"),
            vec![("train-set".to_string(), vec![1])]
        );
        assert_eq!(
            filter_datasets(&root, &datasets, "tag:holdout"),
            vec![("eval-set".to_string(), vec![1, 2])]
        );
        assert_eq!(
            filter_datasets(&root, &datasets, "name:train"),
            vec![("train-set".to_string(), vec![1])]
        );
        assert!(filter_datasets(&root, &datasets, "missing").is_empty());
        assert!(dataset_matches_query(&eval, "notes:suite"));
        assert!(!dataset_matches_query(&eval, &format!("tag:{}", train.tags[0])));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn record_preview_formatting_and_indices() {
        let rec = Record {
            schema: RECORD_SCHEMA.to_string(),
            step: 5,
            sim_tick: 5,
            time: 0.126,
            state_hash: "0123456789abcdef".to_string(),
            mean_speed: 0.5,
            max_speed: 0.9,
            entity_count: 3,
            entities: vec![
                EntityRecord {
                    id: 0,
                    px: 0.1,
                    py: 0.2,
                    pz: 0.3,
                    vx: 0.4,
                    vy: 0.0,
                    vz: -0.1,
                    size: 0.05,
                    speed: 0.41,
                },
                EntityRecord {
                    id: 1,
                    px: -0.1,
                    py: 0.0,
                    pz: 0.0,
                    vx: 0.0,
                    vy: 0.2,
                    vz: 0.0,
                    size: 0.04,
                    speed: 0.2,
                },
                EntityRecord {
                    id: 2,
                    px: 0.0,
                    py: 0.0,
                    pz: 0.2,
                    vx: 0.0,
                    vy: 0.0,
                    vz: 0.3,
                    size: 0.06,
                    speed: 0.3,
                },
            ],
            events: vec![
                engine_data::EventRecord {
                    kind: "wall".to_string(),
                    a: 0,
                    b: None,
                    speed: 0.5,
                    axis: Some("x".to_string()),
                    side: Some(1),
                    point: None,
                    normal: None,
                },
                engine_data::EventRecord {
                    kind: "dynamic_pair".to_string(),
                    a: 1,
                    b: Some(2),
                    speed: 0.2,
                    axis: None,
                    side: None,
                    point: None,
                    normal: None,
                },
            ],
            events_dropped: 3,
            actions: Vec::new(),
        };
        let summary = format_record_summary(&rec);
        assert!(summary.contains("step 5"));
        assert!(summary.contains("t=0.13s"));
        assert!(summary.contains("3 entities"));
        assert!(summary.contains("mean 0.500"));
        assert!(summary.contains("max 0.900"));
        assert!(summary.contains("0123456789abcdef"));
        assert!(summary.contains("events 2"));
        assert!(summary.contains("dropped 3"));

        let sample = format_entity_sample(&rec, 2);
        assert!(sample.contains("#0"));
        assert!(sample.contains("#1"));
        assert!(!sample.contains("#2"));
        assert!(sample.contains("+1 more entities"));

        assert_eq!(preview_record_indices(0, 3, 3), Vec::<usize>::new());
        assert_eq!(preview_record_indices(5, 3, 3), vec![0, 1, 2, 3, 4]);
        assert_eq!(preview_record_indices(10, 3, 3), vec![0, 1, 2, 7, 8, 9]);
    }

    #[test]
    fn experiments_load_filter_and_feed_dataset_form() {
        use engine_sweep::{VariantOrigin, VariantSpec};

        let root = temp_root("experiments");
        let run_a = record_test_run(&root, 42, 5);
        let run_b = record_test_run(&root, 7, 5);
        let store = RunStore::new(&root);
        let ma = store.load_run(&run_a).unwrap().manifest;
        let mb = store.load_run(&run_b).unwrap().manifest;
        let make_variant = |index: usize, name: &str, seed: u64, m: &RunManifest| VariantSpec {
            index,
            name: name.to_owned(),
            origin: VariantOrigin::Sweep,
            overrides: VariantOverrides {
                seed: Some(seed),
                fixed_dt: None,
                half_extent: None,
                params: BTreeMap::from([("size".to_string(), 0.05)]),
            },
            scenario_hash: m.scenario_hash.clone(),
            seed,
            run_id: m.run_id.clone(),
            initial_state_hash: m.initial_state_hash.clone(),
            final_state_hash: m.final_state_hash.clone(),
            data_hash: m.data_hash.clone(),
            sample_count: m.sample_count,
        };
        let manifest = ExperimentManifest {
            format_version: 1,
            experiment_id: "exp-demo".to_owned(),
            name: "Demo sweep".to_owned(),
            base_scenario: "scenarios/demo.toml".to_owned(),
            base_scenario_hash: ma.scenario_hash.clone(),
            steps: 5,
            sample_every: 1,
            status: ExperimentStatus::Completed,
            variant_count: 2,
            tags: vec!["demo".to_owned()],
            notes: "sweep notes".to_owned(),
            variants: vec![
                make_variant(0, "seed-a", 42, &ma),
                make_variant(1, "seed-b", 7, &mb),
            ],
            run_ids: vec![run_a.clone(), run_b.clone(), "run-missing".to_owned()],
        };
        engine_sweep::save_experiment_manifest(&root, &manifest).unwrap();

        let (loaded, errors) = load_experiments(&root);
        assert!(errors.is_empty());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].experiment_id, "exp-demo");
        assert!(experiment_matches_query(&loaded[0], "exp-demo"));
        assert!(experiment_matches_query(&loaded[0], "id:exp-demo"));
        assert!(experiment_matches_query(&loaded[0], "status:completed"));
        assert!(experiment_matches_query(&loaded[0], "tag:demo"));
        assert!(experiment_matches_query(&loaded[0], "base:scenarios/demo"));
        assert!(experiment_matches_query(&loaded[0], "seed-a"));
        assert!(experiment_matches_query(&loaded[0], &format!("run:{run_a}")));
        assert!(!experiment_matches_query(&loaded[0], "failed"));
        assert_eq!(filter_experiments(&loaded, "").len(), 1);
        assert!(filter_experiments(&loaded, "nope").is_empty());
        assert_eq!(
            experiment_runs_in_store(
                &loaded[0],
                &store.list_runs().unwrap()
            ),
            vec![run_a.clone(), run_b.clone()]
        );

        let mut ws = DataWorkspace::new(&root);
        assert_eq!(ws.experiments.len(), 1);
        ws.include_experiment = Some("exp-demo".to_owned());
        let mut expected_ids = vec![run_a.clone(), run_b.clone()];
        expected_ids.sort();
        assert_eq!(ws.dataset_run_ids(), expected_ids);
        ws.new_name = "exp-dataset".into();
        ws.new_kind = DatasetKind::RlTransitions;
        assert!(ws.create_dataset_from_selection(), "status: {}", ws.status);
        let ds = ws.loaded_manifest.clone().unwrap();
        assert_eq!(ds.stats.run_count, 2);
        assert_eq!(ds.stats.record_count, 12);
        assert_eq!(ws.dataset_coverage.as_ref().unwrap().run_count, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn variant_overrides_format_readable() {
        let empty = VariantOverrides::default();
        assert_eq!(format_variant_overrides(&empty), "base");
        let ov = VariantOverrides {
            seed: Some(9),
            fixed_dt: Some(0.01),
            half_extent: None,
            params: BTreeMap::from([("speed".to_string(), 0.75)]),
        };
        let text = format_variant_overrides(&ov);
        assert!(text.contains("seed=9"));
        assert!(text.contains("fixed_dt=0.0100"));
        assert!(text.contains("speed=0.750"));
    }

    #[test]
    fn data_dir_resolution_prefers_existing_data_demo() {
        let root = temp_root("datadir");
        let base = root.join("repo");
        std::fs::create_dir_all(&base).unwrap();
        // No data/demo yet -> cwd/repo.
        assert_eq!(resolve_data_dir(None, &base), base);
        let demo = base.join("data").join("demo");
        std::fs::create_dir_all(demo.join("runs")).unwrap();
        assert_eq!(resolve_data_dir(None, &base), demo);
        // Explicit path always wins.
        let explicit = root.join("elsewhere");
        assert_eq!(
            resolve_data_dir(Some(explicit.clone()), &base),
            explicit
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn game_meta_and_summary_formatting() {
        let won = GameRunMeta {
            objective: true,
            status: "Won".into(),
            ticks: 42,
        };
        assert_eq!(format_game_meta(&won), "Won · ticks 42");
        let no_obj = GameRunMeta {
            objective: false,
            status: "Running".into(),
            ticks: 7,
        };
        assert_eq!(format_game_meta(&no_obj), "Running · ticks 7 · no objective");
        let summary = GameOutcomeSummary {
            runs: 4,
            won: 2,
            lost: 1,
            running: 1,
            win_rate: 0.5,
            avg_ticks: 30.25,
            total_ticks: 121,
        };
        let text = format_game_summary(&summary);
        assert!(text.contains("won 2"));
        assert!(text.contains("lost 1"));
        assert!(text.contains("running 1"));
        assert!(text.contains("win_rate 0.50"));
        assert!(text.contains("avg_ticks 30.2") || text.contains("avg_ticks 30.3"));
    }

    #[test]
    fn event_summary_and_counts_format_readable() {
        let mut counts = BTreeMap::new();
        counts.insert("wall".to_string(), 4);
        counts.insert("static_obstacle".to_string(), 2);
        counts.insert("dynamic_pair".to_string(), 7);
        counts.insert("other".to_string(), 1);
        let text = format_event_counts(14, &counts, 5);
        assert!(text.contains("14 total"));
        assert!(text.contains("wall 4"));
        assert!(text.contains("static_obstacle 2"));
        assert!(text.contains("dynamic_pair 7"));
        assert!(text.contains("other 1"));
        assert!(text.contains("dropped 5"));
        let empty = format_event_counts(0, &BTreeMap::new(), 0);
        assert!(empty.contains("0 total"));
        assert!(empty.contains("wall 0"));
        assert!(empty.contains("dropped 0"));
    }

    #[test]
    fn stats_and_series_formatting_helpers() {
        let empty = NumericSummary::default();
        assert_eq!(format_numeric_summary(&empty), "—");
        let summary = NumericSummary {
            count: 3,
            min: 1.0,
            mean: 2.0,
            max: 3.0,
        };
        assert_eq!(format_numeric_summary(&summary), "1.000 / 2.000 / 3.000");
        assert_eq!(normalize_value(2.0, 1.0, 3.0), 0.5);
        assert_eq!(normalize_value(0.0, 5.0, 5.0), 0.5);
        assert_eq!(normalize_value(9.0, 1.0, 3.0), 1.0);

        let root = temp_root("stats");
        let run_id = record_test_run(&root, 42, 5);
        let loaded = RunStore::new(&root).load_run(&run_id).unwrap();
        let series = extract_run_series(&loaded.records);
        assert_eq!(series.len(), 6);
        assert_eq!(series[0].step, 0);
        assert_eq!(series.last().unwrap().step, 5);
        assert_eq!(series[0].entity_count, 4);
        assert!(series.last().unwrap().time > series[0].time);
        let stats = run_stats(&root, &run_id).unwrap();
        let span = format_run_span(&stats);
        assert!(span.contains("steps 0..=5"));
        assert!(span.contains("span 5"));
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn compact_row_builders_open_back_and_scroll_cap() {
        let root = temp_root("compact");
        let run_id = record_test_run(&root, 42, 5);
        let mut ws = DataWorkspace::new(&root);
        let manifest = ws.runs[0].clone();
        let row = compact_run_row(&manifest);
        assert_eq!(row.id, run_id);
        assert_eq!(row.source, "manual");
        assert_eq!(row.scenario, "test");
        assert_eq!((row.seed, row.steps), (42, 5));
        assert_eq!(row.entities, manifest.entity_count);
        assert!(row.outcome.contains("hash"));
        assert_eq!(row.run_type, "simulation");
        let mut game_run = manifest.clone();
        game_run.game = Some(GameRunMeta { objective: true, status: "Won".into(), ticks: 12 });
        game_run.run_type = RunType::Game;
        let grow = compact_run_row(&game_run);
        assert_eq!(grow.run_type, "game");
        assert!(grow.outcome.contains("Won") && grow.outcome.contains("12"));
        // Dataset compact row.
        ws.selected_runs.insert(run_id.clone());
        ws.new_name = "ds".into();
        assert!(ws.create_dataset_from_selection());
        let ds = load_dataset(&root, "ds", 1).unwrap();
        let drow = compact_dataset_row(&ds);
        assert_eq!(drow.name, "ds");
        assert_eq!(drow.latest_version, 1);
        assert_eq!(drow.runs, 1);
        assert!(drow.records >= 6);
        assert!(drow.tags.is_empty());
        // Open/back state transitions for run, dataset, experiment.
        let mut opened = None;
        open_run_state(&mut opened, &run_id);
        assert_eq!(opened.as_deref(), Some(run_id.as_str()));
        back_run_state(&mut opened);
        assert!(opened.is_none());
        let mut od = None;
        open_dataset_state(&mut od, "ds", 1);
        assert_eq!(od, Some(("ds".to_string(), 1)));
        back_dataset_state(&mut od);
        assert!(od.is_none());
        let mut oe = None;
        open_experiment_state(&mut oe, "exp1");
        assert_eq!(oe.as_deref(), Some("exp1"));
        back_experiment_state(&mut oe);
        assert!(oe.is_none());
        // Scroll region is capped and uses a pure config helper.
        assert_eq!(COMPACT_LIST_MAX_HEIGHT, 320.0);
        assert!(COMPACT_LIST_MAX_HEIGHT <= 360.0 && COMPACT_LIST_MAX_HEIGHT >= 120.0);
        let _ = compact_scroll_config();
    }

    #[test]
    fn smart_views_facets_and_run_type_chip_filter_correctly() {
        let base = record_test_run(&temp_root("smart"), 42, 3);
        let mut ws = DataWorkspace::new(&temp_root("smart").join("x"));
        let _ = &mut ws;
        let mk = |id: &str, src: RunSource, scen: &str, game: Option<(&str, u64)>, tags: Vec<&str>| {
            let _ = &base;
            RunManifest {
                format_version: 3,
                run_id: id.into(),
                scenario_path: scen.into(),
                scenario_hash: "h".into(),
                seed: 1,
                fixed_dt: 1.0 / 60.0,
                engine_version: "0.1.0".into(),
                source: src,
                run_type: if game.is_some() { RunType::Game } else { RunType::Simulation },
                steps: 10,
                sample_every: 1,
                sample_count: 11,
                entity_count: 3,
                initial_state_hash: "0".repeat(16),
                final_state_hash: format!("{:0>16}", id),
                created_at: None,
                tags: tags.into_iter().map(String::from).collect(),
                notes: String::new(),
                record_schema: RECORD_SCHEMA.into(),
                data_file: "data.jsonl".into(),
                data_hash: "d".repeat(16),
                action_script_hash: None,
                game: game.map(|(status, ticks)| GameRunMeta { objective: true, status: status.into(), ticks }),
                events_total: None,
                events_by_kind: BTreeMap::new(),
                actions_total: None,
                actions_by_kind: BTreeMap::new(),
            }
        };
        let runs = vec![
            mk("r1", RunSource::Policy, "scenarios/a.toml", Some(("Won", 20)), vec!["demo"]),
            mk("r2", RunSource::Manual, "scenarios/a.toml", Some(("Lost", 30)), vec![]),
            mk("r3", RunSource::Manual, "scenarios/b.toml", None, vec!["demo"]),
            mk("r4", RunSource::Experiment, "scenarios/b.toml", None, vec!["eval"]),
        ];
        let mut in_ds = BTreeSet::new();
        in_ds.insert("r1".to_string());
        // Smart view predicates + counts (6 views; Game/Simulation views are
        // replaced by the top-bar Simulation | Game type switch).
        assert_eq!(
            smart_view_counts(&runs, &in_ds).iter().map(|(_, c)| *c).collect::<Vec<_>>(),
            vec![4, 3, 1, 1, 1, 1]
        );
        // Type switch filters runs; Simulation shows no Won/Lost smart views.
        let sim_runs = typed_runs(&runs, DataRunType::Simulation);
        let game_runs = typed_runs(&runs, DataRunType::Game);
        assert_eq!((sim_runs.len(), game_runs.len()), (2, 2));
        assert!(sim_runs.iter().all(|r| run_type_chip(r) != "game"));
        assert!(game_runs.iter().all(|r| run_type_chip(r) == "game"));
        assert!(smart_views_for_type(DataRunType::Simulation).contains(&SmartView::All));
        assert!(!smart_views_for_type(DataRunType::Simulation).contains(&SmartView::Won));
        assert!(smart_views_for_type(DataRunType::Game).contains(&SmartView::Won));
        assert_eq!(smart_view_matches(SmartView::Unassigned, &runs[2], &in_ds), true);
        assert_eq!(smart_view_matches(SmartView::InDatasets, &runs[0], &in_ds), true);
        assert_eq!(smart_view_matches(SmartView::Won, &runs[0], &in_ds), true);
        assert_eq!(smart_view_matches(SmartView::Lost, &runs[1], &in_ds), true);
        assert_eq!(smart_view_matches(SmartView::NeedsReview, &runs[1], &in_ds), true);
        assert_eq!(smart_view_matches(SmartView::NeedsReview, &runs[0], &in_ds), false);
        assert_eq!(run_type_chip(&runs[0]), "game");
        assert_eq!(run_type_chip(&runs[2]), "simulation");
        // Facet values (no Type facet; type is the top-bar switch).
        let vals = facet_values(&runs);
        assert!(!vals.contains_key("Type"));
        assert_eq!(vals.get("Outcome").unwrap(), &vec!["lost".to_string(), "won".to_string()]);
        assert!(vals.get("Scenario").unwrap().contains(&"a".to_string()));
        // Empty filters + All = all runs.
        let all = filter_runs_smart(&runs, "", SmartView::All, &RunFacets::default(), &in_ds);
        assert_eq!(all.len(), 4);
        // Game type switch + Won smart view -> 1; Lost -> 1.
        let game = filter_runs_smart(&game_runs, "r1", SmartView::Won, &RunFacets::default(), &in_ds);
        assert_eq!(game.len(), 1);
        let lost = filter_runs_smart(&game_runs, "", SmartView::Lost, &RunFacets::default(), &in_ds);
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].run_id, "r2");
        // Facets: source OR within facet, AND across facets.
        let mut f = RunFacets::default();
        f.sources.insert("manual".into());
        f.sources.insert("policy".into());
        assert_eq!(filter_runs_smart(&runs, "", SmartView::All, &f, &in_ds).len(), 3);
        f.outcomes.insert("won".into());
        assert_eq!(filter_runs_smart(&runs, "", SmartView::All, &f, &in_ds).len(), 1);
        // Combine with smart view.
        assert_eq!(filter_runs_smart(&runs, "", SmartView::Unassigned, &f, &in_ds).len(), 0);
        // Tags facet.
        let mut ft = RunFacets::default();
        ft.tags.insert("demo".into());
        assert_eq!(filter_runs_smart(&runs, "", SmartView::All, &ft, &in_ds).len(), 2);
        // Type + scenario + recent.
        let mut fr = RunFacets::default();
        fr.run_types.insert("simulation".into());
        fr.scenarios.insert("b".into());
        assert_eq!(filter_runs_smart(&runs, "", SmartView::All, &fr, &in_ds).len(), 2);
        let mut fr2 = RunFacets::default();
        fr2.recent = true;
        fr2.scenarios.insert("b".into());
        assert_eq!(filter_runs_smart(&runs, "", SmartView::All, &fr2, &in_ds).len(), 2);
        // 25 runs with recent -> last 20.
        let many: Vec<RunManifest> = (0..25)
            .map(|i| mk(&format!("m{i}"), RunSource::Manual, "scenarios/a.toml", None, vec!["x"]))
            .collect();
        let mut frec = RunFacets::default();
        frec.recent = true;
        let recent = filter_runs_smart(&many, "", SmartView::All, &frec, &BTreeSet::new());
        assert_eq!(recent.len(), 20);
        assert_eq!(recent[0].run_id, "m5");
        assert_eq!(recent[19].run_id, "m24");
    }

    #[test]
    fn collected_counts_needed_gaps_and_title() {
        let base = record_test_run(&temp_root("gaps"), 42, 2);
        let _ = base;
        let mk = |id: &str, rt: RunType, game: Option<(&str, u64)>, tags: Vec<&str>, scen: &str| RunManifest {
            format_version: 3,
            run_id: id.into(),
            scenario_path: scen.into(),
            scenario_hash: "h".into(),
            seed: 1,
            fixed_dt: 1.0 / 60.0,
            engine_version: "0.1.0".into(),
            source: RunSource::Manual,
            run_type: rt,
            steps: 5,
            sample_every: 1,
            sample_count: 6,
            entity_count: 4,
            initial_state_hash: "0".repeat(16),
            final_state_hash: "f".repeat(16),
            created_at: None,
            tags: tags.into_iter().map(String::from).collect(),
            notes: String::new(),
            record_schema: RECORD_SCHEMA.into(),
            data_file: "data.jsonl".into(),
            data_hash: "d".repeat(16),
            action_script_hash: None,
            game: game.map(|(s, t)| GameRunMeta { objective: true, status: s.into(), ticks: t }),
            events_total: None,
            events_by_kind: BTreeMap::new(),
            actions_total: None,
            actions_by_kind: BTreeMap::new(),
        };
        let runs = vec![
            mk("g1", RunType::Game, Some(("Won", 10)), vec!["demo"], "scenarios/a.toml"),
            mk("s1", RunType::Simulation, None, vec![], "scenarios/b.toml"),
        ];
        let cc = collected_counts(&runs, &[("ds".to_string(), vec![1])]);
        assert_eq!((cc.runs, cc.game_runs, cc.simulation_runs), (2, 1, 1));
        assert_eq!((cc.won, cc.lost, cc.running), (1, 0, 0));
        assert_eq!(cc.records, 12);
        assert_eq!(cc.datasets, 1);
        assert_eq!((cc.sources, cc.scenarios), (1, 2));
        // Gaps: no lost runs, unassigned runs, untagged, no game meta, scenario with no runs.
        let gaps = needed_gaps(
            &runs,
            &[],
            &["a.toml".into(), "c.toml".into()],
            DataRunType::Game,
        );
        let has = |needle: &str| gaps.iter().any(|g| g.label.contains(needle));
        assert!(has("no lost"));
        assert!(has("no datasets yet"));
        assert!(has("unassigned"));
        assert!(has("untagged"));
        assert!(has("no runs for scenario c"));
        assert!(!has("no Game runs") && !has("no Simulation runs"));
        assert!(!has("no won runs"));
        assert!(!has("no game meta"));
        let lost_gap = gaps.iter().find(|g| g.label.contains("no lost")).unwrap();
        assert_eq!(lost_gap.action, NeedsAction::Filter(SmartView::Lost));
        let scen_gap = gaps.iter().find(|g| g.label.contains("scenario c")).unwrap();
        assert_eq!(scen_gap.action, NeedsAction::FilterScenario("c".into()));
        // Split gaps: missing split vs unbalanced split.
        let mut missing_splits = BTreeMap::new();
        missing_splits.insert("train".to_string(), 10u64);
        let mut unbalanced = BTreeMap::new();
        unbalanced.insert("train".to_string(), 20u64);
        unbalanced.insert("val".to_string(), 1u64);
        unbalanced.insert("test".to_string(), 2u64);
        let ds = vec![
            ("rocky".to_string(), 2u32, missing_splits),
            ("skew".to_string(), 1u32, unbalanced),
        ];
        let gaps = needed_gaps(&runs, &ds, &[], DataRunType::Game);
        let miss = gaps.iter().find(|g| g.label.contains("missing a split")).unwrap();
        assert_eq!(miss.action, NeedsAction::OpenDataset("rocky".into(), 2));
        let unb = gaps.iter().find(|g| g.label.contains("unbalanced")).unwrap();
        assert_eq!(unb.action, NeedsAction::OpenDataset("skew".into(), 1));
        // Empty runs + no scenario gaps -> still meaningful gaps; no gaps when complete.
        let mut complete_runs = runs.clone();
        complete_runs.push(mk("g2", RunType::Game, Some(("Lost", 20)), vec!["x"], "scenarios/a.toml"));
        let mut complete_splits = BTreeMap::new();
        complete_splits.insert("train".to_string(), 10u64);
        complete_splits.insert("val".to_string(), 5u64);
        complete_splits.insert("test".to_string(), 5u64);
        let gaps = needed_gaps(
            &complete_runs,
            &[("ok".to_string(), 1, complete_splits)],
            &[],
            DataRunType::Game,
        );
        // Remaining: unassigned / untagged runs only (no game-meta noise gap).
        assert!(gaps.iter().any(|g| g.label.contains("unassigned")));
        assert!(!gaps.iter().any(|g| g.label.contains("no game meta")));
        assert!(!gaps.iter().any(|g| g.label.contains("no lost")));
        assert!(!gaps.iter().any(|g| g.label.contains("no won")));
        // Simulation type never reports game-outcome gaps.
        let sim_gaps = needed_gaps(&runs, &[], &[], DataRunType::Simulation);
        assert!(!sim_gaps.iter().any(|g| g.label.contains("no lost") || g.label.contains("no won") || g.label.contains("no Game")));
        // Unpopulated Game type -> no gap alarms (center shows a neutral card).
        let empty_game = needed_gaps(&[], &[], &["a.toml".into()], DataRunType::Game);
        assert!(empty_game.is_empty(), "empty Game must not show gap alarms: {empty_game:?}");
    }

    #[test]
    fn analysis_section_export_select_and_plot_state() {
        let root = temp_root("analysis_view");
        let run = record_test_run(&root, 42, 5);
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), SplitChoice::Test);
        build_and_save_dataset(
            &root,
            "ds",
            DatasetKind::Demonstrations,
            &[run],
            &splits,
            &["demo".to_string()],
            "",
        )
        .unwrap();
        let mut ws = DataWorkspace::new(&root);
        assert_eq!(ws.data_section, DataSection::Storage);
        assert!(ws.export_dataset_for_analysis("ds", 1));
        assert_eq!(ws.analysis_exports.len(), 1);
        assert_eq!(ws.selected_analysis_export, Some(("ds".to_string(), 1)));
        ws.data_section = DataSection::Analysis;
        ws.select_analysis_export("ds", 1);
        assert!(!ws.analysis_records.is_empty());
        let plots = crate::analysis::plots_for_snapshot(&ws.analysis_exports[0]);
        assert!(plots.contains(&PlotKind::EntitiesOverTime));
        assert_eq!(ws.analysis_plot, Some(PlotKind::EntitiesOverTime));
        ws.analysis_plot = Some(PlotKind::SpeedOverTime);
        ws.select_analysis_export("ds", 1);
        assert_eq!(ws.analysis_plot, Some(PlotKind::SpeedOverTime));
        // Remove clears selection.
        crate::analysis::remove_analysis_export(&root, "ds", 1).unwrap();
        ws.analysis_exports = crate::analysis::list_analysis_exports(&root);
        assert!(ws.analysis_exports.is_empty());
    }

    #[test]
    fn toolbar_filter_chips_scenarios_and_source_state() {
        let mut view = SmartView::Unassigned;
        let mut facets = RunFacets::default();
        facets.run_types.insert("game".into());
        facets.scenarios.insert("game_demo".into());
        facets.tags.insert("demo".into());
        facets.recent = true;
        let chips = active_filter_chips(view, &facets);
        let keys: Vec<&str> = chips.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"smart") && keys.contains(&"type") && keys.contains(&"scenario") && keys.contains(&"tag") && keys.contains(&"recent"));
        remove_filter_chip("smart", "", &mut view, &mut facets);
        assert_eq!(view, SmartView::All);
        remove_filter_chip("type", "game", &mut view, &mut facets);
        assert!(facets.run_types.is_empty());
        remove_filter_chip("scenario", "game_demo", &mut view, &mut facets);
        assert!(facets.scenarios.is_empty());
        remove_filter_chip("tag", "demo", &mut view, &mut facets);
        remove_filter_chip("recent", "last 20", &mut view, &mut facets);
        assert!(!facets.recent);
        assert!(active_filter_chips(view, &facets).is_empty());
        // Scenarios source list: counts + no-data rows.
        let rows = scenario_sources(
            &["a.toml".into(), "b.toml".into(), "game_demo.toml".into()],
            &[],
        );
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|(_, c)| *c == 0));
        // Center source switch includes Scenarios list type.
        let root = temp_root("sources");
        let run = record_test_run(&root, 1, 2);
        let mut ws = DataWorkspace::new(&root);
        ws.tab = DataTab::Scenarios;
        assert_eq!(ws.runs[0].run_id, run);
        ws.tab = DataTab::Runs;
    }

    #[test]
    fn semantic_colors_for_views_and_gaps() {
        assert_eq!(view_accent_color(SmartView::Won), crate::YELLOW);
        // Warm red / orange are ordinary accents (not error-exclusive / warning).
        assert_eq!(view_accent_color(SmartView::Lost), WARM_RED);
        assert_eq!(view_accent_color(SmartView::NeedsReview), ORANGE);
        assert_eq!(view_accent_color(SmartView::Unassigned), ORANGE);
        assert_eq!(view_accent_color(SmartView::InDatasets), crate::PURPLE_SOFT);
        assert_eq!(gap_severity("no won runs (0)"), GapSeverity::Review);
        assert_eq!(gap_severity("no lost runs (0)"), GapSeverity::Review);
        assert_eq!(gap_severity("2 dataset(s) missing a split"), GapSeverity::Critical);
        assert_eq!(gap_severity("1 unbalanced / low-split dataset(s)"), GapSeverity::Critical);
        assert_eq!(gap_severity("3 unassigned run(s)"), GapSeverity::Review);
        assert_eq!(gap_severity("2 untagged / needs review"), GapSeverity::Review);
        assert_eq!(gap_color("no lost runs (0)"), ORANGE);
        assert_eq!(gap_color("2 dataset(s) missing a split"), WARM_RED);
        assert_eq!(gap_color("3 unassigned run(s)"), ORANGE);
        assert_eq!(WARM_RED.to_array()[..3], [0xEF, 0x5B, 0x5B]);
        assert_eq!(ORANGE.to_array()[..3], [0xFF, 0x8A, 0x3D]);
        // Gap accents are never the pure error red (reserved for error text).
        assert!(!style::is_pure_error_red(WARM_RED));
        assert!(!style::is_pure_error_red(ORANGE));
        assert!(!style::is_pure_error_red(gap_color("no lost runs (0)")));
        assert!(!style::is_pure_error_red(gap_color("2 dataset(s) missing a split")));
        let tint = soft_tint(WARM_RED);
        assert_eq!(tint.a(), 33);
        assert!(tint.a() >= 26 && tint.a() <= 41);
    }

    #[test]
    fn analysis_restyle_pill_and_plot_colors() {
        // Selected pills/cards are neutral with an indicator, never yellow fill.
        let (fill_sel, text_sel) = analysis_pill_colors(true);
        assert_eq!(fill_sel, style::ACTIVE_FILL);
        assert_eq!(text_sel, crate::TEXT);
        assert_ne!(fill_sel, crate::YELLOW);
        assert_ne!(text_sel, crate::INK);
        let (fill_off, text_off) = analysis_pill_colors(false);
        assert_eq!(fill_off, crate::PANEL);
        assert_eq!(text_off, crate::MUTED);
        // No pure red/blue/green accents: warm palette only.
        for p in [PlotKind::EntitiesOverTime, PlotKind::SpeedOverTime, PlotKind::OutcomeDistribution, PlotKind::SourceBreakdown, PlotKind::SplitCounts, PlotKind::FieldRanges] {
            let c = plot_accent_color(p);
            assert!(c.r() >= 0xC7 && c.b() <= 0xFA, "warm accent {p:?} {c:?}");
            assert_ne!((c.r(), c.g(), c.b()), (255, 0, 0));
            assert_ne!((c.r(), c.g(), c.b()), (0, 0, 255));
            assert_ne!((c.r(), c.g(), c.b()), (0, 255, 0));
        }
        // Accent dots per plot; no pure red (reserved for errors only).
        assert_eq!(plot_accent_color(PlotKind::OutcomeDistribution), WARM_RED);
        assert_eq!(plot_accent_color(PlotKind::SourceBreakdown), ORANGE);
        assert_eq!(plot_accent_color(PlotKind::EntitiesOverTime), ORANGE);
        assert_eq!(plot_accent_color(PlotKind::SpeedOverTime), WARM_RED);
        assert_eq!(plot_accent_color(PlotKind::FieldRanges), crate::PURPLE_SOFT);
        for p in [PlotKind::EntitiesOverTime, PlotKind::SpeedOverTime, PlotKind::OutcomeDistribution, PlotKind::SourceBreakdown, PlotKind::SplitCounts, PlotKind::FieldRanges] {
            assert!(!style::is_pure_error_red(plot_accent_color(p)));
        }
        // Series colours: no more all-yellow bars.
        assert_eq!(plot_series_colors(PlotKind::EntitiesOverTime), (PLOT_NEUTRAL, ORANGE));
        assert_ne!(PLOT_NEUTRAL, crate::YELLOW);
        assert_eq!(plot_series_colors(PlotKind::SpeedOverTime), (ORANGE, WARM_RED));
        assert_eq!(plot_series_colors(PlotKind::SplitCounts).0, ORANGE);
        assert_eq!(plot_series_colors(PlotKind::FieldRanges).0, crate::PURPLE_SOFT);
        // Outcome bars per category: Won yellow, Lost warm red, Running orange.
        assert_eq!(outcome_bar_color("won"), crate::YELLOW);
        assert_eq!(outcome_bar_color("lost"), WARM_RED);
        assert_eq!(outcome_bar_color("running"), ORANGE);
        assert_eq!(outcome_bar_color("other"), crate::PURPLE_SOFT);
        // Source breakdown cycles orange / warm red / purple / yellow.
        assert_eq!(source_series_color(0), ORANGE);
        assert_eq!(source_series_color(1), WARM_RED);
        assert_eq!(source_series_color(2), crate::PURPLE_SOFT);
        assert_eq!(source_series_color(3), crate::YELLOW);
        assert_eq!(source_series_color(4), ORANGE);
        for (a, b) in [plot_series_colors(PlotKind::EntitiesOverTime), plot_series_colors(PlotKind::SpeedOverTime)] {
            assert!(!style::is_pure_error_red(a) && !style::is_pure_error_red(b));
        }
    }

    #[test]
    fn type_switch_facets_visible_rows_and_auto_analysis_selection() {
        // ---- type switch on a real workspace ----
        let root = temp_root("type_switch");
        let run_ids: Vec<String> = (0..3).map(|i| record_test_run(&root, 10 + i, 2)).collect();
        let mut splits = BTreeMap::new();
        for r in &run_ids { splits.insert(r.clone(), SplitChoice::Test); }
        build_and_save_dataset(&root, "ds", DatasetKind::Demonstrations, &run_ids, &splits, &["demo".into()], "").unwrap();
        let mut ws = DataWorkspace::new(&root);
        assert_eq!(ws.run_type, DataRunType::Simulation);
        assert_eq!(ws.typed_runs().len(), 3);
        // Incompatible smart view resets when switching to Game; unpopulated
        // Game has no runs and no gap alarms.
        ws.opened_run = Some("x".into());
        ws.set_run_type(DataRunType::Game);
        assert_eq!(ws.run_type, DataRunType::Game);
        assert!(ws.typed_runs().is_empty());
        assert!(needed_gaps(&ws.typed_runs(), &[], &["a.toml".into()], ws.run_type).is_empty());
        // Won/Lost views are Game-only: switching back with one selected
        // resets the view to All.
        ws.smart_view = SmartView::Lost;
        ws.set_run_type(DataRunType::Simulation);
        assert_eq!(ws.smart_view, SmartView::All);
        assert_eq!(ws.typed_runs().len(), 3);
        // ---- facet rows: top 6 + hidden, selected forced in, search, show-all ----
        let values: Vec<(String, usize)> = (0..10)
            .map(|i| (format!("v{i}"), 10 - i))
            .collect();
        let none = BTreeSet::new();
        let (rows, hidden) = facet_visible_values(&values, &none, false, "");
        assert_eq!(rows.len(), 6, "top 6 shown");
        assert_eq!(hidden, 4, "+4 more hidden");
        assert_eq!(rows[0].0, "v0");
        let mut sel = BTreeSet::new();
        sel.insert("v9".to_string());
        let (rows, hidden) = facet_visible_values(&values, &sel, false, "");
        assert_eq!(rows.len(), 7, "selected value beyond top 6 stays visible");
        assert!(rows.iter().any(|(v, _, on)| v == "v9" && *on));
        assert_eq!(hidden, 3, "hidden excludes the forced-in selected row");
        let (rows, hidden) = facet_visible_values(&values, &sel, true, "");
        assert_eq!((rows.len(), hidden), (10, 0), "Show all expands");
        let (rows, hidden) = facet_visible_values(&values, &none, false, "v7");
        assert_eq!(rows.len(), 1, "search filters across all values");
        assert_eq!(rows[0].0, "v7");
        assert_eq!(hidden, 0);
        // ---- analysis auto-selection: an existing export is selected with its
        // first plot at startup (no empty state when exports exist)
        crate::analysis::export_for_analysis(&root, "ds", 1).expect("analysis export");
        let ws_auto = DataWorkspace::new(&root);
        assert_eq!(ws_auto.selected_analysis_export, Some(("ds".to_string(), 1)));
        assert!(!ws_auto.analysis_records.is_empty());
        let plots = plots_for_snapshot(&ws_auto.analysis_exports[0]);
        assert_eq!(ws_auto.analysis_plot, plots.first().copied());
        assert_eq!(ws_auto.analysis_plot, Some(PlotKind::EntitiesOverTime));
        // ensure_analysis_selection keeps a valid selection and falls back to
        // the first export after removal.
        let mut ws_auto = ws_auto;
        ws_auto.analysis_plot = Some(PlotKind::FieldRanges);
        ws_auto.ensure_analysis_selection();
        assert_eq!(ws_auto.analysis_plot, Some(PlotKind::FieldRanges));
        ws_auto.selected_analysis_export = None;
        ws_auto.ensure_analysis_selection();
        assert_eq!(ws_auto.selected_analysis_export, Some(("ds".to_string(), 1)));
        // The existing plot is still valid for the re-selected export, so it is kept.
        assert_eq!(ws_auto.analysis_plot, Some(PlotKind::FieldRanges));
    }

    #[test]
    fn generated_store_marker_parser_tags_and_workspace_detection() {
        let text = "# demo store\ngenerated = true\nkind = \"demo\"\npurpose = \"data-ui-testing\"\nnote = \"synthetic store; not real captures\"\n";
        let m = parse_generated_marker(text).expect("marker");
        assert_eq!(m.kind, "demo");
        assert_eq!(m.purpose, "data-ui-testing");
        assert_eq!(m.note, "synthetic store; not real captures");
        assert!(parse_generated_marker("generated = false\nkind = \"demo\"").is_none());
        assert!(parse_generated_marker("kind = \"demo\"").is_none());
        assert!(parse_generated_marker("").is_none());
        let m2 = parse_generated_marker("generated=true\nkind='demo'\n").unwrap();
        assert_eq!(m2.kind, "demo");
        // Tag helpers: generated=yes gets its own chip, not a generic tag chip.
        let tags = vec!["generated=yes".to_string(), "sweep".to_string(), "demo".to_string()];
        assert!(tags_generated(&tags));
        assert!(tag_is_generated("generated=yes"));
        assert!(tag_is_generated("generated=true"));
        assert!(tag_is_generated(" Generated=Yes "));
        assert!(!tag_is_generated("sweep"));
        assert!(!tag_is_generated("generated=no"));
        assert_eq!(visible_tag_chips(&tags), vec!["sweep", "demo"]);
        assert!(!tags_generated(&["sweep".to_string()]));
        // Workspace detection: no marker -> None; marker present -> Some;
        // refresh re-reads; `generated = false` is ignored.
        let root = temp_root("genmarker");
        let mut ws = DataWorkspace::new(&root);
        assert!(ws.generated.is_none());
        std::fs::write(
            root.join("generated.toml"),
            "generated = true\nkind = \"demo\"\npurpose = \"data-ui-testing\"\nnote = \"test\"\n",
        )
        .unwrap();
        ws.refresh();
        let g = ws.generated.clone().expect("marker detected on refresh");
        assert_eq!((g.kind.as_str(), g.purpose.as_str()), ("demo", "data-ui-testing"));
        assert!(DataWorkspace::new(&root).generated.is_some());
        let root2 = temp_root("nogenmarker");
        assert!(DataWorkspace::new(&root2).generated.is_none());
        std::fs::write(root2.join("generated.toml"), "generated = false\n").unwrap();
        assert!(DataWorkspace::new(&root2).generated.is_none(), "false marker is ignored");
    }

    #[test]
    fn analysis_ref_missing_dataset_sets_error_and_refresh_clears() {
        let root = temp_root("missing_ref");
        let run = record_test_run(&root, 3, 3);
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), SplitChoice::Test);
        build_and_save_dataset(
            &root,
            "ds",
            DatasetKind::Demonstrations,
            &[run],
            &splits,
            &[],
            "",
        )
        .unwrap();
        let mut ws = DataWorkspace::new(&root);
        assert!(ws.export_dataset_for_analysis("ds", 1));
        // Zero-copy backend: only the reference marker is written.
        let dir = crate::analysis::analysis_export_dir(&root, "ds", 1);
        assert!(dir.join("manifest.json").is_file());
        for f in ["records.jsonl", "stats.json", "coverage.json"] {
            assert!(!dir.join(f).exists(), "zero-copy export must not write {f}");
        }
        assert!(!ws.analysis_records.is_empty());
        assert!(ws.analysis_error.is_none());
        // Missing referenced dataset -> clear error state, no stale records/panic.
        let ds_dir = root.join("datasets").join("ds");
        let backup = root.join("datasets_backup_ds");
        std::fs::rename(&ds_dir, &backup).unwrap();
        ws.select_analysis_export("ds", 1);
        assert!(ws.analysis_records.is_empty());
        assert!(ws.analysis_error.is_some(), "missing referenced dataset must surface an error");
        // Refresh drops the invalid export/selection cleanly.
        ws.refresh_analysis_exports();
        assert!(ws.analysis_error.is_none());
        assert!(ws.selected_analysis_export.is_none());
        assert!(ws.analysis_exports.is_empty());
        // Restore, re-export, remove (Storage unmark path), refresh -> clean empty.
        std::fs::rename(&backup, &ds_dir).unwrap();
        assert!(ws.export_dataset_for_analysis("ds", 1));
        assert!(ws.analysis_exports.iter().any(|e| e.name == "ds" && e.version == 1));
        crate::analysis::remove_analysis_export(&root, "ds", 1).unwrap();
        ws.refresh_analysis_exports();
        assert!(ws.analysis_exports.is_empty());
        assert!(ws.analysis_records.is_empty());
        assert!(ws.selected_analysis_export.is_none());
        // Selecting a missing mark is an error state, not a panic.
        ws.select_analysis_export("ds", 1);
        assert!(ws.analysis_records.is_empty());
        assert!(ws.analysis_error.is_some());
    }

    #[test]
    fn refresh_keeps_generated_marker_runs_and_analysis_state() {
        let root = temp_root("refresh_generated");
        std::fs::write(
            root.join("generated.toml"),
            "generated = true\nkind = \"demo\"\npurpose = \"data-ui-testing\"\nnote = \"gen\"\n",
        )
        .unwrap();
        let run = record_test_run(&root, 7, 4);
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), SplitChoice::Test);
        build_and_save_dataset(
            &root,
            "ds",
            DatasetKind::Demonstrations,
            &[run.clone()],
            &splits,
            &["generated=yes".to_string()],
            "",
        )
        .unwrap();
        // Tag the run manifest with generated=yes (as the generator does).
        for entry in std::fs::read_dir(root.join("runs")).unwrap().flatten() {
            let mpath = entry.path().join("manifest.toml");
            if let Ok(text) = std::fs::read_to_string(&mpath) {
                if text.contains(&format!("run_id = \"{run}\"")) {
                    let patched = text.replacen(
                        &format!("run_id = \"{run}\""),
                        &format!("run_id = \"{run}\"\ntags = [\"generated=yes\"]"),
                        1,
                    );
                    std::fs::write(&mpath, patched).unwrap();
                }
            }
        }
        let mut ws = DataWorkspace::new(&root);
        assert!(ws.generated.is_some(), "marker detected at startup");
        assert!(ws.export_dataset_for_analysis("ds", 1));
        assert_eq!(ws.analysis_exports.len(), 1);
        assert!(!ws.analysis_records.is_empty());
        assert!(ws.analysis_error.is_none());
        let runs_before = ws.runs.len();
        // Storage Refresh (also refreshes analysis exports at the end).
        ws.refresh();
        assert!(ws.generated.is_some(), "marker survives Refresh");
        assert!(ws.generated.as_ref().unwrap().kind == "demo");
        assert_eq!(ws.runs.len(), runs_before, "runs still loaded after Refresh");
        assert!(!ws.runs.is_empty());
        assert_eq!(ws.datasets.len(), 1);
        assert!(tags_generated(&ws.runs[0].tags), "run keeps generated=yes tag after Refresh");
        assert_eq!(ws.analysis_exports.len(), 1, "marker-only export still listed after Refresh");
        assert_eq!(ws.selected_analysis_export, Some(("ds".to_string(), 1)));
        assert!(!ws.analysis_records.is_empty(), "analysis records reloaded after Refresh");
        assert!(ws.analysis_error.is_none());
        // Analysis Refresh (read-only) keeps the same selected export + plots.
        let plot_before = ws.analysis_plot;
        ws.refresh_analysis_exports();
        assert!(ws.generated.is_some());
        assert_eq!(ws.analysis_exports.len(), 1);
        assert_eq!(ws.selected_analysis_export, Some(("ds".to_string(), 1)));
        assert!(!ws.analysis_records.is_empty());
        assert_eq!(ws.analysis_plot, plot_before);
        assert!(ws.analysis_error.is_none());
        assert!(matches!(
            crate::analysis::load_export_records(&root, "ds", 1),
            Ok(recs) if !recs.is_empty()
        ));
    }

    #[test]
    fn facet_check_row_pointer_cursor_and_whole_row_click() {
        use eframe::egui;
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let draw = |raw: egui::RawInput, clicked_flag: &std::cell::Cell<bool>| {
            let mut out = ctx.run_ui(raw, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(220.0, 60.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if check_row(ui, "facet-cursor", "sweep", Some(11), false) {
                            clicked_flag.set(true);
                        }
                    },
                );
            });
            out.textures_delta.clear();
            out
        };
        // Frame 1: layout to discover the row rect (full content width).
        let clicked = std::cell::Cell::new(false);
        let mut raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let _ = draw(raw.clone(), &clicked);
        // Row is the first ~22 px tall strip at the top of the 220 px box.
        let pos = egui::pos2(110.0, 10.0);
        // Frame 2: hover -> pointing-hand cursor.
        raw.events.push(egui::Event::PointerMoved(pos));
        let out = draw(raw.clone(), &clicked);
        assert_eq!(
            out.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand,
            "facet checkbox row shows pointing-hand cursor on hover"
        );
        assert!(!clicked.get());
        // Frame 3/4: press + release near the LEFT edge (checkbox glyph itself,
        // whole row is clickable) toggles selection.
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(10.0, 10.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let _ = draw(raw.clone(), &clicked);
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(10.0, 10.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let _ = draw(raw.clone(), &clicked);
        assert!(clicked.get(), "clicking the checkbox/row area toggles the facet value");
    }

    fn copy_demo_store(tag: &str) -> PathBuf {
        fn copy(src: &Path, dst: &Path) {
            std::fs::create_dir_all(dst).unwrap();
            for entry in std::fs::read_dir(src).unwrap() {
                let entry = entry.unwrap();
                let to = dst.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy(&entry.path(), &to);
                } else {
                    std::fs::copy(entry.path(), &to).unwrap();
                }
            }
        }
        let dst = temp_root(tag);
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/demo");
        copy(&src, &dst);
        dst
    }

    #[test]
    fn analysis_type_filter_game_vs_simulation_and_switch_reselect() {
        let root = copy_demo_store("analysis_type_filter");
        let mut ws = DataWorkspace::new(&root);
        ws.data_section = DataSection::Analysis;
        assert_eq!(ws.run_type, DataRunType::Simulation);
        let sim_names: Vec<String> = ws
            .typed_analysis_exports()
            .iter()
            .map(|e| e.name.clone())
            .collect();
        assert!(sim_names.contains(&"physics-eval".to_string()), "{sim_names:?}");
        assert!(
            !sim_names.contains(&"game-eval".to_string()),
            "Simulation must exclude game-eval: {sim_names:?}"
        );
        assert!(!ws.analysis_exports.is_empty(), "marks are not removed");
        // Startup auto-selection picked a Simulation export with records + plot.
        let (sel_name, _) = ws
            .selected_analysis_export
            .clone()
            .expect("auto-selected simulation export");
        assert!(sim_names.contains(&sel_name), "{sel_name}");
        assert!(!ws.analysis_records.is_empty());
        assert!(ws.analysis_plot.is_some());
        assert!(ws.analysis_error.is_none());
        // Switch to Game: filter applies, stale selection cleared, game-eval auto-selected.
        ws.set_run_type(DataRunType::Game);
        let typed = ws.typed_analysis_exports();
        let game_names: Vec<String> = typed.iter().map(|e| e.name.clone()).collect();
        assert_eq!(game_names, vec!["game-eval".to_string()], "{game_names:?}");
        assert!(typed[0].run_types.contains_key("game"));
        assert_eq!(
            ws.selected_analysis_export,
            Some(("game-eval".to_string(), typed[0].version))
        );
        assert!(
            typed[0].outcome.contains_key("Won") || typed[0].outcome.contains_key("Lost"),
            "game-eval outcomes: {:?}",
            typed[0].outcome
        );
        assert!(ws.analysis_plot.is_some());
        // Refresh keeps the Game filter + selection valid.
        ws.refresh_analysis_exports();
        assert_eq!(
            ws.selected_analysis_export.as_ref().map(|(n, _)| n.clone()),
            Some("game-eval".to_string())
        );
        assert!(!ws.analysis_records.is_empty());
        // Switching back to Simulation re-auto-selects a Simulation export.
        ws.set_run_type(DataRunType::Simulation);
        let (name2, _) = ws.selected_analysis_export.clone().unwrap();
        assert_ne!(name2, "game-eval");
        assert!(sim_names.contains(&name2));
        assert!(ws.analysis_plot.is_some());
    }

    #[test]
    fn analysis_empty_state_for_missing_type_and_refresh_keeps_filter() {
        let root = temp_root("analysis_type_empty");
        let run = record_test_run(&root, 42, 5);
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), SplitChoice::Test);
        build_and_save_dataset(
            &root,
            "sim-ds",
            DatasetKind::Demonstrations,
            &[run],
            &splits,
            &[],
            "",
        )
        .unwrap();
        crate::analysis::export_for_analysis(&root, "sim-ds", 1).unwrap();
        let mut ws = DataWorkspace::new(&root);
        ws.data_section = DataSection::Analysis;
        assert_eq!(ws.selected_analysis_export, Some(("sim-ds".to_string(), 1)));
        // Switch to Game with no Game export: neutral empty state, no stale plot/records.
        ws.set_run_type(DataRunType::Game);
        assert!(ws.typed_analysis_exports().is_empty());
        assert_eq!(ws.selected_analysis_export, None);
        assert_eq!(ws.analysis_plot, None);
        assert!(ws.analysis_records.is_empty());
        assert!(ws.analysis_error.is_none());
        let (title, lines) = analysis_empty_state(DataRunType::Game);
        assert_eq!(title, "No Game analysis exports yet");
        assert!(lines[0].contains("Storage"));
        assert!(
            !ws.analysis_exports.is_empty(),
            "Simulation mark stays on disk/in list (view filter only)"
        );
        // Refresh keeps the filter/empty state and does not leak the Simulation export.
        ws.refresh_analysis_exports();
        assert_eq!(ws.selected_analysis_export, None);
        assert!(ws.typed_analysis_exports().is_empty());
        // Back to Simulation: auto-selects the simulation export + plot + records.
        ws.set_run_type(DataRunType::Simulation);
        assert_eq!(ws.selected_analysis_export, Some(("sim-ds".to_string(), 1)));
        assert!(ws.analysis_plot.is_some());
        assert!(!ws.analysis_records.is_empty());
    }
}
