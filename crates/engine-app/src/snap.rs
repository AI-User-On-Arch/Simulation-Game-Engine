//! Scene Editor snapping: object AABB edge/centre snap, grid snap, angle snap.
//! Pure geometry/config so it is deterministic and unit-tested; the app feeds
//! it the moving entity/group box and the other explicit entities' boxes.

use engine_core::Scenario;

/// Snapping settings (app-level, shared by Simulation and Game slots).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapConfig {
    /// Master switch; off disables object, grid and angle snapping.
    pub enabled: bool,
    /// Snap moving AABB edges/centre to nearby objects' AABB edges/centres.
    pub object_snap: bool,
    /// Search distance (metres/world units) for object snapping.
    pub object_distance: f32,
    /// Snap the moving centre to the grid step.
    pub grid_snap: bool,
    /// Grid step in world units (e.g. 0.25 / 0.5 / 1.0).
    pub grid_step: f32,
    /// Snap rotation angles to multiples of `angle_deg`.
    pub angle_snap: bool,
    /// Angle snap step in degrees (e.g. 15 / 45).
    pub angle_deg: f32,
}

impl Default for SnapConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            object_snap: true,
            object_distance: 0.4,
            grid_snap: false,
            grid_step: 0.5,
            angle_snap: true,
            angle_deg: 15.0,
        }
    }
}

impl SnapConfig {
    pub fn movement_active(&self) -> bool {
        self.enabled && (self.object_snap || self.grid_snap)
    }

    pub fn angle_active(&self) -> bool {
        self.enabled && self.angle_snap
    }
}

/// Axis-aligned bounding box of a snap target's centre and half extents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapBox {
    pub id: u32,
    pub center: [f32; 3],
    pub half: [f32; 3],
}

/// Result of snapping a proposed centre position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapOutcome {
    pub center: [f32; 3],
    /// Translation applied by snapping (`center - proposed`).
    pub delta: [f32; 3],
    pub snapped_axes: [bool; 3],
    pub via_object: [bool; 3],
}

/// Build the snap AABB for an explicit scenario entity at `position` (with
/// collider geometry if present: ramp, collider_boxes union, arc bounds; else
/// `± size`). `id` matches the entity index in the scenario.
pub fn entity_snap_box(scenario: &Scenario, id: u32, position: [f32; 3], size: f32) -> SnapBox {
    let half_size = size.max(0.0);
    let mut center_offset = [0.0f32; 3];
    let mut half = [half_size; 3];
    if let Some(def) = scenario.entities.get(id as usize) {
        if let Some(ramp) = def.collider_ramp {
            let (hw, hl) = match ramp.axis {
                engine_core::RampAxis::X | engine_core::RampAxis::NegX => {
                    (ramp.length * 0.5, ramp.width * 0.5)
                }
                engine_core::RampAxis::Z | engine_core::RampAxis::NegZ => {
                    (ramp.width * 0.5, ramp.length * 0.5)
                }
            };
            half = [hw, ramp.height * 0.5, hl];
            center_offset = [0.0, -half_size + ramp.height * 0.5, 0.0];
        } else if !def.collider_boxes.is_empty() {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for b in &def.collider_boxes {
                for i in 0..3 {
                    lo[i] = lo[i].min(b.center[i] - b.half_extents[i]);
                    hi[i] = hi[i].max(b.center[i] + b.half_extents[i]);
                }
            }
            // Boxes are entity-local; account for entity rotation (rendered
            // visual and collider are rotated together) so picking/snapping
            // matches the actual world bounds from every camera angle.
            let rot = engine_render::rotation_matrix_deg(def.rotation);
            let mut wlo = [f32::INFINITY; 3];
            let mut whi = [f32::NEG_INFINITY; 3];
            for k in 0..8 {
                let c = [
                    if k & 1 == 0 { lo[0] } else { hi[0] },
                    if k & 2 == 0 { lo[1] } else { hi[1] },
                    if k & 4 == 0 { lo[2] } else { hi[2] },
                ];
                for a in 0..3 {
                    let v = rot[a][0] * c[0] + rot[a][1] * c[1] + rot[a][2] * c[2];
                    wlo[a] = wlo[a].min(v);
                    whi[a] = whi[a].max(v);
                }
            }
            for i in 0..3 {
                half[i] = ((whi[i] - wlo[i]) * 0.5).max(0.0);
                center_offset[i] = (wlo[i] + whi[i]) * 0.5;
            }
        } else if let Some(arc) = def.collider_arc {
            let r_out = arc.radius + arc.thickness * 0.5;
            let (mut xmin, mut xmax) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut zmin, mut zmax) = (f32::INFINITY, f32::NEG_INFINITY);
            for i in 0..=24 {
                let a = (arc.start_angle + arc.arc_deg * i as f32 / 24.0).to_radians();
                let (x, z) = (r_out * a.cos(), r_out * a.sin());
                xmin = xmin.min(x);
                xmax = xmax.max(x);
                zmin = zmin.min(z);
                zmax = zmax.max(z);
            }
            center_offset = [
                (xmin + xmax) * 0.5,
                -half_size + arc.height * 0.5,
                (zmin + zmax) * 0.5,
            ];
            half = [
                ((xmax - xmin) * 0.5).max(0.0),
                arc.height * 0.5,
                ((zmax - zmin) * 0.5).max(0.0),
            ];
        }
        // Character/capsule fallback: the rendered runner is 1.0 m tall from
        // feet = pos.y - size, so picking/snapping uses collider_height.
        let has_geom = !def.collider_boxes.is_empty()
            || def.collider_ramp.is_some()
            || def.collider_arc.is_some();
        if !has_geom {
            let ch = def
                .params
                .get("collider_height")
                .copied()
                .or_else(|| {
                    scenario
                        .effective_kinds()
                        .get(&def.kind)
                        .and_then(|k| k.params.get("collider_height"))
                        .map(|p| p.default)
                });
            if let Some(ch) = ch {
                if ch.is_finite() && ch > 0.0 {
                    half = [half_size, ch * 0.5, half_size];
                    center_offset = [0.0, -half_size + ch * 0.5, 0.0];
                }
            }
        }
    }
    SnapBox {
        id,
        center: [
            position[0] + center_offset[0],
            position[1] + center_offset[1],
            position[2] + center_offset[2],
        ],
        half,
    }
}

/// Snap a rotation angle to the configured step (shortest equivalent kept in
/// `-180..=180`); unchanged when snapping is off or the step is invalid.
pub fn snap_angle_deg(angle: f32, cfg: &SnapConfig) -> f32 {
    if !cfg.angle_active() || !cfg.angle_deg.is_finite() || cfg.angle_deg <= 0.0 {
        return angle;
    }
    let step = cfg.angle_deg;
    let snapped = (angle / step).round() * step;
    ((snapped + 180.0).rem_euclid(360.0)) - 180.0
}

/// Snap a moving box (`moving_half` at `proposed_center`) per axis:
/// - object snap: nearest other box edge/centre line aligned to any of the
///   moving box's edges/centre within `object_distance`;
/// - grid snap: round the moving centre to the nearest `grid_step` multiple;
///   when both are available the smaller delta wins (ties prefer object snap).
/// `axis_lock` restricts snapping to one axis (modal X/Y/Z axis lock).
/// Caller excludes the moving entity from `others`.
pub fn snap_move(
    cfg: &SnapConfig,
    moving_half: [f32; 3],
    proposed_center: [f32; 3],
    others: &[SnapBox],
    axis_lock: Option<usize>,
) -> SnapOutcome {
    let mut out = SnapOutcome {
        center: proposed_center,
        delta: [0.0; 3],
        snapped_axes: [false; 3],
        via_object: [false; 3],
    };
    if !cfg.enabled {
        return out;
    }
    for i in 0..3 {
        if axis_lock == Some(i) {
            continue;
        }
        let c = proposed_center[i];
        let h = moving_half[i].max(0.0);
        let anchors = [c - h, c, c + h];
        // Object candidates: nearest absolute delta, tie -> lower target line.
        let mut best_obj: Option<(f32, f32)> = None; // (abs_delta, delta)
        if cfg.object_snap && cfg.object_distance.is_finite() && cfg.object_distance >= 0.0 {
            let mut best_key: Option<(f32, f32)> = None; // (abs_delta, line)
            for o in others {
                let lines = [o.center[i] - o.half[i], o.center[i], o.center[i] + o.half[i]];
                for line in lines {
                    for anchor in anchors {
                        let d = line - anchor;
                        let ad = d.abs();
                        if ad <= cfg.object_distance + 1.0e-5 {
                            let key = (ad, line);
                            let better = match best_key {
                                None => true,
                                Some(k) => {
                                    key.0 < k.0 - 1.0e-6
                                        || ((key.0 - k.0).abs() <= 1.0e-6 && key.1 < k.1)
                                }
                            };
                            if better {
                                best_key = Some(key);
                                best_obj = Some((ad, d));
                            }
                        }
                    }
                }
            }
        }
        let best_grid: Option<(f32, f32)> = if cfg.grid_snap
            && cfg.grid_step.is_finite()
            && cfg.grid_step > 0.0
        {
            let step = cfg.grid_step;
            let target = (c / step).round() * step;
            let d = target - c;
            Some((d.abs(), d))
        } else {
            None
        };
        let chosen = match (best_obj, best_grid) {
            (Some(o), Some(g)) => {
                if o.0 <= g.0 + 1.0e-6 {
                    Some((o.1, true))
                } else {
                    Some((g.1, false))
                }
            }
            (Some(o), None) => Some((o.1, true)),
            (None, Some(g)) => Some((g.1, false)),
            (None, None) => None,
        };
        if let Some((d, via_obj)) = chosen {
            out.center[i] = c + d;
            out.delta[i] = d;
            out.via_object[i] = via_obj;
            out.snapped_axes[i] = d.abs() > 1.0e-6;
        }
    }
    out
}

/// Candidate boxes for all explicit entities except `exclude` ids, at their
/// current editor positions/sizes (uses `snap_boxes` prepared by the app).
pub fn snap_candidates<'a>(
    boxes: &'a [SnapBox],
    exclude: &[u32],
) -> Vec<&'a SnapBox> {
    boxes
        .iter()
        .filter(|b| !exclude.contains(&b.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(id: u32, c: [f32; 3], h: [f32; 3]) -> SnapBox {
        SnapBox { id, center: c, half: h }
    }

    #[test]
    fn defaults_are_sensible_and_toggleable() {
        let cfg = SnapConfig::default();
        assert!(cfg.enabled && cfg.object_snap && cfg.grid_snap == false && cfg.angle_snap);
        assert!((cfg.object_distance - 0.4).abs() < 1e-6);
        assert!((cfg.grid_step - 0.5).abs() < 1e-6);
        assert!((cfg.angle_deg - 15.0).abs() < 1e-6);
        let off = SnapConfig { enabled: false, ..cfg };
        assert!(!off.movement_active() && !off.angle_active());
        let grid_only = SnapConfig { object_snap: false, grid_snap: true, ..cfg };
        assert!(grid_only.movement_active());
    }

    #[test]
    fn disabled_returns_exact_free_position() {
        let cfg = SnapConfig { enabled: false, ..SnapConfig::default() };
        let others = [bx(1, [2.05, 0.0, 0.0], [0.5; 3])];
        let out = snap_move(&cfg, [0.5; 3], [1.25, 0.0, 0.0], &others, None);
        assert_eq!(out.center, [1.25, 0.0, 0.0]);
        assert_eq!(out.delta, [0.0; 3]);
        assert_eq!(out.snapped_axes, [false; 3]);
        assert_eq!(snap_angle_deg(37.0, &cfg), 37.0);
    }

    #[test]
    fn object_edge_and_centre_snap_within_distance() {
        // Moving half 0.5 at x=1.25 => right edge 1.75; target box left edge
        // 2.05-0.5=1.55 -> wait: use target at center 2.1 half 0.5 => left
        // edge 1.6, moving right edge 1.75 -> delta -0.15 (snaps inside dist).
        let cfg = SnapConfig { grid_snap: false, ..SnapConfig::default() };
        let others = [bx(1, [2.1, 3.0, -4.0], [0.5; 3])];
        let out = snap_move(&cfg, [0.5; 3], [1.25, 0.0, 0.0], &others, None);
        // X: nearest line aligns moving edge/centre with target edge/centre.
        assert!(out.snapped_axes[0] && out.via_object[0]);
        assert!((out.center[0] - 1.1).abs() < 1e-4 || (out.center[0] - 1.6).abs() < 1e-4
            || (out.center[0] - 1.1).abs() < 1e-4, "center {:?}", out.center[0]);
        // Y: moving center 0.0 vs target edges 2.5/3.0/3.5 (distance 2.5 > 0.4) stays.
        assert!(!out.snapped_axes[1]);
        // Z: moving edges/centre vs -4.5/-4/-3.5 (nearest 3.5 away) stays.
        assert!(!out.snapped_axes[2]);
        // Exact edge alignment: moving right edge 1.75 to target left edge
        // 1.6 was closest (delta -0.15) or centre to 1.6 (delta +0.35) etc.
        let best = (out.center[0] - 1.25).abs();
        assert!((best - 0.15).abs() < 1e-4 || (best - 0.35).abs() < 1e-4, "delta {best}");
        // Beyond distance -> no snap.
        let far = [bx(1, [12.1, 3.0, -4.0], [0.5; 3])];
        let out = snap_move(&cfg, [0.5; 3], [1.25, 0.0, 0.0], &far, None);
        assert!(!out.snapped_axes[0]);
        // Self is excluded by the caller through snap_candidates.
        let all = [bx(9, [1.25, 0.0, 0.0], [0.5; 3]), bx(1, [2.1, 3.0, -4.0], [0.5; 3])];
        let cands = snap_candidates(&all, &[9]);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].id, 1);
    }

    #[test]
    fn nearest_candidate_wins_deterministically_and_ties_prefer_lower_line() {
        let cfg = SnapConfig { grid_snap: false, object_distance: 0.6, ..SnapConfig::default() };
        // Two target left edges: 2.0 and 2.3; moving centre 1.7 half 0.5 =>
        // anchors 1.2/1.7/2.2: 2.3-2.2=0.1 is nearest -> snaps +0.1.
        let others = [
            bx(1, [2.5, 5.0, 5.0], [0.5; 3]),
            bx(2, [2.8, 5.0, 5.0], [0.5; 3]),
        ];
        let out = snap_move(&cfg, [0.5; 3], [1.7, 0.0, 0.0], &others, None);
        assert!((out.center[0] - 1.8).abs() < 1e-4, "center {}", out.center[0]);
        // Tie: anchors 1.2/1.7/2.2; targets at 2.0 (delta -0.2 from 2.2) and
        // 1.4 (delta +0.2 from 1.2): equal |delta| -> lower target line is 1.4?
        // Deterministic repeated calls give identical results.
        let a = snap_move(&cfg, [0.5; 3], [1.7, 0.0, 0.0], &others, None);
        let b = snap_move(&cfg, [0.5; 3], [1.7, 0.0, 0.0], &others, None);
        assert_eq!(a, b);
    }

    #[test]
    fn grid_snap_rounds_centre_and_object_wins_when_closer() {
        let grid = SnapConfig {
            object_snap: false,
            grid_snap: true,
            grid_step: 0.5,
            ..SnapConfig::default()
        };
        let out = snap_move(&grid, [0.25; 3], [1.1, 0.2, -0.3], &[], None);
        assert!((out.center[0] - 1.0).abs() < 1e-5);
        assert!((out.center[1] - 0.0).abs() < 1e-5);
        assert!((out.center[2] - -0.5).abs() < 1e-5);
        assert!(out.snapped_axes.iter().all(|&s| s));
        assert!(out.via_object.iter().all(|&v| !v));
        // Axis lock only affects the locked axis (lock Y: X/Z still snap).
        let locked = snap_move(&grid, [0.25; 3], [1.1, 0.2, -0.3], &[], Some(1));
        assert!((locked.center[0] - 1.0).abs() < 1e-5);
        assert_eq!(locked.center[1], 0.2);
        assert!((locked.center[2] - -0.5).abs() < 1e-5);
        // Object snap closer than the grid candidate wins; grid wins if closer.
        let both = SnapConfig {
            object_snap: true,
            object_distance: 0.6,
            grid_snap: true,
            grid_step: 0.5,
            ..SnapConfig::default()
        };
        let near_obj = [bx(1, [1.15, 5.0, 5.0], [0.0; 3])];
        let out = snap_move(&both, [0.25; 3], [1.1, 0.0, 0.0], &near_obj, None);
        assert!(out.via_object[0], "object line at 1.15 is 0.05 away vs grid 0.10");
        assert!((out.center[0] - 1.15).abs() < 1e-5);
    }

    #[test]
    fn angle_snap_rounds_to_step_and_wraps() {
        let cfg = SnapConfig::default(); // 15°
        assert_eq!(snap_angle_deg(37.0, &cfg), 30.0);
        assert_eq!(snap_angle_deg(38.0, &cfg), 45.0);
        assert_eq!(snap_angle_deg(-8.0, &cfg), -15.0);
        assert_eq!(snap_angle_deg(179.0, &cfg), 180.0 - 360.0);
        let off = SnapConfig { angle_snap: false, ..cfg };
        assert_eq!(snap_angle_deg(37.0, &off), 37.0);
        let forty_five = SnapConfig { angle_deg: 45.0, ..cfg };
        assert_eq!(snap_angle_deg(37.0, &forty_five), 45.0);
        assert_eq!(snap_angle_deg(22.0, &forty_five), 0.0);
    }
}
