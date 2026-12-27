//! Stair animation detection: find static stairs entities in a scenario and
//! test whether the moving player is on their footprint, ascending (+Z local,
//! rotated by the entity yaw) or descending.
//!
//! Footprint: the stairs asset bounds are 1.2 wide (X) x 1.8 deep (Z) with the
//! high end toward local +Z. When the entity has `collider_boxes` (both demo
//! scenarios do) the walkable footprint is the union of those boxes relative
//! to the entity position; otherwise the asset bounds are scaled by the
//! entity's `size` parameter (base-aligned render mapping, `size = 0.6`
//! default => 1.2 x 1.8 world units).

use engine_core::{EntityDef, Scenario};
use engine_render::assets::StairsDir;

/// Stairs asset bounds at the default `size = 0.6` (half extents X/Z).
pub const STAIRS_ASSET_HALF: [f32; 2] = [0.6, 0.9];
/// Default stairs entity size parameter matching the asset bounds.
pub const STAIRS_ASSET_SIZE: f32 = 0.6;
/// Minimum velocity along the stair ascent axis to count as climbing.
pub const STAIR_MOVE_EPS: f32 = 0.15;
/// Footprint margin matching the physics support tolerance (`is_supported`
/// allows a 0.05 horizontal overhang): a player on the outer edge of a step is
/// still supported and must still count as on the stairs.
pub const STAIR_FOOTPRINT_MARGIN: f32 = 0.06;

/// World-XZ footprint of one placed stairs entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StairFootprint {
    /// World XZ center of the footprint (rotated local collider/bounds center).
    pub center: [f32; 2],
    /// Half extents in the stair's local X/Z frame (before rotation).
    pub half: [f32; 2],
    /// Entity yaw in degrees (`rotation[1]`); local +Z is the ascent direction.
    pub yaw_deg: f32,
    /// World Y of the stair base / top (for debug/tests).
    pub base_y: f32,
    pub top_y: f32,
}

/// True for static entities using the `stairs` asset (or kind named `stairs`).
pub fn is_stairs_entity(scenario: &Scenario, def: &EntityDef) -> bool {
    if def.kind == "stairs" {
        return true;
    }
    scenario
        .kinds
        .get(&def.kind)
        .and_then(|k| k.asset.as_deref())
        .is_some_and(|a| a == "stairs")
}

/// Footprint of one stairs entity from its position, rotation and collider
/// boxes (union) or asset bounds scaled by the entity's `size` parameter.
pub fn stair_footprint(def: &EntityDef) -> StairFootprint {
    let yaw = def.rotation[1];
    let (lcx, lcz, hx, hz, lo_y, hi_y) = if !def.collider_boxes.is_empty() {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for b in &def.collider_boxes {
            for i in 0..3 {
                lo[i] = lo[i].min(b.center[i] - b.half_extents[i]);
                hi[i] = hi[i].max(b.center[i] + b.half_extents[i]);
            }
        }
        (
            (lo[0] + hi[0]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
            (hi[0] - lo[0]) * 0.5,
            (hi[2] - lo[2]) * 0.5,
            lo[1],
            hi[1],
        )
    } else {
        let size = def
            .params
            .get("size")
            .copied()
            .unwrap_or(STAIRS_ASSET_SIZE)
            .max(0.01);
        let k = size / STAIRS_ASSET_SIZE;
        (0.0, 0.0, STAIRS_ASSET_HALF[0] * k, STAIRS_ASSET_HALF[1] * k, 0.0, 1.2 * k)
    };
    // Rotate the local center into world XZ (yaw about Y: +Z is the ascent).
    let (s, c) = yaw.to_radians().sin_cos();
    let center = [
        def.position[0] + c * lcx + s * lcz,
        def.position[2] - s * lcx + c * lcz,
    ];
    StairFootprint {
        center,
        half: [hx, hz],
        yaw_deg: yaw,
        base_y: def.position[1] + lo_y,
        top_y: def.position[1] + hi_y,
    }
}

/// All stairs footprints in the scenario (explicit entities).
pub fn scenario_stair_footprints(scenario: &Scenario) -> Vec<StairFootprint> {
    scenario
        .entities
        .iter()
        .filter(|def| is_stairs_entity(scenario, def))
        .map(stair_footprint)
        .collect()
}

/// World-XZ ascent unit vector (local +Z rotated by the entity yaw).
pub fn ascent_dir(fp: &StairFootprint) -> [f32; 2] {
    let (s, c) = fp.yaw_deg.to_radians().sin_cos();
    [s, c]
}

/// True when world XZ `(x, z)` is inside the rotated footprint rectangle.
pub fn footprint_contains(fp: &StairFootprint, x: f32, z: f32) -> bool {
    let (s, c) = fp.yaw_deg.to_radians().sin_cos();
    let dx = x - fp.center[0];
    let dz = z - fp.center[1];
    // Inverse yaw rotation into the stair's local frame.
    let lx = c * dx - s * dz;
    let lz = s * dx + c * dz;
    lx.abs() <= fp.half[0] + STAIR_FOOTPRINT_MARGIN
        && lz.abs() <= fp.half[1] + STAIR_FOOTPRINT_MARGIN
}

/// Stair motion for a grounded character at world `(x, z)` with XZ velocity:
/// inside a footprint, dot(velocity, ascent) > eps => Up, < -eps => Down;
/// standing/sideways or outside any footprint => None (Idle/Run).
pub fn stair_motion_at(
    footprints: &[StairFootprint],
    x: f32,
    z: f32,
    velocity_xz: [f32; 2],
) -> Option<StairsDir> {
    for fp in footprints {
        if !footprint_contains(fp, x, z) {
            continue;
        }
        let dir = ascent_dir(fp);
        let dot = velocity_xz[0] * dir[0] + velocity_xz[1] * dir[1];
        if dot > STAIR_MOVE_EPS {
            return Some(StairsDir::Up);
        }
        if dot < -STAIR_MOVE_EPS {
            return Some(StairsDir::Down);
        }
        // Inside the footprint but standing / moving sideways: Idle/Run.
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::Scenario;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn stairs_def(pos: [f32; 3], yaw: f32) -> EntityDef {
        EntityDef {
            kind: "stairs".into(),
            position: pos,
            velocity: None,
            rotation: [0.0, yaw, 0.0],
            params: Default::default(),
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        }
    }

    #[test]
    fn stairs_footprint_contains_and_ascent_axis() {
        let fp = stair_footprint(&stairs_def([0.0, -7.4, 2.6], 0.0));
        assert_eq!(fp.center, [0.0, 2.6]);
        assert_eq!(fp.half, [0.6, 0.9]);
        assert!(footprint_contains(&fp, 0.0, 2.6));
        assert!(footprint_contains(&fp, 0.59, 3.49));
        // Outer support-tolerance strip (margin 0.06) still counts as stairs.
        assert!(footprint_contains(&fp, 0.64, 2.6));
        assert!(!footprint_contains(&fp, 0.67, 2.6));
        assert!(footprint_contains(&fp, 0.0, 1.66));
        assert!(!footprint_contains(&fp, 0.0, 1.63));
        assert!(!footprint_contains(&fp, 0.0, 3.57));
        assert_eq!(ascent_dir(&fp), [0.0, 1.0]);
        // Ascending (+Z) / descending (-Z) / sideways / standing.
        let fpv = [fp];
        assert_eq!(stair_motion_at(&fpv, 0.0, 2.6, [0.0, 1.5]), Some(StairsDir::Up));
        assert_eq!(stair_motion_at(&fpv, 0.0, 2.6, [0.0, -1.5]), Some(StairsDir::Down));
        assert_eq!(stair_motion_at(&fpv, 0.0, 2.6, [1.5, 0.0]), None);
        assert_eq!(stair_motion_at(&fpv, 0.0, 2.6, [0.0, 0.0]), None);
        assert_eq!(stair_motion_at(&fpv, 0.0, 5.0, [0.0, 1.5]), None);

        // Rotated 90 deg: ascent points +X, footprint rotates with the yaw.
        let fp90 = stair_footprint(&stairs_def([1.0, -7.4, 0.0], 90.0));
        let a = ascent_dir(&fp90);
        assert!((a[0] - 1.0).abs() < 1e-5 && a[1].abs() < 1e-5, "ascent {a:?}");
        assert!(footprint_contains(&fp90, 1.85, 0.0));
        assert!(!footprint_contains(&fp90, 1.0, 0.75));
        assert!(footprint_contains(&fp90, 1.0, 0.64));
        assert!(!footprint_contains(&fp90, 1.0, 0.67));
        let fp90v = [fp90];
        assert_eq!(stair_motion_at(&fp90v, 1.0, 0.0, [1.2, 0.0]), Some(StairsDir::Up));
        assert_eq!(stair_motion_at(&fp90v, 1.0, 0.0, [-1.2, 0.0]), Some(StairsDir::Down));
        assert_eq!(stair_motion_at(&fp90v, 1.0, 0.0, [0.0, 1.2]), None);
    }

    #[test]
    fn scenario_stairs_entities_found_for_demo_scenarios() {
        for rel in ["scenarios/stairs_test.toml", "scenarios/game_demo.toml"] {
            let sc = Scenario::load(root().join(rel)).unwrap();
            let fps = scenario_stair_footprints(&sc);
            assert_eq!(fps.len(), 1, "{rel}: exactly the stairs entity");
            let fp = fps[0];
            // Footprint is centered on the placed stairs entity (layout-agnostic).
            let stairs_def = sc
                .entities
                .iter()
                .find(|d| is_stairs_entity(&sc, d))
                .expect("stairs entity");
            assert_eq!(fp.center, [stairs_def.position[0], stairs_def.position[2]]);
            assert_eq!(fp.half, [0.6, 0.9]);
            assert_eq!(fp.yaw_deg, 0.0);
            // Walking +Z inside -> Up; walking back -> Down.
            let inside = fp.center;
            assert_eq!(stair_motion_at(&fps, inside[0], inside[1], [0.0, 1.4]), Some(StairsDir::Up));
            assert_eq!(stair_motion_at(&fps, inside[0], inside[1], [0.0, -1.4]), Some(StairsDir::Down));
            // Ramp / free ground elsewhere is never a stair.
            let ramp = sc
                .entities
                .iter()
                .find(|e| sc.kinds.get(&e.kind).and_then(|k| k.asset.as_deref()) == Some("ramp_wedge"));
            if let Some(r) = ramp {
                let p = [r.position[0] + 1.5, r.position[2] + 1.5];
                assert!(!is_stairs_entity(&sc, r));
                assert_eq!(stair_motion_at(&fps, p[0], p[1], [0.0, 1.4]), None);
            }
        }
    }

    #[test]
    fn non_stairs_kind_is_ignored() {
        let mut sc = Scenario::default();
        sc.entities.push(EntityDef {
            kind: "box_big".into(),
            position: [0.0, 0.0, 0.0],
            velocity: None,
            rotation: [0.0; 3],
            params: Default::default(),
            name: None,
            tags: Vec::new(),
            collider_boxes: Vec::new(),
            collider_ramp: None,
            collider_arc: None,
            conveyor: None,
            trigger_door: None,
            door: None,
            elevator: None,
        });
        assert!(!is_stairs_entity(&sc, &sc.entities[0]));
        assert!(scenario_stair_footprints(&sc).is_empty());
        assert_eq!(stair_motion_at(&[], 0.0, 0.0, [0.0, 2.0]), None);
    }
}
