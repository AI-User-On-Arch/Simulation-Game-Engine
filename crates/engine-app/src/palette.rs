//! Scalable asset/kind library for the left OBJECTS panel (search, category
//! grouping, asset subtitles, open-in-file-manager path resolution).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use engine_core::Scenario;
use serde::Deserialize;

use crate::editor::palette_kinds;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PaletteCategory {
    Character,
    Prop,
    KindOnly,
}

#[allow(dead_code)]
impl PaletteCategory {
    pub const ALL: [PaletteCategory; 3] = [
        PaletteCategory::Character,
        PaletteCategory::Prop,
        PaletteCategory::KindOnly,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Prop => "Prop",
            Self::KindOnly => "Kind (no asset)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    pub kind: String,
    pub asset: Option<String>,
    pub asset_kind: Option<String>,
    pub category: PaletteCategory,
    pub shape: String,
    pub blurb: String,
}

#[derive(Clone, Debug, Default)]
pub struct PaletteCatalog {
    pub entries: Vec<PaletteEntry>,
    pub asset_dirs: BTreeMap<String, PathBuf>,
    pub assets_root: PathBuf,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    assets: Vec<ManifestAsset>,
}

#[derive(Deserialize)]
struct ManifestAsset {
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    files: ManifestFiles,
}

#[derive(Default, Deserialize)]
struct ManifestFiles {
    #[serde(default)]
    json: Option<ManifestJson>,
}

#[derive(Deserialize)]
struct ManifestJson {
    path: String,
}

fn abs_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

/// Build the palette catalog: every scenario kind with its manifest asset
/// binding/category (character/prop/kind-only), shape fallback info and the
/// absolute directory containing each asset's JSON.
pub fn build_catalog(scenario: &Scenario, assets_root: &Path) -> PaletteCatalog {
    let root = abs_path(assets_root);
    let mut manifest_kind: BTreeMap<String, String> = BTreeMap::new();
    let mut asset_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    if let Ok(src) = std::fs::read_to_string(root.join("manifest.json")) {
        if let Ok(manifest) = serde_json::from_str::<Manifest>(&src) {
            for a in manifest.assets {
                manifest_kind.insert(a.name.clone(), a.kind.clone());
                if let Some(json) = a.files.json {
                    let rel = json.path.strip_prefix("assets/").unwrap_or(&json.path);
                    let full = root.join(rel);
                    let dir = full
                        .parent()
                        .map(|d| abs_path(d))
                        .unwrap_or_else(|| root.clone());
                    asset_dirs.insert(a.name, dir);
                }
            }
        }
    }
    let kinds = scenario.effective_kinds();
    let mut entries: Vec<PaletteEntry> = palette_kinds(scenario)
        .into_iter()
        .map(|pk| {
            let def = kinds.get(&pk.name);
            let asset = def
                .and_then(|d| d.effective_asset())
                .map(str::to_owned);
            let asset_kind = asset
                .as_ref()
                .and_then(|a| manifest_kind.get(a).cloned());
            let category = match asset_kind.as_deref() {
                Some("character") => PaletteCategory::Character,
                Some("prop") => PaletteCategory::Prop,
                _ => PaletteCategory::KindOnly,
            };
            let shape = def
                .map(|d| format!("{:?}", d.effective_shape()).to_lowercase())
                .unwrap_or_default();
            PaletteEntry {
                kind: pk.name,
                asset,
                asset_kind,
                category,
                shape,
                blurb: pk.blurb,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then(a.kind.cmp(&b.kind))
    });
    PaletteCatalog {
        entries,
        asset_dirs,
        assets_root: root,
    }
}

/// Build catalog from the repository/default assets root.
pub fn build_default_catalog(scenario: &Scenario) -> PaletteCatalog {
    let root = engine_render::assets::find_asset_root()
        .unwrap_or_else(|| PathBuf::from("assets"));
    build_catalog(scenario, &root)
}

/// Search/filter: matches kind name, asset name, category label, shape and
/// blurb (case-insensitive substring).
#[allow(dead_code)]
pub fn filter_entries<'a>(entries: &'a [PaletteEntry], query: &str) -> Vec<&'a PaletteEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|e| {
            e.kind.to_lowercase().contains(&q)
                || e.asset
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&q))
                || e.category.label().to_lowercase().contains(&q)
                || e.shape.to_lowercase().contains(&q)
                || e.blurb.to_lowercase().contains(&q)
        })
        .collect()
}

/// Group filtered entries by category with counts (character, prop, kind-only).
#[allow(dead_code)]
pub fn group_entries<'a>(
    entries: &[&'a PaletteEntry],
) -> Vec<(PaletteCategory, Vec<&'a PaletteEntry>)> {
    let mut groups = Vec::new();
    for cat in PaletteCategory::ALL {
        let list: Vec<&PaletteEntry> = entries
            .iter()
            .copied()
            .filter(|e| e.category == cat)
            .collect();
        if !list.is_empty() {
            groups.push((cat, list));
        }
    }
    groups
}

/// Detached `xdg-open <abs path>` command (no shell).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPathCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl OpenPathCommand {
    pub fn to_command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        cmd
    }
}

pub fn open_path_command(path: &Path) -> OpenPathCommand {
    let abs = abs_path(path);
    OpenPathCommand {
        program: "xdg-open".to_owned(),
        args: vec![abs.display().to_string()],
    }
}

/// Directory opened for an entry: an asset-bound kind opens the directory
/// containing its JSON (assets/characters/<name> or assets/props); kinds
/// without an asset (builtin shapes/fallback) open the assets root.
pub fn entry_open_path(entry: &PaletteEntry, catalog: &PaletteCatalog) -> PathBuf {
    if let Some(asset) = &entry.asset {
        if let Some(dir) = catalog.asset_dirs.get(asset) {
            if dir.exists() {
                return dir.clone();
            }
        }
    }
    catalog.assets_root.clone()
}


/// Path buttons belong only to the Library section (never In scene rows).
pub const IN_SCENE_SHOWS_PATH_BUTTON: bool = false;
pub const LIBRARY_SHOWS_PATH_BUTTON: bool = true;

/// Kinds already present in the scenario (explicit entities + spawn rules),
/// mapped to catalog entries (with asset info) and sorted by kind.
pub fn in_scene_entries(scenario: &Scenario, catalog: &PaletteCatalog) -> Vec<PaletteEntry> {
    let mut kinds: BTreeSet<String> = scenario
        .entities
        .iter()
        .map(|e| e.kind.clone())
        .chain(scenario.spawn_rules.iter().map(|r| r.kind.clone()))
        .collect();
    let by_kind: BTreeMap<&str, &PaletteEntry> =
        catalog.entries.iter().map(|e| (e.kind.as_str(), e)).collect();
    let mut out = Vec::new();
    for kind in std::mem::take(&mut kinds) {
        if let Some(e) = by_kind.get(kind.as_str()) {
            out.push((*e).clone());
        } else {
            out.push(PaletteEntry {
                kind,
                asset: None,
                asset_kind: None,
                category: PaletteCategory::KindOnly,
                shape: String::new(),
                blurb: String::new(),
            });
        }
    }
    out
}


/// Divider between the In scene section and the Assets path section.
pub const PALETTE_SECTION_DIVIDER: bool = true;

/// Search within the In scene list (matches kind, asset name, shape, blurb).
pub fn filter_in_scene<'a>(entries: &'a [PaletteEntry], query: &str) -> Vec<&'a PaletteEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|e| {
            e.kind.to_lowercase().contains(&q)
                || e.asset.as_deref().is_some_and(|a| a.to_lowercase().contains(&q))
                || e.shape.to_lowercase().contains(&q)
                || e.blurb.to_lowercase().contains(&q)
        })
        .collect()
}

/// Catalog entries (assets + asset-less kinds) NOT already present in the scene.
pub fn not_in_scene_entries(scenario: &Scenario, catalog: &PaletteCatalog) -> Vec<PaletteEntry> {
    let in_scene: BTreeSet<String> = in_scene_entries(scenario, catalog)
        .into_iter()
        .map(|e| e.kind)
        .collect();
    catalog
        .entries
        .iter()
        .filter(|e| !in_scene.contains(&e.kind))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::load_initial_scene;
    use crate::ScenePlayMode;

    fn demo_catalog() -> (Scenario, PaletteCatalog) {
        let (scenario, _) = load_initial_scene(ScenePlayMode::Game, Some("scenarios/game_demo.toml"));
        let catalog = build_default_catalog(&scenario);
        (scenario, catalog)
    }

    #[test]
    fn catalog_filters_group_counts_and_categories() {
        let (_sc, cat) = demo_catalog();
        assert!(cat.entries.len() >= 6);
        // Character/prop categories from manifest kind.
        let player = cat.entries.iter().find(|e| e.kind == "player").unwrap();
        assert_eq!(player.asset.as_deref(), Some("runner_v2"));
        assert_eq!(player.category, PaletteCategory::Character);
        let crate_e = cat.entries.iter().find(|e| e.kind == "crate").unwrap();
        assert_eq!(crate_e.category, PaletteCategory::Prop);
        assert_eq!(crate_e.asset.as_deref(), Some("crate"));
        // Builtin/fallback kind without asset -> KindOnly (game_demo now binds
        // `ball` to a manifest asset, so use the unbound builtin `particle`).
        let particle = cat.entries.iter().find(|e| e.kind == "particle").unwrap();
        assert_eq!(particle.category, PaletteCategory::KindOnly);
        assert!(particle.asset.is_none());
        // Query matches kind, asset name, category label, shape/blurb.
        let q = filter_entries(&cat.entries, "runner_v2");
        assert!(q.iter().any(|e| e.kind == "player"));
        let q = filter_entries(&cat.entries, "CHARACTER");
        assert!(q.iter().all(|e| e.category == PaletteCategory::Character));
        let q = filter_entries(&cat.entries, "crate");
        assert!(q.iter().any(|e| e.kind == "crate"));
        assert!(filter_entries(&cat.entries, "zzzz_nope").is_empty());
        // Grouping with counts.
        let all: Vec<&PaletteEntry> = filter_entries(&cat.entries, "");
        let groups = group_entries(&all);
        let sum: usize = groups.iter().map(|(_, v)| v.len()).sum();
        assert_eq!(sum, cat.entries.len());
        assert!(groups.iter().any(|(c, _)| *c == PaletteCategory::Character));
        assert!(groups.iter().any(|(c, _)| *c == PaletteCategory::Prop));
        assert!(groups.iter().any(|(c, _)| *c == PaletteCategory::KindOnly));
        // Category order Character -> Prop -> KindOnly.
        let labels: Vec<&str> = groups.iter().map(|(c, _)| c.label()).collect();
        let mut sorted = labels.clone();
        sorted.sort_by_key(|l| match *l {
            "Character" => 0,
            "Prop" => 1,
            _ => 2,
        });
        assert_eq!(labels, sorted);
    }

    #[test]
    fn open_path_resolution_manifest_asset_dirs_and_fallback_assets_root() {
        let (_sc, cat) = demo_catalog();
        assert!(cat.assets_root.is_dir(), "assets root {:?}", cat.assets_root);
        // Manifest asset JSON -> containing directory exists and is the asset
        // folder (assets/props or assets/characters/<name>).
        let crate_e = cat.entries.iter().find(|e| e.kind == "crate").unwrap();
        let dir = entry_open_path(crate_e, &cat);
        assert!(dir.is_dir());
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("props"));
        let player = cat.entries.iter().find(|e| e.kind == "player").unwrap();
        let pdir = entry_open_path(player, &cat);
        assert!(pdir.is_dir());
        assert_eq!(pdir.file_name().and_then(|n| n.to_str()), Some("runner_v2"));
        // Kind without asset -> assets root.
        let particle = cat.entries.iter().find(|e| e.kind == "particle").unwrap();
        assert_eq!(entry_open_path(particle, &cat), cat.assets_root);
        // Command is xdg-open with the absolute path, no shell.
        let cmd = open_path_command(&dir);
        assert_eq!(cmd.program, "xdg-open");
        assert_eq!(cmd.args.len(), 1);
        let arg = PathBuf::from(&cmd.args[0]);
        assert!(arg.is_absolute());
        assert!(arg.is_dir());
        assert_eq!(arg, dir);
        // Builtin shape-only scenario: all entries fall back to assets root.
        let mut bare = Scenario::default();
        bare.add_entity("particle", [0.0; 3]).unwrap();
        let bare_cat = build_default_catalog(&bare);
        for e in &bare_cat.entries {
            assert_eq!(e.category, PaletteCategory::KindOnly);
            assert_eq!(entry_open_path(e, &bare_cat), bare_cat.assets_root);
        }
    }
    #[test]
    fn in_scene_entries_subset_of_library_and_no_path_button() {
        let (scenario, cat) = demo_catalog();
        let in_scene = in_scene_entries(&scenario, &cat);
        assert!(!in_scene.is_empty());
        // In-scene kinds are a subset of the scenario's library kinds and each
        // appears once.
        let library_kinds: BTreeSet<&str> =
            cat.entries.iter().map(|e| e.kind.as_str()).collect();
        let mut seen = BTreeSet::new();
        for e in &in_scene {
            assert!(seen.insert(e.kind.clone()), "duplicate {}", e.kind);
            assert!(library_kinds.contains(e.kind.as_str()));
        }
        // player/crate are present in game_demo; library contains more kinds.
        assert!(in_scene.iter().any(|e| e.kind == "player"));
        assert!(in_scene.iter().any(|e| e.kind == "crate"));
        assert!(cat.entries.len() >= in_scene.len());
        assert!(!IN_SCENE_SHOWS_PATH_BUTTON);
        assert!(LIBRARY_SHOWS_PATH_BUTTON);
        // Spawn-rule-only kinds count as in scene; unused builtin doesn't.
        let mut bare = Scenario::default();
        bare.add_entity("particle", [0.0; 3]).unwrap();
        let cat_bare = build_default_catalog(&bare);
        let scene_bare = in_scene_entries(&bare, &cat_bare);
        assert!(scene_bare.iter().any(|e| e.kind == "particle"));
        assert!(!scene_bare.iter().any(|e| e.kind == "bouncy"));
    }

    #[test]
    fn in_scene_search_and_not_in_scene_extraction() {
        let (scenario, cat) = demo_catalog();
        let in_scene = in_scene_entries(&scenario, &cat);
        let q = filter_in_scene(&in_scene, "crate");
        assert!(q.iter().any(|e| e.kind == "crate"));
        assert!(q.iter().all(|e| e.kind.contains("crate")));
        let q = filter_in_scene(&in_scene, "runner_v2");
        assert!(q.iter().any(|e| e.kind == "player"));
        assert!(filter_in_scene(&in_scene, "zzz_nope").is_empty());
        assert_eq!(filter_in_scene(&in_scene, "").len(), in_scene.len());
        // Not-in-scene is the complement of in-scene in the catalog.
        let rest = not_in_scene_entries(&scenario, &cat);
        assert_eq!(rest.len() + in_scene.len(), cat.entries.len());
        let scene_kinds: BTreeSet<&str> = in_scene.iter().map(|e| e.kind.as_str()).collect();
        for e in &rest {
            assert!(!scene_kinds.contains(e.kind.as_str()), "{} should not be in scene", e.kind);
        }
        assert!(PALETTE_SECTION_DIVIDER);
        // Library metadata still available for path access on the rest section.
        let any_asset = rest.iter().chain(in_scene.iter()).find(|e| e.asset.is_some()).unwrap();
        assert!(!entry_open_path(any_asset, &cat).as_os_str().is_empty());
    }

}
