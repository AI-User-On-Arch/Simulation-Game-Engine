//! Structural diff between two versions of the same dataset.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::analysis::{GameOutcomeSummary, summarize_games};
use crate::dataset::{DatasetManifest, all_member_run_ids, load_dataset};
use crate::recorder::RunStore;

/// Inclusive step slice of a member reference (`None` fields = unbounded).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SliceRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_end: Option<u64>,
}

/// A run whose split assignment changed between versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitChange {
    pub run_id: String,
    pub from: Vec<String>,
    pub to: Vec<String>,
}

/// A run whose member slice changed between versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SliceChange {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SliceRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<SliceRange>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextDiff {
    pub changed: bool,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountDiff {
    pub from: u64,
    pub to: u64,
    pub delta: i64,
}

impl CountDiff {
    fn new(from: u64, to: u64) -> Self {
        Self {
            from,
            to,
            delta: to as i64 - from as i64,
        }
    }
}

/// Game outcome summary delta between versions (`from`/`to` are `None` when a
/// version has no objective game runs; deltas treat missing as zeros).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GamesDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<GameOutcomeSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<GameOutcomeSummary>,
    pub won_delta: i64,
    pub lost_delta: i64,
    pub running_delta: i64,
    pub win_rate_delta: f32,
    pub avg_ticks_delta: f32,
}

impl GamesDiff {
    fn has_changes(&self) -> bool {
        self.won_delta != 0
            || self.lost_delta != 0
            || self.running_delta != 0
            || (self.win_rate_delta).abs() > 1e-6
            || (self.avg_ticks_delta).abs() > 1e-6
    }
}

/// Diff between dataset versions `from_version` and `to_version`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatasetDiff {
    pub name: String,
    pub from_version: u32,
    pub to_version: u32,
    /// True when no listed difference exists (all change lists empty/zero).
    pub identical: bool,
    pub runs_added: Vec<String>,
    pub runs_removed: Vec<String>,
    pub split_changes: Vec<SplitChange>,
    pub slice_changes: Vec<SliceChange>,
    pub tag_diff: TagDiff,
    pub notes: TextDiff,
    pub description: TextDiff,
    pub kind_changed: bool,
    pub kind_from: String,
    pub kind_to: String,
    pub runs: CountDiff,
    pub records: CountDiff,
    pub entity_count_at_start: CountDiff,
    pub games: GamesDiff,
}

impl DatasetDiff {
    pub fn to_json_pretty(&self) -> Result<String, DataError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

fn splits_of(manifest: &DatasetManifest, run_id: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (name, refs) in [
        ("train", &manifest.splits.train),
        ("val", &manifest.splits.val),
        ("test", &manifest.splits.test),
    ] {
        if refs.iter().any(|r| r.run_id == run_id) {
            out.push(name.to_string());
        }
    }
    out
}

fn slice_of(manifest: &DatasetManifest, run_id: &str) -> Option<SliceRange> {
    let pick = |m: &crate::dataset::MemberRef| -> Option<SliceRange> {
        if m.step_start.is_none() && m.step_end.is_none() {
            None
        } else {
            Some(SliceRange {
                step_start: m.step_start,
                step_end: m.step_end,
            })
        }
    };
    for m in &manifest.members {
        if m.run_id == run_id {
            return pick(m);
        }
    }
    for refs in [&manifest.splits.train, &manifest.splits.val, &manifest.splits.test] {
        if let Some(m) = refs.iter().find(|m| m.run_id == run_id) {
            return pick(m);
        }
    }
    None
}

fn member_map(manifest: &DatasetManifest) -> BTreeMap<String, Option<SliceRange>> {
    let mut map = BTreeMap::new();
    for id in all_member_run_ids(&manifest.members, &manifest.splits) {
        let slice = slice_of(manifest, &id);
        map.insert(id, slice);
    }
    map
}

fn games_of(root: &Path, manifest: &DatasetManifest) -> Result<Option<GameOutcomeSummary>, DataError> {
    let store = RunStore::new(root);
    let mut metas = Vec::new();
    for id in all_member_run_ids(&manifest.members, &manifest.splits) {
        if let Ok(m) = store.load_manifest(&id) {
            if let Some(g) = m.game {
                metas.push(g);
            }
        }
    }
    Ok(summarize_games(metas.iter()))
}

/// Compare dataset `name` version `from_version` against `to_version`.
pub fn diff_datasets(
    root: impl AsRef<Path>,
    name: &str,
    from_version: u32,
    to_version: u32,
) -> Result<DatasetDiff, DataError> {
    let root = root.as_ref();
    let from = load_dataset(root, name, from_version)?;
    let to = load_dataset(root, name, to_version)?;
    let fm = member_map(&from);
    let tm = member_map(&to);
    let runs_added: Vec<String> = tm.keys().filter(|k| !fm.contains_key(*k)).cloned().collect();
    let runs_removed: Vec<String> = fm.keys().filter(|k| !tm.contains_key(*k)).cloned().collect();
    let common: Vec<&String> = fm.keys().filter(|k| tm.contains_key(*k)).collect();
    let mut split_changes = Vec::new();
    let mut slice_changes = Vec::new();
    for id in common {
        let fs = splits_of(&from, id);
        let ts = splits_of(&to, id);
        if fs != ts {
            split_changes.push(SplitChange {
                run_id: id.clone(),
                from: fs,
                to: ts,
            });
        }
        let fsl = fm.get(id).cloned().flatten();
        let tsl = tm.get(id).cloned().flatten();
        if fsl != tsl {
            slice_changes.push(SliceChange {
                run_id: id.clone(),
                from: fsl,
                to: tsl,
            });
        }
    }
    let from_tags: BTreeSet<&String> = from.tags.iter().collect();
    let to_tags: BTreeSet<&String> = to.tags.iter().collect();
    let tag_diff = TagDiff {
        added: to_tags.difference(&from_tags).map(|s| (*s).clone()).collect(),
        removed: from_tags.difference(&to_tags).map(|s| (*s).clone()).collect(),
    };
    let notes = TextDiff {
        changed: from.notes != to.notes,
        from: from.notes.clone(),
        to: to.notes.clone(),
    };
    let description = TextDiff {
        changed: from.description != to.description,
        from: from.description.clone(),
        to: to.description.clone(),
    };
    let kind_changed = from.kind != to.kind;
    let runs = CountDiff::new(from.stats.run_count as u64, to.stats.run_count as u64);
    let records = CountDiff::new(from.stats.record_count, to.stats.record_count);
    let entity_count_at_start = CountDiff::new(
        from.stats.entity_count_at_start,
        to.stats.entity_count_at_start,
    );
    let fg = games_of(root, &from)?;
    let tg = games_of(root, &to)?;
    let gv = |g: &Option<GameOutcomeSummary>, f: fn(&GameOutcomeSummary) -> f32| {
        g.as_ref().map(f).unwrap_or(0.0)
    };
    let gu = |g: &Option<GameOutcomeSummary>, f: fn(&GameOutcomeSummary) -> usize| {
        g.as_ref().map(f).unwrap_or(0) as i64
    };
    let games = GamesDiff {
        won_delta: gu(&tg, |g| g.won) - gu(&fg, |g| g.won),
        lost_delta: gu(&tg, |g| g.lost) - gu(&fg, |g| g.lost),
        running_delta: gu(&tg, |g| g.running) - gu(&fg, |g| g.running),
        win_rate_delta: gv(&tg, |g| g.win_rate) - gv(&fg, |g| g.win_rate),
        avg_ticks_delta: gv(&tg, |g| g.avg_ticks) - gv(&fg, |g| g.avg_ticks),
        from: fg,
        to: tg,
    };
    let identical = runs_added.is_empty()
        && runs_removed.is_empty()
        && split_changes.is_empty()
        && slice_changes.is_empty()
        && tag_diff.added.is_empty()
        && tag_diff.removed.is_empty()
        && !notes.changed
        && !description.changed
        && !kind_changed
        && runs.delta == 0
        && records.delta == 0
        && entity_count_at_start.delta == 0
        && !games.has_changes();
    Ok(DatasetDiff {
        name: from.name.clone(),
        from_version,
        to_version,
        identical,
        runs_added,
        runs_removed,
        split_changes,
        slice_changes,
        tag_diff,
        notes,
        description,
        kind_changed,
        kind_from: from.kind.as_str().to_string(),
        kind_to: to.kind.as_str().to_string(),
        runs,
        records,
        entity_count_at_start,
        games,
    })
}
