//! Export-for-Analysis snapshots + pure plot/series helpers for Data mode.
//!
//! The snapshot format and export implementation are shared with `engine-data`
//! (`engine_data::analysis`), so GUI exports match the headless / generated
//! examples (including real `field_ranges`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine_data::{DataError, Record};
#[allow(unused_imports)]
pub use engine_data::{
    ANALYSIS_REF_FILE, ANALYSIS_REF_SCHEMA, AnalysisExportResult, AnalysisRef, AnalysisSnapshot,
    analysis_export_dir, analysis_export_records, export_for_analysis, export_for_analysis_at,
    list_analysis_exports, remove_analysis_export,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DataSection {
    #[default]
    Storage,
    Analysis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlotKind {
    EntitiesOverTime,
    SpeedOverTime,
    OutcomeDistribution,
    SourceBreakdown,
    SplitCounts,
    FieldRanges,
}

impl PlotKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::EntitiesOverTime => "Entities over time",
            Self::SpeedOverTime => "Mean/max speed over time",
            Self::OutcomeDistribution => "Outcome distribution",
            Self::SourceBreakdown => "Source breakdown",
            Self::SplitCounts => "Split counts",
            Self::FieldRanges => "Field ranges",
        }
    }
}

/// Root directory holding all analysis exports.
pub fn listing_export_dir(root: &Path) -> PathBuf {
    engine_data::analysis_exports_root(root)
}

/// Plots available for a snapshot, derived from the data present.
pub fn plots_for_snapshot(snap: &AnalysisSnapshot) -> Vec<PlotKind> {
    let mut plots = Vec::new();
    if snap.records > 0 {
        plots.push(PlotKind::EntitiesOverTime);
        plots.push(PlotKind::SpeedOverTime);
    }
    if !snap.outcome.is_empty() {
        plots.push(PlotKind::OutcomeDistribution);
    }
    if !snap.sources.is_empty() {
        plots.push(PlotKind::SourceBreakdown);
    }
    if !snap.splits.is_empty() {
        plots.push(PlotKind::SplitCounts);
    }
    if !snap.field_ranges.is_empty() {
        plots.push(PlotKind::FieldRanges);
    }
    plots
}

/// Pure series builders from exported records.
pub fn speed_series(records: &[Record]) -> (Vec<u64>, Vec<f32>, Vec<f32>) {
    let steps: Vec<u64> = records.iter().map(|r| r.step).collect();
    let mean: Vec<f32> = records.iter().map(|r| r.mean_speed).collect();
    let max: Vec<f32> = records.iter().map(|r| r.max_speed).collect();
    (steps, mean, max)
}

pub fn entity_series(records: &[Record]) -> (Vec<u64>, Vec<f64>) {
    (
        records.iter().map(|r| r.step).collect(),
        records.iter().map(|r| r.entity_count as f64).collect(),
    )
}

pub fn bars(map: &BTreeMap<String, u64>) -> Vec<(String, f64)> {
    map.iter().map(|(k, v)| (k.clone(), *v as f64)).collect()
}

/// Load the referenced dataset's records for an analysis export. Zero-copy:
/// resolved live from the referenced dataset version via `engine-data`
/// (missing mark or missing referenced dataset returns a clear `Err`).
pub fn load_export_records(
    root: &Path,
    name: &str,
    version: u32,
) -> Result<Vec<Record>, DataError> {
    engine_data::analysis_export_records(root, name, version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_data::{DatasetKind, RecorderConfig, RunSource, RunStore};

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("engine_app_analysis_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record_run(root: &Path, _seed: u64) -> String {
        let mut s = engine_core::Scenario::default();
        s.add_entity("particle", [0.0; 3]).unwrap();
        let cfg = RecorderConfig {
            steps: 4,
            sample_every: 1,
            source: RunSource::Manual,
            scenario_path: "scenarios/test.toml".into(),
            ..Default::default()
        };
        RunStore::new(root).record(&s, &cfg).unwrap().manifest.run_id
    }

    #[test]
    fn export_writes_snapshot_lists_replaces_and_removes() {
        let root = temp_root("export");
        let run = record_run(&root, 1);
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), crate::data_ui::SplitChoice::Test);
        let manifest = crate::data_ui::build_and_save_dataset(
            &root,
            "ds",
            DatasetKind::Demonstrations,
            &[run],
            &splits,
            &["demo".to_string()],
            "",
        )
        .unwrap();
        assert_eq!(manifest.version, 1);
        let res = export_for_analysis(&root, "ds", 1).unwrap();
        assert!(!res.replaced);
        let dir = analysis_export_dir(&root, "ds", 1);
        assert_eq!(res.dir, dir);
        // Zero-copy export: only the small reference mark is written.
        let marker = dir.join(ANALYSIS_REF_FILE);
        assert!(marker.is_file(), "reference mark manifest.json written");
        let mark: AnalysisRef = serde_json::from_str(&std::fs::read_to_string(&marker).unwrap()).unwrap();
        assert_eq!(mark.schema, ANALYSIS_REF_SCHEMA);
        assert_eq!((mark.name.as_str(), mark.version), ("ds", 1));
        for legacy in ["coverage.json", "stats.json", "records.jsonl"] {
            assert!(!dir.join(legacy).exists(), "legacy copy must not be written: {legacy}");
        }
        assert_eq!(res.snapshot.name, "ds");
        assert_eq!(res.snapshot.version, 1);
        assert_eq!(res.snapshot.kind, "demonstrations");
        assert!(res.snapshot.records >= 4);
        assert!(res.snapshot.bytes > 0);
        assert_eq!(res.snapshot.splits.get("test"), Some(&res.snapshot.records));
        let listed = list_analysis_exports(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], res.snapshot);
        // Re-export replaces files and flags replaced.
        let again = export_for_analysis(&root, "ds", 1).unwrap();
        assert!(again.replaced);
        assert_eq!(list_analysis_exports(&root).len(), 1);
        // Records come from the referenced dataset via engine-data and drive series.
        let recs = load_export_records(&root, "ds", 1).unwrap();
        assert_eq!(recs.len() as u64, res.snapshot.records);
        let (steps, mean, max) = speed_series(&recs);
        assert_eq!(steps.len(), recs.len());
        assert_eq!(mean.len(), recs.len());
        assert_eq!(max.len(), recs.len());
        let (esteps, ents) = entity_series(&recs);
        assert_eq!(esteps.len(), recs.len());
        assert!(ents.iter().all(|c| *c >= 1.0));
        // Plot list derived from present data.
        let plots = plots_for_snapshot(&res.snapshot);
        assert!(plots.contains(&PlotKind::EntitiesOverTime));
        assert!(plots.contains(&PlotKind::SpeedOverTime));
        assert!(plots.contains(&PlotKind::SplitCounts));
        // Remove export: marker gone, list empty, records now error clearly.
        remove_analysis_export(&root, "ds", 1).unwrap();
        assert!(list_analysis_exports(&root).is_empty());
        assert!(load_export_records(&root, "ds", 1).is_err(), "missing mark is a clear error");
        assert!(!marker.exists());
    }

    #[test]
    fn plots_series_and_view_state_helpers() {
        let mut snap = AnalysisSnapshot {
            name: "ds".into(),
            version: 2,
            kind: "evaluation".into(),
            runs: 2,
            records: 10,
            bytes: 512,
            exported_unix: 1,
            outcome: BTreeMap::from([("Won".into(), 1), ("Lost".into(), 1)]),
            win_rate: Some(0.5),
            sources: BTreeMap::from([("policy".into(), 2)]),
            splits: BTreeMap::from([("train".into(), 6), ("val".into(), 2), ("test".into(), 2)]),
            run_types: BTreeMap::from([("game".into(), 2)]),
            field_ranges: BTreeMap::from([("speed".into(), (0.0, 2.5))]),
        };
        let plots = plots_for_snapshot(&snap);
        assert!(plots.contains(&PlotKind::EntitiesOverTime));
        assert!(plots.contains(&PlotKind::SpeedOverTime));
        assert!(plots.contains(&PlotKind::OutcomeDistribution));
        assert!(plots.contains(&PlotKind::SourceBreakdown));
        assert!(plots.contains(&PlotKind::SplitCounts));
        assert!(plots.contains(&PlotKind::FieldRanges));
        // Outcome/source absent -> those plots are not offered.
        snap.outcome.clear();
        snap.sources.clear();
        let plots = plots_for_snapshot(&snap);
        assert!(!plots.contains(&PlotKind::OutcomeDistribution));
        assert!(!plots.contains(&PlotKind::SourceBreakdown));
        assert!(plots.contains(&PlotKind::SplitCounts));
        // Bars/win-rate helpers.
        let b = bars(&snap.splits);
        assert_eq!(b[0], ("test".to_string(), 2.0));
        assert_eq!(snap.win_rate, Some(0.5));
        // Path helper + view state.
        assert_eq!(
            analysis_export_dir(&root_placeholder(), "phys", 3),
            PathBuf::from("/data").join("analysis/phys/v3")
        );
        let _ = (speed_series(&[]), entity_series(&[]));
        assert!(load_export_records(Path::new("/nonexistent"), "x", 1).is_err());
    }

    fn root_placeholder() -> PathBuf {
        PathBuf::from("/data")
    }
    #[test]
    fn export_uses_shared_field_ranges_and_deterministic_variant() {
        let root = temp_root("fieldranges");
        let mut sc = engine_core::Scenario::default();
        sc.add_entity("particle", [0.0, 0.0, 0.0]).unwrap();
        sc.entities[0].velocity = Some([1.5, 0.0, -0.5]);
        let cfg = RecorderConfig {
            steps: 6,
            sample_every: 1,
            source: RunSource::Manual,
            scenario_path: "scenarios/move.toml".into(),
            ..Default::default()
        };
        let run = RunStore::new(&root).record(&sc, &cfg).unwrap().manifest.run_id;
        let mut splits = BTreeMap::new();
        splits.insert(run.clone(), crate::data_ui::SplitChoice::Test);
        crate::data_ui::build_and_save_dataset(
            &root,
            "moving",
            DatasetKind::Demonstrations,
            &[run],
            &splits,
            &[],
            "",
        )
        .unwrap();
        // GUI export path delegates to engine-data: real field ranges (not the
        // old hardcoded all-zero stub).
        let res = export_for_analysis(&root, "moving", 1).unwrap();
        let fr = &res.snapshot.field_ranges;
        assert_eq!(fr.len(), 7, "seven field ranges");
        let (pxlo, pxhi) = fr.get("px").copied().unwrap();
        let (pzlo, pzhi) = fr.get("pz").copied().unwrap();
        let (vxlo, vxhi) = fr.get("vx").copied().unwrap();
        assert!(pxhi - pxlo > 0.05, "px range reflects motion: {pxlo}..{pxhi}");
        assert!(pzhi - pzlo > 0.02, "pz range reflects motion: {pzlo}..{pzhi}");
        assert!(vxhi > 0.5 && vxlo <= vxhi, "vx range from shared stats: {vxlo}..{vxhi}");
        assert!(fr.values().any(|(a, b)| *a != 0.0 || *b != 0.0), "not all zeros");
        assert!(plots_for_snapshot(&res.snapshot).contains(&PlotKind::FieldRanges));
        // Deterministic variant: exported_unix = 0 and byte-identical marker.
        let a = export_for_analysis_at(&root, "moving", 1, 0).unwrap();
        let marker_a = std::fs::read(root.join("analysis/moving/v1/manifest.json")).unwrap();
        let b = export_for_analysis_at(&root, "moving", 1, 0).unwrap();
        let marker_b = std::fs::read(root.join("analysis/moving/v1/manifest.json")).unwrap();
        assert_eq!(a.snapshot.exported_unix, 0);
        assert_eq!(b.snapshot, a.snapshot);
        assert_eq!(marker_a, marker_b, "deterministic export is byte-identical");
        // Live list resolves the same snapshot/field ranges from the marker.
        let listed = list_analysis_exports(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].exported_unix, 0);
        assert_eq!(listed[0].field_ranges, res.snapshot.field_ranges);
        assert!(load_export_records(&root, "moving", 1).is_ok());
    }

}
