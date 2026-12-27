//! Left `OBJECTS` panel aggregation + type browser filters (pure helpers).

use std::collections::{BTreeMap, BTreeSet};

use engine_core::{Scenario, Simulation};

use crate::editor::EditorEntity;

pub const OBJECTS_TITLE: &str = "OBJECTS / STRUCTURE";
pub const CONFIGS_TITLE: &str = "CONFIGS";
/// Kinds with at least this many entities in a container collapse to a bucket.
pub const BUCKET_THRESHOLD: usize = 5;
pub const DEFAULT_PICK_RADIUS: f32 = 3.0;
/// The type browser always draws a result separator after the filter controls.
pub const TYPE_BROWSER_RESULT_SEPARATOR: bool = true;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BucketScope {
    /// Ungrouped explicit entities + all generated (spawned) entities.
    Ungrouped,
    Group(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerRow {
    Bucket {
        kind: String,
        scope: BucketScope,
        total: usize,
        explicit: usize,
        generated: usize,
    },
    Entity(u32),
}

impl ContainerRow {
    pub fn bucket_label(&self) -> String {
        match self {
            ContainerRow::Bucket {
                kind,
                total,
                generated,
                ..
            } => {
                if *generated > 0 {
                    format!("{kind} ({total} · {generated} generated)")
                } else {
                    format!("{kind} ({total})")
                }
            }
            ContainerRow::Entity(_) => String::new(),
        }
    }
}

/// Group a container's entity ids by kind: kinds with >=5 entities become one
/// bucket row (with generated count), kinds with <=4 stay individual entity
/// rows. Order follows first appearance in `ids`.
pub fn container_rows(ids: &[u32], entities: &[EditorEntity]) -> Vec<ContainerRow> {
    let by_id: BTreeMap<u32, &EditorEntity> = entities.iter().map(|e| (e.id, e)).collect();
    let mut order: Vec<String> = Vec::new();
    let mut per_kind: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for id in ids {
        let Some(e) = by_id.get(id) else { continue };
        if !per_kind.contains_key(&e.kind) {
            order.push(e.kind.clone());
        }
        per_kind.entry(e.kind.clone()).or_default().push(*id);
    }
    let mut rows = Vec::new();
    for kind in order {
        let members = per_kind.remove(&kind).unwrap_or_default();
        let total = members.len();
        if total >= BUCKET_THRESHOLD {
            let explicit = members
                .iter()
                .filter(|id| by_id.get(id).is_some_and(|e| e.explicit))
                .count();
            let scope = BucketScope::Ungrouped; // caller rewrites for group containers
            rows.push(ContainerRow::Bucket {
                kind,
                scope,
                total,
                explicit,
                generated: total - explicit,
            });
        } else {
            let mut sorted = members;
            sorted.sort_unstable();
            rows.extend(sorted.into_iter().map(ContainerRow::Entity));
        }
    }
    rows
}

/// Re-scope bucket rows inside a group container.
pub fn rows_with_scope(rows: Vec<ContainerRow>, scope: BucketScope) -> Vec<ContainerRow> {
    rows.into_iter()
        .map(|r| match r {
            ContainerRow::Bucket {
                kind,
                total,
                explicit,
                generated,
                ..
            } => ContainerRow::Bucket {
                kind,
                scope,
                total,
                explicit,
                generated,
            },
            other => other,
        })
        .collect()
}

/// Entity ids belonging to a bucket `(scope, kind)`.
pub fn bucket_member_ids(
    scope: BucketScope,
    kind: &str,
    scenario: &Scenario,
    entities: &[EditorEntity],
) -> Vec<u32> {
    let mut ids: Vec<u32> = match scope {
        BucketScope::Group(gi) => scenario
            .groups()
            .get(gi)
            .map(|g| g.entities.iter().map(|&i| i as u32).collect())
            .unwrap_or_default(),
        BucketScope::Ungrouped => {
            let grouped: BTreeSet<u32> = scenario
                .groups()
                .iter()
                .flat_map(|g| g.entities.iter().map(|&i| i as u32))
                .collect();
            entities
                .iter()
                .filter(|e| !grouped.contains(&e.id))
                .map(|e| e.id)
                .collect()
        }
    };
    ids.retain(|id| {
        entities
            .iter()
            .find(|e| e.id == *id)
            .is_some_and(|e| e.kind == kind)
    });
    ids.sort_unstable();
    ids
}

/// Entity row label: name (when set) + kind + secondary id.
pub fn entity_label_named(e: &EditorEntity, name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("{n} · {} #{}", e.kind, e.id),
        None => format!("{} #{}", e.kind, e.id),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObjectState {
    Resting,
    Moving,
    Airborne,
    Carried,
    Generated,
}

impl ObjectState {
    pub const ALL: [ObjectState; 5] = [
        ObjectState::Resting,
        ObjectState::Moving,
        ObjectState::Airborne,
        ObjectState::Carried,
        ObjectState::Generated,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Resting => "resting",
            Self::Moving => "moving",
            Self::Airborne => "airborne",
            Self::Carried => "carried",
            Self::Generated => "generated",
        }
    }
}

/// Classify an entity's state for browser filtering: generated entities are
/// `Generated`; explicit ones are Carried > Airborne (!supported) > Moving >
/// Resting.
pub fn object_state(
    e: &EditorEntity,
    sim: Option<&Simulation>,
    carried: Option<u32>,
) -> ObjectState {
    if !e.explicit {
        return ObjectState::Generated;
    }
    if carried == Some(e.id) {
        return ObjectState::Carried;
    }
    if let Some(sim) = sim {
        if sim.view().iter().any(|p| p.id == e.id) && !sim.is_supported(e.id) {
            return ObjectState::Airborne;
        }
    }
    if e.speed > 0.05 || (e.velocity[0] * e.velocity[0] + e.velocity[2] * e.velocity[2]).sqrt() > 0.05
    {
        ObjectState::Moving
    } else {
        ObjectState::Resting
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BrowserEntity {
    pub id: u32,
    pub kind: String,
    pub name: String,
    pub tags: Vec<String>,
    pub position: [f32; 3],
    pub size: f32,
    pub state: ObjectState,
    pub explicit: bool,
}

pub type EntityMetaMap = BTreeMap<u32, (String, Vec<String>)>;

/// Maximum rows shown in the left OBJECTS (and in-scene palette) list before
/// the area is capped at this many visible rows, scrollable, with search.
pub const LIST_VISIBLE_ROWS: usize = 4;
/// Approximate row height (button + item spacing) for the 4-row cap.
pub const LIST_ROW_HEIGHT: f32 = 32.0;

/// Scroll-area max height for a list with `row_count` rows: `None` when the
/// list fits in <= 4 rows (no scroll/search chrome), `Some(4 rows)` otherwise.
pub fn list_scroll_max_height(row_count: usize) -> Option<f32> {
    (row_count > LIST_VISIBLE_ROWS).then_some(LIST_VISIBLE_ROWS as f32 * LIST_ROW_HEIGHT)
}

/// Palette "IN SCENE" rows are taller (24 px button + asset-name caption + gaps):
/// cap at 4 visible rows when there are more than 4 in-scene kinds.
pub const PALETTE_ROW_HEIGHT: f32 = 42.0;
pub fn palette_scroll_max_height(row_count: usize) -> Option<f32> {
    (row_count > LIST_VISIBLE_ROWS).then_some(LIST_VISIBLE_ROWS as f32 * PALETTE_ROW_HEIGHT)
}

/// Case-insensitive outliner search match: id (`#3` / `3`), kind, name, tags,
/// or the combined `kind #id` label.
pub fn outliner_query_matches(e: &EditorEntity, name: Option<&str>, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let id = e.id.to_string();
    q.trim_start_matches('#') == id
        || e.kind.to_lowercase().contains(&q)
        || name.is_some_and(|n| n.to_lowercase().contains(&q))
        || e.tags.iter().any(|t| t.to_lowercase().contains(&q))
        || format!("{} #{}", e.kind, e.id).to_lowercase().contains(&q)
}

/// Filter outliner ids by the search query (preserves input order); keeps
/// group/bucket membership workable because buckets are built afterwards.
pub fn filter_outliner_ids(
    ids: &[u32],
    entities: &[EditorEntity],
    meta: &EntityMetaMap,
    query: &str,
) -> Vec<u32> {
    if query.trim().is_empty() {
        return ids.to_vec();
    }
    ids.iter()
        .copied()
        .filter(|id| {
            entities.iter().find(|e| e.id == *id).is_some_and(|e| {
                let name = meta.get(id).map(|m| m.0.as_str());
                outliner_query_matches(e, name, query)
            })
        })
        .collect()
}

/// Build browser rows for `ids` with metadata (name/tags) and computed state.
pub fn browser_entities(
    entities: &[EditorEntity],
    ids: &[u32],
    sim: Option<&Simulation>,
    carried: Option<u32>,
    meta: &EntityMetaMap,
) -> Vec<BrowserEntity> {
    let mut out = Vec::new();
    for id in ids {
        let Some(e) = entities.iter().find(|e| e.id == *id) else {
            continue;
        };
        let (name, tags) = meta
            .get(id)
            .cloned()
            .unwrap_or_else(|| (String::new(), Vec::new()));
        out.push(BrowserEntity {
            id: e.id,
            kind: e.kind.clone(),
            name,
            tags,
            position: e.position,
            size: e.size,
            state: object_state(e, sim, carried),
            explicit: e.explicit,
        });
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectSort {
    Id,
    Distance,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeFilters {
    /// Matches id, name or any tag (case-insensitive substring).
    pub search: String,
    /// Multi-select tag chips: item must have at least one selected tag.
    pub tags: BTreeSet<String>,
    /// Spatial pick location: filter to entities within `pick_radius` of this
    /// world point (set by viewport pick mode / Near player); results sorted
    /// nearest when present.
    pub pick_point: Option<[f32; 3]>,
    /// Pick radius in world units (default 3.0).
    pub pick_radius: f32,
    pub states: BTreeSet<ObjectState>,
    pub size_min: f32,
    pub size_max: f32,
    pub sort: ObjectSort,
    /// Reference point for distance sorting.
    pub sort_point: [f32; 3],
}

impl Default for TypeFilters {
    fn default() -> Self {
        Self {
            search: String::new(),
            tags: BTreeSet::new(),
            pick_point: None,
            pick_radius: DEFAULT_PICK_RADIUS,
            states: BTreeSet::new(),
            size_min: 0.0,
            size_max: 1.0e6,
            sort: ObjectSort::Id,
            sort_point: [0.0; 3],
        }
    }
}

/// Unique sorted tags present across items (for chip filters).
pub fn available_tags(items: &[BrowserEntity]) -> Vec<String> {
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for item in items {
        for t in &item.tags {
            tags.insert(t.clone());
        }
    }
    tags.into_iter().collect()
}

fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Apply search + filters + sort; returns matching entity ids in order.
pub fn apply_filters(items: &[BrowserEntity], f: &TypeFilters) -> Vec<u32> {
    let needle = f.search.trim().to_lowercase();
    let mut matched: Vec<&BrowserEntity> = items
        .iter()
        .filter(|it| {
            if !needle.is_empty() {
                let id_match = it.id.to_string().contains(&needle);
                let name_match = it.name.to_lowercase().contains(&needle);
                let tag_match = it.tags.iter().any(|t| t.to_lowercase().contains(&needle));
                if !(id_match || name_match || tag_match) {
                    return false;
                }
            }
            if !f.tags.is_empty() && !it.tags.iter().any(|t| f.tags.contains(t)) {
                return false;
            }
            if let Some(point) = f.pick_point {
                if dist3(it.position, point) > f.pick_radius + 1e-6 {
                    return false;
                }
            }
            if !f.states.is_empty() && !f.states.contains(&it.state) {
                return false;
            }
            if it.size < f.size_min - 1e-6 || it.size > f.size_max + 1e-6 {
                return false;
            }
            true
        })
        .collect();
    // A picked location always sorts nearest-first around the pick point.
    if let Some(point) = f.pick_point {
        matched.sort_by(|a, b| {
            dist3(a.position, point)
                .partial_cmp(&dist3(b.position, point))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.id.cmp(&b.id))
        });
    } else {
        match f.sort {
            ObjectSort::Id => matched.sort_by_key(|it| it.id),
            ObjectSort::Distance => matched.sort_by(|a, b| {
                dist3(a.position, f.sort_point)
                    .partial_cmp(&dist3(b.position, f.sort_point))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.id.cmp(&b.id))
            }),
        }
    }
    matched.into_iter().map(|it| it.id).collect()
}

/// Distance from a picked location (for row display); `None` without a pick.
pub fn pick_distance(item: &BrowserEntity, f: &TypeFilters) -> Option<f32> {
    f.pick_point.map(|p| dist3(item.position, p))
}

/// Enter pick-location mode helper; cancels cleanly on Esc.
pub fn cancel_location_pick(active: &mut bool) {
    *active = false;
}

/// Apply a picked viewport point as the spatial filter (nearest-sorted).
pub fn apply_location_pick(f: &mut TypeFilters, point: [f32; 3]) {
    f.pick_point = Some(point);
    if f.pick_radius <= 0.0 {
        f.pick_radius = DEFAULT_PICK_RADIUS;
    }
}

/// Clear the picked location filter.
pub fn clear_location_pick(f: &mut TypeFilters) {
    f.pick_point = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::EditorEntity;

    fn e(id: u32, kind: &str, pos: [f32; 3], size: f32, explicit: bool, speed: f32) -> EditorEntity {
        EditorEntity {
            id,
            kind: kind.into(),
            position: pos,
            rotation: [0.0; 3],
            velocity: [speed, 0.0, 0.0],
            size,
            speed,
            name: None,
            tags: Vec::new(),
            explicit,
        }
    }

    #[test]
    fn titles_and_aggregation_four_single_vs_five_bucket_with_generated() {
        assert_eq!(OBJECTS_TITLE, "OBJECTS / STRUCTURE");
        assert_eq!(CONFIGS_TITLE, "CONFIGS");
        let mut ents = Vec::new();
        for i in 0..4u32 {
            ents.push(e(i, "crate", [i as f32, 0.0, 0.0], 0.2, true, 0.0));
        }
        // 4 crates -> 4 individual rows.
        let rows = container_rows(&(0..4).collect::<Vec<_>>(), &ents);
        assert!(rows.iter().all(|r| matches!(r, ContainerRow::Entity(_))));
        assert_eq!(rows.len(), 4);
        // 5th crate + generated crates -> one bucket with generated count.
        for i in 4..7u32 {
            ents.push(e(i, "crate", [i as f32, 0.0, 0.0], 0.2, i == 4, 0.0));
        }
        ents.push(e(7, "ball", [0.0, 1.0, 0.0], 0.1, true, 0.0));
        let ids: Vec<u32> = (0..8).collect();
        let rows = container_rows(&ids, &ents);
        // crate bucket (7 total: 5 explicit + 2 generated) then single ball.
        assert_eq!(rows.len(), 2);
        match &rows[0] {
            ContainerRow::Bucket { kind, total, explicit, generated, .. } => {
                assert_eq!(kind, "crate");
                assert_eq!((*total, *explicit, *generated), (7, 5, 2));
                assert_eq!(rows[0].bucket_label(), "crate (7 · 2 generated)");
            }
            _ => panic!("expected crate bucket"),
        }
        assert_eq!(rows[1], ContainerRow::Entity(7));
        // Per-kind: 5 crates bucket but 4 balls stay individual.
        let mut ents2: Vec<EditorEntity> = (0..5).map(|i| e(i, "crate", [0.0; 3], 0.2, true, 0.0)).collect();
        ents2.extend((5..9).map(|i| e(i, "ball", [0.0; 3], 0.1, true, 0.0)));
        let rows = container_rows(&(0..9).collect::<Vec<_>>(), &ents2);
        assert!(matches!(rows[0], ContainerRow::Bucket { .. }));
        assert_eq!(rows.iter().filter(|r| matches!(r, ContainerRow::Entity(_))).count(), 4);
        // Group container scope: all 5 crates in a group become a group-scoped bucket.
        let scoped = rows_with_scope(container_rows(&[0, 1, 2, 3, 4], &ents2), BucketScope::Group(2));
        assert!(matches!(scoped[0], ContainerRow::Bucket { scope: BucketScope::Group(2), .. }));
    }

    #[test]
    fn bucket_member_ids_split_grouped_vs_ungrouped_with_generated() {
        let mut scenario = Scenario::default();
        for _ in 0..6 {
            scenario.add_entity("particle", [0.0; 3]).unwrap();
        }
        scenario.add_group("G", vec![0, 1, 2]).unwrap();
        let mut ents: Vec<EditorEntity> = (0..4u32)
            .map(|i| e(i, "particle", [i as f32, 0.0, 0.0], 0.1, true, 0.0))
            .collect();
        ents.extend((4..7u32).map(|i| e(i, "particle", [i as f32, 0.0, 0.0], 0.1, false, 0.0)));
        let grouped = bucket_member_ids(BucketScope::Group(0), "particle", &scenario, &ents);
        assert_eq!(grouped, vec![0, 1, 2]);
        let ungrouped = bucket_member_ids(BucketScope::Ungrouped, "particle", &scenario, &ents);
        assert_eq!(ungrouped, vec![3, 4, 5, 6]);
        assert_eq!(
            entity_label_named(&ents[0], Some("hero")),
            "hero · particle #0"
        );
        assert_eq!(entity_label_named(&ents[0], None), "particle #0");
    }

    #[test]
    fn browser_filters_search_tags_location_near_state_size_sort() {
        let mut items = vec![
            BrowserEntity { id: 1, kind: "crate".into(), name: "Red Box".into(), tags: vec!["red".into(), "heavy".into()], position: [0.0, 0.0, 0.0], size: 0.3, state: ObjectState::Resting, explicit: true },
            BrowserEntity { id: 2, kind: "crate".into(), name: "Blue Box".into(), tags: vec!["blue".into()], position: [2.0, 0.0, 0.0], size: 0.2, state: ObjectState::Moving, explicit: true },
            BrowserEntity { id: 3, kind: "crate".into(), name: String::new(), tags: vec!["red".into()], position: [5.0, 1.0, 0.0], size: 0.5, state: ObjectState::Airborne, explicit: true },
            BrowserEntity { id: 4, kind: "crate".into(), name: "Held".into(), tags: vec![], position: [1.0, 0.5, 0.0], size: 0.1, state: ObjectState::Carried, explicit: true },
            BrowserEntity { id: 5, kind: "crate".into(), name: String::new(), tags: vec!["spawn".into()], position: [0.5, 0.0, 0.0], size: 0.15, state: ObjectState::Generated, explicit: false },
        ];
        assert_eq!(available_tags(&items), vec!["blue", "heavy", "red", "spawn"]);
        let mut f = TypeFilters::default();
        assert_eq!(apply_filters(&items, &f), vec![1, 2, 3, 4, 5]);
        // Search: id, name (case-insensitive), tag.
        f.search = "3".into();
        assert_eq!(apply_filters(&items, &f), vec![3]);
        f.search = "box".into();
        assert_eq!(apply_filters(&items, &f), vec![1, 2]);
        f.search = "heavy".into();
        assert_eq!(apply_filters(&items, &f), vec![1]);
        f.search.clear();
        // Tags multi-select (any selected tag matches).
        f.tags.insert("red".into());
        f.tags.insert("spawn".into());
        assert_eq!(apply_filters(&items, &f), vec![1, 3, 5]);
        f.tags.clear();
        // Spatial pick location + radius (default 3.0), nearest-first sorted.
        assert_eq!(f.pick_radius, 3.0);
        apply_location_pick(&mut f, [0.0, 0.0, 0.0]);
        f.pick_radius = 1.0;
        assert_eq!(apply_filters(&items, &f), vec![1, 5]);
        assert_eq!(pick_distance(&items[0], &f), Some(0.0));
        // Default radius 3.0 includes 1,2,4,5 (distances 0,2,~1.1,0.5) nearest first.
        f.pick_radius = 3.0;
        assert_eq!(apply_filters(&items, &f), vec![1, 5, 4, 2]);
        // Esc cancels pick mode without altering the filter point.
        let mut active = true;
        cancel_location_pick(&mut active);
        assert!(!active);
        assert_eq!(f.pick_point, Some([0.0, 0.0, 0.0]));
        clear_location_pick(&mut f);
        assert_eq!(f.pick_point, None);
        assert_eq!(apply_filters(&items, &f), vec![1, 2, 3, 4, 5]);
        assert!(TYPE_BROWSER_RESULT_SEPARATOR);
        // State filter.
        f.states.insert(ObjectState::Airborne);
        f.states.insert(ObjectState::Generated);
        assert_eq!(apply_filters(&items, &f), vec![3, 5]);
        f.states.clear();
        // Size range.
        f.size_min = 0.15;
        f.size_max = 0.35;
        assert_eq!(apply_filters(&items, &f), vec![1, 2, 5]);
        f.size_min = 0.0;
        f.size_max = 1.0e6;
        // Sort by id vs distance from sort point.
        f.sort = ObjectSort::Distance;
        f.sort_point = [5.0, 0.0, 0.0];
        assert_eq!(apply_filters(&items, &f), vec![3, 2, 4, 5, 1]);
        f.sort = ObjectSort::Id;
        assert_eq!(apply_filters(&items, &f), vec![1, 2, 3, 4, 5]);
        // State classification helper.
        let ee = e(9, "crate", [0.0; 3], 0.2, true, 0.0);
        assert_eq!(object_state(&ee, None, Some(9)), ObjectState::Carried);
        assert_eq!(object_state(&ee, None, None), ObjectState::Resting);
        let moving = e(10, "crate", [0.0; 3], 0.2, true, 1.0);
        assert_eq!(object_state(&moving, None, None), ObjectState::Moving);
        let generated_ent = e(11, "crate", [0.0; 3], 0.2, false, 1.0);
        assert_eq!(object_state(&generated_ent, None, None), ObjectState::Generated);
        items.clear();
    }
    #[test]
    fn outliner_search_and_row_cap_helpers() {
        let mut a = EditorEntity {
            id: 3,
            kind: "crate".into(),
            position: [0.0; 3],
            rotation: [0.0; 3],
            velocity: [0.0; 3],
            size: 0.3,
            speed: 0.0,
            name: None,
            tags: vec!["hero".into()],
            explicit: true,
        };
        let mut b = a.clone();
        b.id = 12;
        b.kind = "player".into();
        b.tags.clear();
        let mut meta = EntityMetaMap::new();
        meta.insert(3, ("Supply Crate".into(), vec!["hero".into()]));
        let ids = vec![3, 12];
        let all = vec![a.clone(), b.clone()];
        assert_eq!(filter_outliner_ids(&ids, &all, &meta, ""), ids);
        assert_eq!(filter_outliner_ids(&ids, &all, &meta, "  "), ids);
        // Matches name, kind, id (with/without '#'), tag, combined label, case.
        for q in ["supply", "CRATE", "#3", "3", "hero", "crate #3"] {
            assert_eq!(filter_outliner_ids(&ids, &all, &meta, q), vec![3], "query {q}");
        }
        assert_eq!(filter_outliner_ids(&ids, &all, &meta, "player"), vec![12]);
        assert!(filter_outliner_ids(&ids, &all, &meta, "nope").is_empty());
        // Row cap: <= 4 rows -> no scroll/search chrome; > 4 -> capped height.
        assert_eq!(list_scroll_max_height(0), None);
        assert_eq!(list_scroll_max_height(4), None);
        assert_eq!(list_scroll_max_height(5), Some(4.0 * LIST_ROW_HEIGHT));
        assert!(list_scroll_max_height(21).unwrap() > 0.0);
        assert_eq!(palette_scroll_max_height(3), None);
        assert_eq!(palette_scroll_max_height(4), None);
        assert_eq!(palette_scroll_max_height(15), Some(4.0 * PALETTE_ROW_HEIGHT));
        a.explicit = false;
        let _ = a;
    }

}
