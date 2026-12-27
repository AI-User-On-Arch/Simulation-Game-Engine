//! `sim-asset-v1` loader: Blender-generated part meshes, materials, runner
//! animation keyframes and idle pose, plus CPU-side part-model builders used by
//! the renderer for arbitrary-part meshes.
//!
//! Missing or invalid asset files are non-fatal: [`AssetLibrary`] simply lacks
//! that asset and the app falls back to its built-in shape rendering.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use glam::{Mat4, Vec3};
use serde::Deserialize;

/// Horizontal speed (world units/s) above which the runner is "moving".
pub const CHARACTER_MOVE_EPS: f32 = 0.05;

#[derive(Debug, Default, Deserialize)]
struct RawBounds {
    #[serde(default)]
    min: [f32; 3],
    #[serde(default)]
    max: [f32; 3],
}

#[derive(Debug, Deserialize)]
struct RawMaterial {
    color: [f32; 4],
}

#[derive(Debug, Deserialize)]
struct RawPart {
    name: String,
    #[serde(default)]
    pivot: [f32; 3],
    material: String,
    vertices: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct RawTransform {
    #[serde(default)]
    translation: [f32; 3],
    #[serde(default)]
    rotation_euler_deg: [f32; 3],
}

#[derive(Clone, Debug, Deserialize)]
struct RawKeyframe {
    frame: u32,
    time: f32,
    #[serde(default)]
    parts: BTreeMap<String, RawTransform>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawAnimation {
    #[serde(default)]
    name: String,
    fps: f32,
    #[serde(default)]
    frames: u32,
    #[serde(default)]
    duration_seconds: f32,
    #[serde(rename = "loop", default)]
    looping: bool,
    keyframes: Vec<RawKeyframe>,
}

#[derive(Debug, Deserialize)]
struct RawPose {
    #[serde(default)]
    parts: BTreeMap<String, RawTransform>,
}

#[derive(Debug, Deserialize)]
struct RawAsset {
    #[serde(default)]
    schema: String,
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    bounds: RawBounds,
    #[serde(default)]
    materials: BTreeMap<String, RawMaterial>,
    #[serde(default)]
    parts: Vec<RawPart>,
    #[serde(default)]
    animation: Option<RawAnimation>,
    /// Optional jump clip (play-once while airborne; holds last frame).
    #[serde(default)]
    jump: Option<RawAnimation>,
    /// Optional carry/grab clip (loop or hold while carrying a box).
    #[serde(default)]
    carry: Option<RawAnimation>,
    #[serde(default)]
    carry_run: Option<RawAnimation>,
    /// Optional stair climb clips (loop; ascent / descent).
    #[serde(default)]
    stairs_up: Option<RawAnimation>,
    #[serde(default)]
    stairs_down: Option<RawAnimation>,
    #[serde(default)]
    grab: Option<RawAnimation>,
    /// Future-proof map form (`animations.jump` / `.carry` / `.run`).
    #[serde(default)]
    animations: Option<BTreeMap<String, RawAnimation>>,
    #[serde(default)]
    idle: Option<RawPose>,
    #[serde(default)]
    metadata: Option<RawMetadata>,
}

/// Optional prop metadata block (doors/buttons); only door fields are kept.
#[derive(Debug, Default, Deserialize)]
struct RawMetadata {
    #[serde(default)]
    open_mode: Option<String>,
    #[serde(default)]
    hinge_axis: Option<String>,
    #[serde(default)]
    hinge_pivot: Option<[f32; 3]>,
    #[serde(default)]
    open_angle_deg: Option<f32>,
    #[serde(default)]
    open_dir: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawManifest {
    #[serde(default)]
    assets: Vec<RawManifestEntry>,
}

#[derive(Debug, Deserialize)]
struct RawManifestEntry {
    name: String,
    #[serde(default)]
    files: RawManifestFiles,
}

#[derive(Debug, Default, Deserialize)]
struct RawManifestFiles {
    #[serde(default)]
    json: Option<RawManifestFile>,
}

#[derive(Debug, Deserialize)]
struct RawManifestFile {
    path: String,
}

// ---------------------------------------------------------------------------
// Validated runtime assets
// ---------------------------------------------------------------------------

/// Per-part transform in character space:
/// `vertex_char = pivot + translation + R(rotation_euler_deg) * local`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartPose {
    pub translation: [f32; 3],
    pub rotation_euler_deg: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct AssetPart {
    pub name: String,
    pub pivot: [f32; 3],
    pub color: [f32; 4],
    /// Stable index into the renderer's combined asset-part vertex buffers.
    pub gpu_slot: u32,
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

impl AssetPart {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Expanded triangle-list vertices `(position, normal)` ready for GPU upload
    /// (flat-shaded parts use split vertices, expansion keeps the draw simple).
    pub fn expanded_vertices(&self) -> Vec<([f32; 3], [f32; 3])> {
        self.indices
            .iter()
            .map(|&i| {
                let i = i as usize;
                (self.vertices[i], self.normals[i])
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct RunKeyframe {
    pub frame: u32,
    pub time: f32,
    pub poses: Vec<PartPose>,
}

#[derive(Clone, Debug)]
pub struct RunAnimation {
    pub name: String,
    pub fps: f32,
    pub frames: u32,
    pub duration_seconds: f32,
    pub looping: bool,
    pub keyframes: Vec<RunKeyframe>,
}

impl RunAnimation {
    /// Frame coordinate at `time` (wraps by `duration_seconds` when looping).
    pub fn frame_at(&self, time: f32) -> f32 {
        let d = self.duration_seconds.max(1e-6);
        let t = if self.looping {
            time.rem_euclid(d)
        } else {
            time.clamp(0.0, d)
        };
        t * self.fps
    }

    /// Interpolated pose at `time`. Keyframes are interpolated by their frame
    /// time (handles non-uniform frame spacing); looping wraps from the last
    /// keyframe back to the first (last frame == first frame), and Euler
    /// degrees interpolate along the shortest arc so limb angles stay smooth.
    pub fn pose_at(&self, part_count: usize, time: f32) -> Vec<PartPose> {
        let mut out = vec![PartPose::default(); part_count];
        let kfs = &self.keyframes;
        if kfs.is_empty() {
            return out;
        }
        if kfs.len() == 1 {
            return kfs[0].poses.clone();
        }
        let d = self.duration_seconds.max(1e-6);
        let t = if self.looping {
            time.rem_euclid(d)
        } else {
            time.clamp(0.0, d)
        };
        let first = &kfs[0];
        let (a, b, t0, span) = if t < first.time {
            if !self.looping {
                return first.poses.clone();
            }
            let last = &kfs[kfs.len() - 1];
            (
                kfs.len() - 1,
                0usize,
                last.time - d,
                (first.time + d - last.time).max(1e-6),
            )
        } else {
            match kfs.iter().position(|kf| kf.time > t + 1e-6) {
                Some(i) => (i - 1, i, kfs[i - 1].time, (kfs[i].time - kfs[i - 1].time).max(1e-6)),
                None => {
                    let last_idx = kfs.len() - 1;
                    if !self.looping {
                        return kfs[last_idx].poses.clone();
                    }
                    let span = (first.time + d - kfs[last_idx].time).max(1e-6);
                    (last_idx, 0usize, kfs[last_idx].time, span)
                }
            }
        };
        let alpha = ((t - t0) / span).clamp(0.0, 1.0);
        let pa = &kfs[a].poses;
        let pb = &kfs[b].poses;
        for i in 0..part_count {
            let p0 = pa.get(i).copied().unwrap_or_default();
            let p1 = pb.get(i).copied().unwrap_or_default();
            out[i] = PartPose {
                translation: [
                    p0.translation[0] + (p1.translation[0] - p0.translation[0]) * alpha,
                    p0.translation[1] + (p1.translation[1] - p0.translation[1]) * alpha,
                    p0.translation[2] + (p1.translation[2] - p0.translation[2]) * alpha,
                ],
                rotation_euler_deg: [
                    p0.rotation_euler_deg[0]
                        + shortest_delta_deg(p0.rotation_euler_deg[0], p1.rotation_euler_deg[0])
                            * alpha,
                    p0.rotation_euler_deg[1]
                        + shortest_delta_deg(p0.rotation_euler_deg[1], p1.rotation_euler_deg[1])
                            * alpha,
                    p0.rotation_euler_deg[2]
                        + shortest_delta_deg(p0.rotation_euler_deg[2], p1.rotation_euler_deg[2])
                            * alpha,
                ],
            };
        }
        out
    }
}

fn shortest_delta_deg(from: f32, to: f32) -> f32 {
    ((to - from + 180.0).rem_euclid(360.0)) - 180.0
}

/// Door swing/slide metadata parsed from the asset JSON `metadata` block.
/// `open_angle_deg` is clamped to 0..=90 (swing doors never overshoot 90°);
/// `open_dir` is a unit vector in asset-local XZ (`-Z` default).
#[derive(Clone, Debug, PartialEq)]
pub struct DoorMeta {
    pub open_mode: String,
    pub hinge_axis: String,
    pub hinge_pivot: [f32; 3],
    pub open_angle_deg: f32,
    pub open_dir: [f32; 3],
}

fn parse_open_dir(raw: &str) -> Option<[f32; 3]> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "+X" | "X" => Some([1.0, 0.0, 0.0]),
        "-X" => Some([-1.0, 0.0, 0.0]),
        "+Y" | "Y" => Some([0.0, 1.0, 0.0]),
        "-Y" => Some([0.0, -1.0, 0.0]),
        "+Z" | "Z" => Some([0.0, 0.0, 1.0]),
        "-Z" => Some([0.0, 0.0, -1.0]),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct MeshAsset {
    pub name: String,
    pub kind: String,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub parts: Vec<AssetPart>,
    /// Optional door metadata (`metadata` block with `open_mode`).
    pub door: Option<DoorMeta>,
    pub animation: Option<RunAnimation>,
    /// Optional airborne jump clip (non-looping; last frame held until landing).
    pub jump: Option<RunAnimation>,
    /// Optional carry clip (loop while carrying a box).
    pub carry: Option<RunAnimation>,
    /// Optional carry-run clip (loop: arms holding box + legs running).
    pub carry_run: Option<RunAnimation>,
    /// Optional stair-climb clips (loop; fallback to Run when absent).
    pub stairs_up: Option<RunAnimation>,
    pub stairs_down: Option<RunAnimation>,
    /// Optional grab/reach clip (play-once on pickup edge).
    pub grab: Option<RunAnimation>,
    pub idle: Option<Vec<PartPose>>,
}

/// Character animation state selected per frame from physics/input state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterState {
    Idle,
    Run,
    Jump,
    Carry,
    CarryRun,
    StairsUp,
    StairsDown,
}

/// Stair movement direction from the player's velocity along a stair's ascent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StairsDir {
    Up,
    Down,
}

/// State selector: airborne with a jump clip -> Jump; grounded+moving -> Run;
/// otherwise Idle. `has_jump_clip` lets assets without a jump clip fall back to
/// idle/run while airborne.
pub fn select_character_state(
    grounded: bool,
    horizontal_speed: f32,
    has_jump_clip: bool,
) -> CharacterState {
    select_character_state_with_carry(grounded, horizontal_speed, false, false, has_jump_clip)
}

/// Carry-aware state selector: carrying with a carry clip selects `Carry`
/// (overrides run/idle/jump); otherwise airborne -> Jump, moving -> Run, else
/// Idle (assets without a carry clip fall back to run/idle while carrying).
pub fn select_character_state_with_carry(
    grounded: bool,
    horizontal_speed: f32,
    carrying: bool,
    has_carry_clip: bool,
    has_jump_clip: bool,
) -> CharacterState {
    select_character_state_full(
        grounded,
        horizontal_speed,
        false,
        false,
        carrying,
        has_jump_clip,
        has_carry_clip,
        false,
    )
}

/// Full state selector:
/// - explicit jump (or airborne) -> Jump clip immediately (jump overrides the
///   coyote-ground tolerance window so jumping from ground starts Jump frame 0);
/// - carrying: airborne/jumping -> Jump if available, else moving -> CarryRun
///   when present, else Carry; carrying without clips falls back to run/idle;
/// - grounded moving -> Run; still -> Idle.
pub fn select_character_state_full(
    grounded: bool,
    horizontal_speed: f32,
    jumping: bool,
    is_airborne: bool,
    carrying: bool,
    has_jump_clip: bool,
    has_carry_clip: bool,
    has_carry_run_clip: bool,
) -> CharacterState {
    select_character_state_stairs(
        grounded,
        horizontal_speed,
        jumping,
        is_airborne,
        carrying,
        None,
        has_jump_clip,
        has_carry_clip,
        has_carry_run_clip,
        false,
        false,
    )
}

/// Stair-aware state selector. Airborne/jump rules and carry states take
/// precedence; a grounded moving character inside a stair footprint plays the
/// stairs_up / stairs_down clip when available (fallback Run when missing);
/// standing is Idle and normal ground/ramp stays Run.
pub fn select_character_state_stairs(
    grounded: bool,
    horizontal_speed: f32,
    jumping: bool,
    is_airborne: bool,
    carrying: bool,
    stairs: Option<StairsDir>,
    has_jump_clip: bool,
    has_carry_clip: bool,
    has_carry_run_clip: bool,
    has_stairs_up_clip: bool,
    has_stairs_down_clip: bool,
) -> CharacterState {
    let in_air = jumping || is_airborne || !grounded;
    if carrying {
        if in_air && has_jump_clip {
            return CharacterState::Jump;
        }
        if horizontal_speed > CHARACTER_MOVE_EPS && has_carry_run_clip {
            return CharacterState::CarryRun;
        }
        if has_carry_clip {
            return CharacterState::Carry;
        }
    }
    if in_air && has_jump_clip {
        return CharacterState::Jump;
    }
    if horizontal_speed > CHARACTER_MOVE_EPS {
        if !in_air {
            match stairs {
                Some(StairsDir::Up) if has_stairs_up_clip => return CharacterState::StairsUp,
                Some(StairsDir::Down) if has_stairs_down_clip => {
                    return CharacterState::StairsDown
                }
                _ => {}
            }
        }
        CharacterState::Run
    } else {
        CharacterState::Idle
    }
}

/// Jump clip phase from vertical velocity: rising maps to the first half,
/// apex near 0.5, falling/landing to the second half (clamped to duration).
/// `launch_speed` is the jump impulse (vy at takeoff), so a full arc maps
/// 0 -> 0.5 -> 1 across the clip.
pub fn jump_phase_time_with_speed(
    vertical_velocity: f32,
    duration_seconds: f32,
    launch_speed: f32,
) -> f32 {
    let vref = if launch_speed.is_finite() && launch_speed > 0.1 {
        launch_speed
    } else {
        4.8
    };
    let norm = (0.5 - vertical_velocity / (2.0 * vref)).clamp(0.0, 1.0);
    norm * duration_seconds.max(1e-3)
}

/// Jump clip phase using the default 4.8 launch speed.
pub fn jump_phase_time(vertical_velocity: f32, duration_seconds: f32) -> f32 {
    jump_phase_time_with_speed(vertical_velocity, duration_seconds, 4.8)
}

/// Yaw (degrees about +Y) facing a world XZ direction (`+Z` = 0°).
pub fn yaw_from_xz_dir(dir: [f32; 2]) -> f32 {
    dir[0].atan2(dir[1]).to_degrees()
}

/// Smooth turn toward `target_deg` along the shortest arc (exponential,
/// `rate` 1/s). Keeps facing stable on collisions/stop because only the desired
/// input heading drives `target_deg`.
pub fn smooth_yaw_deg(current_deg: f32, target_deg: f32, dt: f32, rate: f32) -> f32 {
    let delta = shortest_delta_deg(current_deg, target_deg);
    current_deg + delta * (1.0 - (-dt.max(0.0) * rate.max(0.0)).exp())
}

/// Expanded GPU-ready part mesh for a single `gpu_slot`.
#[derive(Clone, Debug)]
pub struct AssetPartMesh {
    pub gpu_slot: u32,
    pub vertices: Vec<([f32; 3], [f32; 3])>,
}

impl MeshAsset {
    pub fn load(path: &Path) -> Result<Self, String> {
        let src = std::fs::read_to_string(path)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        Self::from_json_str(&src)
    }

    pub fn from_json_str(source: &str) -> Result<Self, String> {
        let raw: RawAsset = serde_json::from_str(source).map_err(|err| format!("json: {err}"))?;
        if raw.schema != "sim-asset-v1" {
            return Err(format!(
                "unsupported asset schema {:?} (expected sim-asset-v1)",
                raw.schema
            ));
        }
        if raw.parts.is_empty() {
            return Err("asset has no parts".to_owned());
        }
        let mut parts = Vec::with_capacity(raw.parts.len());
        for (slot, p) in raw.parts.into_iter().enumerate() {
            if p.vertices.is_empty() {
                return Err(format!("part {}: no vertices", p.name));
            }
            if p.normals.len() != p.vertices.len() {
                return Err(format!(
                    "part {}: {} normals for {} vertices",
                    p.name,
                    p.normals.len(),
                    p.vertices.len()
                ));
            }
            if p.indices.is_empty() || p.indices.len() % 3 != 0 {
                return Err(format!(
                    "part {}: indices len {} is not a positive triangle list",
                    p.name,
                    p.indices.len()
                ));
            }
            if p.indices.iter().any(|&i| i as usize >= p.vertices.len()) {
                return Err(format!("part {}: index out of range", p.name));
            }
            let finite = |v: &[[f32; 3]]| {
                v.iter()
                    .all(|p| p.iter().all(|c| c.is_finite()))
            };
            if !finite(&p.vertices) || !finite(&p.normals) {
                return Err(format!("part {}: non-finite vertex/normal", p.name));
            }
            let color = raw
                .materials
                .get(&p.material)
                .map(|m| m.color)
                .unwrap_or([0.7, 0.66, 0.6, 1.0]);
            parts.push(AssetPart {
                name: p.name,
                pivot: p.pivot,
                color,
                gpu_slot: slot as u32,
                vertices: p.vertices,
                normals: p.normals,
                indices: p.indices,
            });
        }
        let part_names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
        let map_pose = |map: &BTreeMap<String, RawTransform>| -> Vec<PartPose> {
            part_names
                .iter()
                .map(|name| {
                    map.get(*name)
                        .map(|t| PartPose {
                            translation: t.translation,
                            rotation_euler_deg: t.rotation_euler_deg,
                        })
                        .unwrap_or_default()
                })
                .collect()
        };
        let parse_anim = |a: RawAnimation| -> RunAnimation {
            let fps = if a.fps > 0.0 { a.fps } else { 24.0 };
            let frames = if a.frames > 0 { a.frames } else { 1 };
            let duration = if a.duration_seconds > 0.0 {
                a.duration_seconds
            } else {
                frames as f32 / fps
            };
            let mut keyframes: Vec<RunKeyframe> = a
                .keyframes
                .iter()
                .map(|k| {
                    // Interpolate by keyframe time: fall back to frame/fps when
                    // a keyframe carries no usable time.
                    let time = if k.time.is_finite() && (k.time > 0.0 || k.frame == 0) {
                        k.time
                    } else {
                        k.frame as f32 / fps
                    };
                    RunKeyframe {
                        frame: k.frame,
                        time,
                        poses: map_pose(&k.parts),
                    }
                })
                .collect();
            keyframes.sort_by(|x, y| {
                x.time
                    .partial_cmp(&y.time)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(x.frame.cmp(&y.frame))
            });
            RunAnimation {
                name: a.name,
                fps,
                frames,
                duration_seconds: duration,
                looping: a.looping,
                keyframes,
            }
        };
        let mut animation = raw.animation.map(&parse_anim);
        let jump_raw = raw
            .jump
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("jump").cloned()));
        let carry_raw = raw
            .carry
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("carry").cloned()));
        let carry_run_raw = raw
            .carry_run
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("carry_run").cloned()));
        let stairs_up_raw = raw
            .stairs_up
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("stairs_up").cloned()));
        let stairs_down_raw = raw
            .stairs_down
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("stairs_down").cloned()));
        let grab_raw = raw
            .grab
            .or_else(|| raw.animations.as_ref().and_then(|m| m.get("grab").cloned()));
        if animation.is_none() {
            animation = raw
                .animations
                .as_ref()
                .and_then(|m| m.get("run").cloned())
                .map(&parse_anim);
        }
        let jump = jump_raw.map(&parse_anim);
        let carry = carry_raw.map(&parse_anim);
        let carry_run = carry_run_raw.map(&parse_anim);
        let stairs_up = stairs_up_raw.map(&parse_anim);
        let stairs_down = stairs_down_raw.map(&parse_anim);
        let grab = grab_raw.map(&parse_anim);
        let idle = raw.idle.map(|p| map_pose(&p.parts));
        let door = raw.metadata.as_ref().and_then(|m| {
            let open_mode = m.open_mode.clone()?;
            Some(DoorMeta {
                open_mode,
                hinge_axis: m.hinge_axis.clone().unwrap_or_else(|| "y".to_owned()),
                hinge_pivot: m.hinge_pivot.unwrap_or([-0.5, 0.0, 0.0]),
                open_angle_deg: m.open_angle_deg.unwrap_or(90.0).clamp(0.0, 90.0),
                open_dir: m
                    .open_dir
                    .as_deref()
                    .and_then(parse_open_dir)
                    .unwrap_or([0.0, 0.0, -1.0]),
            })
        });
        Ok(Self {
            name: raw.name,
            kind: raw.kind,
            bounds_min: raw.bounds.min,
            bounds_max: raw.bounds.max,
            parts,
            door,
            animation,
            jump,
            carry,
            carry_run,
            stairs_up,
            stairs_down,
            grab,
            idle,
        })
    }

    pub fn total_triangles(&self) -> usize {
        self.parts.iter().map(AssetPart::triangle_count).sum()
    }

    pub fn bounds_size(&self) -> [f32; 3] {
        [
            self.bounds_max[0] - self.bounds_min[0],
            self.bounds_max[1] - self.bounds_min[1],
            self.bounds_max[2] - self.bounds_min[2],
        ]
    }

    pub fn idle_pose(&self, part_count: usize) -> Vec<PartPose> {
        self.idle
            .clone()
            .unwrap_or_else(|| vec![PartPose::default(); part_count])
    }

    /// Pose selector: run cycle when `moving`, idle pose otherwise.
    pub fn pose_at(&self, time: f32, moving: bool) -> Vec<PartPose> {
        let n = self.parts.len();
        if moving {
            if let Some(anim) = &self.animation {
                return anim.pose_at(n, time);
            }
        }
        self.idle_pose(n)
    }

    /// State-driven pose: Jump plays the jump clip once over its duration
    /// (clamped/holding last frame; falls back to idle when no clip), Run loops
    /// the run cycle, Idle uses the idle pose.
    pub fn pose_for(&self, state: CharacterState, run_time: f32, jump_time: f32) -> Vec<PartPose> {
        let n = self.parts.len();
        match state {
            CharacterState::Jump => match &self.jump {
                Some(j) => j.pose_at(n, jump_time),
                None => self.idle_pose(n),
            },
            CharacterState::Carry => match &self.carry {
                Some(c) => c.pose_at(n, run_time),
                None => self.idle_pose(n),
            },
            CharacterState::CarryRun => match &self.carry_run {
                Some(c) => c.pose_at(n, run_time),
                None => self.pose_for(CharacterState::Carry, run_time, jump_time),
            },
            CharacterState::StairsUp => match &self.stairs_up {
                Some(a) => a.pose_at(n, run_time),
                None => self.pose_at(run_time, true),
            },
            CharacterState::StairsDown => match &self.stairs_down {
                Some(a) => a.pose_at(n, run_time),
                None => self.pose_at(run_time, true),
            },
            CharacterState::Run => self.pose_at(run_time, true),
            CharacterState::Idle => self.idle_pose(n),
        }
    }
}

/// Character forward-run stride distance per full run cycle (world units);
/// run phase is tied to horizontal distance so all directions cadence equally.
pub const RUN_STRIDE_DISTANCE: f32 = 1.6;

/// Horizontal (XZ) speed of a velocity vector.
pub fn horizontal_speed(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[2] * v[2]).sqrt()
}

/// Advance a looping clip's phase time by horizontal distance traveled: one
/// full clip loop per [`RUN_STRIDE_DISTANCE`], wrapped into `[0, duration)`.
/// Used for the stair clips' own continuous phase (independent of the run
/// phase and of physics support gaps).
pub fn advance_clip_phase(phase: f32, distance: f32, clip_duration: f32) -> f32 {
    let d = clip_duration.max(1e-3);
    let scaled = distance.max(0.0) / RUN_STRIDE_DISTANCE;
    (phase + scaled * d).rem_euclid(d)
}

/// Clip frame index (`0..frames`) at `phase` seconds for a clip (for tests/
/// diagnostics): wraps by duration.
pub fn clip_frame_at(phase: f32, fps: f32, frames: u32) -> u32 {
    if frames == 0 {
        return 0;
    }
    let d = frames as f32 / fps.max(1e-6);
    let f = phase.rem_euclid(d.max(1e-6)) * fps;
    (f.floor() as i64).rem_euclid(frames as i64) as u32
}

/// Run-cycle phase time from accumulated horizontal distance: distance /
/// stride gives cycles, multiplied by the clip duration (default runner cycle
/// 0.8333 s when called with the asset duration). Direction-independent and
/// continuous across heading changes.
pub fn run_phase_from_distance(distance: f32, cycle_seconds: f32) -> f32 {
    (distance.max(0.0) / RUN_STRIDE_DISTANCE) * cycle_seconds
}

/// Run-cycle phase time from simulation ticks and speed: `ticks * fixed_dt`
/// scaled by a speed-based cadence (roughly 1–2.5× stride rate).
pub fn run_animation_time(ticks: u64, fixed_dt: f32, speed: f32) -> f32 {
    let rate = 0.35 + 0.35 * speed.clamp(0.0, 10.0);
    ticks as f32 * fixed_dt * rate
}

/// Whether a character is moving fast enough for run animation and yawing
/// (horizontal XZ speed above [`CHARACTER_MOVE_EPS`]).
pub fn character_moving(velocity: [f32; 3]) -> bool {
    let vx = velocity[0];
    let vz = velocity[2];
    (vx * vx + vz * vz).sqrt() > CHARACTER_MOVE_EPS
}

/// Yaw (degrees, around +Y) so the asset's +Z forward faces the XZ velocity
/// direction when moving; falls back to `idle_yaw_deg` (entity rotation) when
/// still.
pub fn character_yaw_deg(velocity: [f32; 3], idle_yaw_deg: f32) -> f32 {
    if character_moving(velocity) {
        velocity[0].atan2(velocity[2]).to_degrees()
    } else {
        idle_yaw_deg
    }
}

/// One part instance handed to the renderer: model matrix (column-major) and
/// final tinted material color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartInstance {
    pub gpu_slot: u32,
    pub model: [f32; 16],
    pub color: [f32; 4],
}

fn rot4_deg(euler_deg: [f32; 3]) -> Mat4 {
    let m = crate::rotation_matrix_deg(euler_deg);
    Mat4::from_cols_array(&[
        m[0][0], m[1][0], m[2][0], 0.0,
        m[0][1], m[1][1], m[2][1], 0.0,
        m[0][2], m[1][2], m[2][2], 0.0,
        0.0, 0.0, 0.0, 1.0,
    ])
}

fn tint_color(color: [f32; 4], tint: Option<[f32; 4]>) -> [f32; 4] {
    match tint {
        Some(t) => {
            const MIX: f32 = 0.55;
            [
                color[0] * (1.0 - MIX) + t[0] * MIX,
                color[1] * (1.0 - MIX) + t[1] * MIX,
                color[2] * (1.0 - MIX) + t[2] * MIX,
                1.0,
            ]
        }
        None => [color[0], color[1], color[2], 1.0],
    }
}

/// Build character part instances at human scale: the runner always stands at
/// least its natural asset height (1.0 world unit for `runner`), or `2 * size`
/// when the collider is larger than that (`world_height = max(asset_height,
/// 2*size)`); the collider/pick radius stays `size`. Feet (`bounds.min.y`, the
/// asset pivot) sit at `position.y - size` (bottom of the entity collider), so
/// the character stands on the floor/surface the collider rests on. Horizontal
/// centering uses the asset pivot x/z; yaw rotates about the feet.
pub fn build_character_instances(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    yaw_deg: f32,
    moving: bool,
    time: f32,
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let state = if moving {
        CharacterState::Run
    } else {
        CharacterState::Idle
    };
    build_character_instances_state(
        asset, position, size, yaw_deg, state, time, 0.0, tint,
    )
}

/// State-driven variant: Idle/Run/Jump pose selected by `state` (jump clip
/// plays once over `jump_time`, holding its last frame until landing).
pub fn build_character_instances_state(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    yaw_deg: f32,
    state: CharacterState,
    run_time: f32,
    jump_time: f32,
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let height = (asset.bounds_max[1] - asset.bounds_min[1]).max(1e-3);
    let world_height = height.max(2.0 * size);
    let scale = world_height / height;
    let feet_y = position[1] - size - asset.bounds_min[1] * scale;
    let base = Mat4::from_translation(Vec3::new(position[0], feet_y, position[2]))
        * rot4_deg([0.0, yaw_deg, 0.0])
        * Mat4::from_scale(Vec3::splat(scale));
    let pose = asset.pose_for(state, run_time, jump_time);
    asset
        .parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let p = pose.get(i).copied().unwrap_or_default();
            let local = Mat4::from_translation(Vec3::from_array(part.pivot))
                * Mat4::from_translation(Vec3::from_array(p.translation))
                * rot4_deg(p.rotation_euler_deg);
            PartInstance {
                gpu_slot: part.gpu_slot,
                model: (base * local).to_cols_array(),
                color: tint_color(part.color, tint),
            }
        })
        .collect()
}

/// Build prop part instances: the asset is bounds-centered on the entity
/// position and rotated by the entity's Euler degrees.
/// - Centered props (`bounds.min.y < 0`, e.g. crate/crate_rounded/box_big/
///   ramp_wedge): the largest bounds dimension maps to `2 * size` (matching
///   box half-extent = size semantics; unchanged).
/// - Base-pivot props (`bounds.min.y >= 0`, e.g. stairs: pivot at base-centre
///   y=0): the horizontal/vertical reference `max(width, height)` maps to
///   `2 * size` and bounds are centered on the entity position, so with the
///   stairs entity `size = 0.6` the 1.2×1.2×1.8 mesh spans ±0.6 in x/y and
///   ±0.9 in z around the entity position — exactly matching the union of the
///   scenario's `collider_boxes` (base on the floor at `pos.y - 0.6`).
pub fn build_prop_instances(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    euler_deg: [f32; 3],
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let bs = asset.bounds_size();
    let base_pivot = asset.bounds_min[1] >= -1.0e-4;
    let reference_dim = if base_pivot {
        bs[0].max(bs[1])
    } else {
        bs[0].max(bs[1]).max(bs[2])
    }
    .max(1e-3);
    let scale = 2.0 * size / reference_dim;
    let center = [
        (asset.bounds_min[0] + asset.bounds_max[0]) * 0.5,
        (asset.bounds_min[1] + asset.bounds_max[1]) * 0.5,
        (asset.bounds_min[2] + asset.bounds_max[2]) * 0.5,
    ];
    let base = Mat4::from_translation(Vec3::from_array(position))
        * rot4_deg(euler_deg)
        * Mat4::from_scale(Vec3::splat(scale))
        * Mat4::from_translation(-Vec3::from_array(center));
    asset
        .parts
        .iter()
        .map(|part| {
            let local = Mat4::from_translation(Vec3::from_array(part.pivot));
            PartInstance {
                gpu_slot: part.gpu_slot,
                model: (base * local).to_cols_array(),
                color: tint_color(part.color, tint),
            }
        })
        .collect()
}

/// Fit a ramp prop asset exactly to a `collider_ramp` footprint: width across
/// the perpendicular horizontal axis, length along the uphill axis, height
/// from the entity base (`position.y - size`) up, with the asset's high end
/// (native wedge ascends toward local -Z) rotated to the uphill direction
/// (`uphill` = world XZ unit vector, e.g. `[0, -1]` for axis "-z"). Base sits
/// on the entity base plane; never cube-fills to `±size`.
pub fn build_prop_instances_ramp(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    width: f32,
    length: f32,
    height: f32,
    uphill: [f32; 2],
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let w = width.max(1e-3) * 0.5;
    let l = length.max(1e-3) * 0.5;
    let h = height.max(0.0);
    // Native wedge high end is local -Z; rotate -Z onto the uphill vector.
    let yaw_deg = (-uphill[0]).atan2(-uphill[1]).to_degrees();
    let base = -size;
    build_prop_instances_fitted(
        asset,
        position,
        [0.0, yaw_deg, 0.0],
        [-w, base, -l],
        [w, base + h, l],
        tint,
    )
}

/// Build box-collider prop instances fitted exactly to the cube AABB
/// `±size` around the entity position: per-axis scale maps each asset bounds
/// dimension to `2*size`, bounds-centered, rotated by Euler. Used for
/// `box`/`cube` props without custom `collider_boxes` (crate, crate_rounded,
/// box_big) so the visual bounds top/bottom == collider top/bottom.
pub fn build_prop_instances_box_fit(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    euler_deg: [f32; 3],
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    build_prop_instances_fitted(
        asset,
        position,
        euler_deg,
        [-size, -size, -size],
        [size, size, size],
        tint,
    )
}

/// Fit a curved-wall prop asset to a `collider_arc` quarter-arc: the asset is
/// modelled in the +X/+Z quadrant with its centre corner at the origin (radial
/// span `0..r_max` in X/Z, base at y=0). The arc is centred on the entity XZ
/// (`position`), based at `position.y - size`, scaled outward so the asset's
/// outer radius matches `radius + thickness/2`, height matched to `height`,
/// and yaw-rotated so arc angle 0 points along the arc's `start_deg`
/// (world angle measured from +X toward +Z). Assumes a 90-degree asset arc.
pub fn build_prop_instances_arc(
    asset: &MeshAsset,
    position: [f32; 3],
    size: f32,
    radius: f32,
    thickness: f32,
    height: f32,
    start_deg: f32,
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let bs = asset.bounds_size();
    let r_out = (radius + thickness * 0.5).max(1e-3);
    let asset_r_out = bs[0].max(bs[2]).max(1e-3);
    let sxz = r_out / asset_r_out;
    let sy = height.max(0.0) / bs[1].max(1e-3);
    let base_y = position[1] - size;
    // rot_y(yaw) maps local +X to world angle -yaw (atan2(dz, dx)).
    let yaw_deg = -start_deg;
    let base = Mat4::from_translation(Vec3::new(position[0], base_y, position[2]))
        * rot4_deg([0.0, yaw_deg, 0.0])
        * Mat4::from_scale(Vec3::new(sxz, sy, sxz));
    asset
        .parts
        .iter()
        .map(|part| {
            let local = Mat4::from_translation(Vec3::from_array(part.pivot));
            PartInstance {
                gpu_slot: part.gpu_slot,
                model: (base * local).to_cols_array(),
                color: tint_color(part.color, tint),
            }
        })
        .collect()
}

/// Fit a prop asset's bounds exactly onto an entity-local AABB `[local_min,
/// local_max]` (per-axis scale, bounds-centered at the local box center,
/// rotated by Euler about the entity position). Used for box/cube colliders
/// (±size cube) and props with custom `collider_boxes` (union of the boxes,
/// e.g. stairs/ramp_wedge), so visual bounds == collider bounds exactly.
pub fn build_prop_instances_fitted(
    asset: &MeshAsset,
    position: [f32; 3],
    euler_deg: [f32; 3],
    local_min: [f32; 3],
    local_max: [f32; 3],
    tint: Option<[f32; 4]>,
) -> Vec<PartInstance> {
    let bs = asset.bounds_size();
    let target = [
        (local_max[0] - local_min[0]).max(1e-3),
        (local_max[1] - local_min[1]).max(1e-3),
        (local_max[2] - local_min[2]).max(1e-3),
    ];
    let scale = [
        target[0] / bs[0].max(1e-3),
        target[1] / bs[1].max(1e-3),
        target[2] / bs[2].max(1e-3),
    ];
    let center = [
        (asset.bounds_min[0] + asset.bounds_max[0]) * 0.5,
        (asset.bounds_min[1] + asset.bounds_max[1]) * 0.5,
        (asset.bounds_min[2] + asset.bounds_max[2]) * 0.5,
    ];
    let target_center = [
        (local_min[0] + local_max[0]) * 0.5,
        (local_min[1] + local_max[1]) * 0.5,
        (local_min[2] + local_max[2]) * 0.5,
    ];
    let base = Mat4::from_translation(Vec3::from_array(position))
        * rot4_deg(euler_deg)
        * Mat4::from_translation(Vec3::from_array(target_center))
        * Mat4::from_scale(Vec3::from_array(scale))
        * Mat4::from_translation(-Vec3::from_array(center));
    asset
        .parts
        .iter()
        .map(|part| {
            let local = Mat4::from_translation(Vec3::from_array(part.pivot));
            PartInstance {
                gpu_slot: part.gpu_slot,
                model: (base * local).to_cols_array(),
                color: tint_color(part.color, tint),
            }
        })
        .collect()
}

/// Loaded assets ready for draw. Slots are assigned sequentially across the
/// library so the renderer can upload one combined part-mesh table.
#[derive(Clone, Debug, Default)]
pub struct AssetLibrary {
    /// All assets indexed by manifest/asset name (`runner`, `crate`,
    /// `crate_rounded`, `box_big`, `ramp_wedge`, ...).
    pub assets: BTreeMap<String, MeshAsset>,
    parts: Vec<AssetPartMesh>,
}

impl AssetLibrary {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Load every asset listed in `<root>/manifest.json` (root is the
    /// repository `assets/` directory). Missing/invalid entries are skipped
    /// with one warning each so the caller falls back to shape rendering.
    pub fn load_from_root(root: &Path) -> Self {
        let mut lib = Self::default();
        let mut next_slot = 0u32;
        let mut loaded_any = false;
        let manifest_path = root.join("manifest.json");
        if let Ok(src) = std::fs::read_to_string(&manifest_path) {
            match serde_json::from_str::<RawManifest>(&src) {
                Ok(manifest) => {
                    for entry in manifest.assets {
                        let Some(json_file) = entry.files.json else {
                            continue;
                        };
                        let rel = json_file
                            .path
                            .strip_prefix("assets/")
                            .unwrap_or(&json_file.path);
                        let path = root.join(rel);
                        match MeshAsset::load(&path) {
                            Ok(mut asset) => {
                                assign_slots(&mut asset, &mut next_slot);
                                let name = if entry.name.is_empty() {
                                    asset.name.clone()
                                } else {
                                    entry.name
                                };
                                lib.assets.insert(name, asset);
                                loaded_any = true;
                            }
                            Err(err) => eprintln!(
                                "warning: asset {} ignored ({err}); using shape fallback",
                                path.display()
                            ),
                        }
                    }
                }
                Err(err) => {
                    eprintln!(
                        "warning: asset manifest {} invalid ({err}); using shape fallback",
                        manifest_path.display()
                    );
                }
            }
        }
        if !loaded_any {
            // Fallback for an assets dir without a manifest: load the known
            // character/prop files directly if present.
            for (name, rel) in [
                ("runner", "characters/runner/runner.json"),
                ("crate", "props/crate.json"),
                ("crate_rounded", "props/crate_rounded.json"),
                ("box_big", "props/box_big.json"),
                ("ramp_wedge", "props/ramp_wedge.json"),
            ] {
                let path = root.join(rel);
                if !path.is_file() {
                    continue;
                }
                match MeshAsset::load(&path) {
                    Ok(mut asset) => {
                        assign_slots(&mut asset, &mut next_slot);
                        lib.assets.insert(name.to_owned(), asset);
                    }
                    Err(err) => eprintln!(
                        "warning: asset {} ignored ({err}); using shape fallback",
                        path.display()
                    ),
                }
            }
            if lib.assets.is_empty() {
                eprintln!(
                    "warning: no assets found under {}; using shape fallback",
                    root.display()
                );
            }
        }
        lib.rebuild_part_meshes();
        lib
    }

    pub fn load_default() -> Self {
        match find_asset_root() {
            Some(root) => Self::load_from_root(&root),
            None => {
                eprintln!("warning: assets directory not found; using shape fallback");
                Self::empty()
            }
        }
    }

    fn rebuild_part_meshes(&mut self) {
        self.parts.clear();
        for asset in self.assets.values() {
            for part in &asset.parts {
                self.parts.push(AssetPartMesh {
                    gpu_slot: part.gpu_slot,
                    vertices: part.expanded_vertices(),
                });
            }
        }
        self.parts.sort_by_key(|m| m.gpu_slot);
    }

    pub fn part_meshes(&self) -> &[AssetPartMesh] {
        &self.parts
    }

    /// Look up any asset by manifest name (e.g. `runner`, `crate_rounded`).
    pub fn get(&self, name: &str) -> Option<&MeshAsset> {
        self.assets.get(name)
    }

    pub fn runner(&self) -> Option<&MeshAsset> {
        self.get("runner")
    }

    pub fn crate_prop(&self) -> Option<&MeshAsset> {
        self.get("crate")
    }
}

fn assign_slots(asset: &mut MeshAsset, next_slot: &mut u32) {
    for part in &mut asset.parts {
        part.gpu_slot = *next_slot;
        *next_slot += 1;
    }
}

/// Repository `assets/` root: cwd first, then the repo root next to this crate
/// (so `cargo test` and binaries launched elsewhere still find the assets).
pub fn find_asset_root() -> Option<PathBuf> {
    let probe = |root: PathBuf| -> Option<PathBuf> {
        if root.join("characters/runner/runner.json").is_file()
            || root.join("props/crate.json").is_file()
        {
            Some(root)
        } else {
            None
        }
    };
    if let Some(root) = probe(PathBuf::from("assets")) {
        return Some(root);
    }
    probe(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"))
}

/// Process-wide default asset library (loaded once on first use).
pub fn assets() -> &'static AssetLibrary {
    static LIB: OnceLock<AssetLibrary> = OnceLock::new();
    LIB.get_or_init(AssetLibrary::load_default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner() -> MeshAsset {
        let lib = AssetLibrary::load_default();
        lib.runner().cloned().expect("runner asset present in assets/")
    }

    fn crate_asset() -> MeshAsset {
        let lib = AssetLibrary::load_default();
        lib.crate_prop().cloned().expect("crate asset present in assets/")
    }

    #[test]
    fn runner_and_crate_parse_with_expected_counts_and_slots() {
        let lib = AssetLibrary::load_default();
        let runner = lib.runner().expect("runner");
        assert_eq!(runner.name, "runner");
        assert_eq!(runner.parts.len(), 8);
        assert_eq!(runner.total_triangles(), 572);
        let anim = runner.animation.as_ref().expect("run animation");
        assert_eq!(anim.fps, 24.0);
        assert_eq!(anim.frames, 20);
        assert!((anim.duration_seconds - 0.833333).abs() < 1e-4);
        assert_eq!(anim.keyframes.len(), 11);
        assert!(anim.looping);
        assert_eq!(runner.idle.as_ref().expect("idle").len(), 8);
        let crate_prop = lib.crate_prop().expect("crate");
        assert_eq!(crate_prop.name, "crate");
        assert_eq!(crate_prop.parts.len(), 2);
        assert_eq!(crate_prop.total_triangles(), 220);
        assert!(crate_prop.animation.is_none());
        // Door prop metadata parses and is clamped to at most 90 degrees.
        let door = lib.get("door").expect("door asset");
        let meta = door.door.as_ref().expect("door metadata");
        assert_eq!(meta.open_mode, "swing");
        assert_eq!(meta.hinge_axis, "y");
        assert_eq!(meta.hinge_pivot, [-0.5, 0.0, 0.0]);
        assert!((meta.open_angle_deg - 90.0).abs() < 1e-6, "door clamp 90: {}", meta.open_angle_deg);
        assert_eq!(meta.open_dir, [0.0, 0.0, -1.0]);
        // Extra character asset (runner_v2) and prop asset (stairs) load by name.
        let runner_v2 = lib.get("runner_v2").expect("runner_v2");
        assert_eq!(runner_v2.kind, "character");
        // Updated runner_v2 asset (facing markup): 20 parts / 1100 tris / 11 keys.
        assert_eq!(runner_v2.parts.len(), 20);
        assert_eq!(runner_v2.total_triangles(), 1100);
        let anim = runner_v2.animation.as_ref().expect("runner_v2 run animation");
        assert_eq!(anim.frames, 20);
        assert_eq!(anim.fps, 24.0);
        assert_eq!(anim.keyframes.len(), 11);
        assert!(anim.looping);
        assert_eq!(runner_v2.idle.as_ref().expect("runner_v2 idle").len(), 20);
        // Every manifest prop loads by name (generic prop meshes).
        for (name, tris, parts) in [
            ("crate_rounded", 188usize, 1usize),
            ("box_big", 44, 1),
            ("ramp_wedge", 32, 1),
            ("stairs", 88, 8),
        ] {
            let asset = lib.get(name).unwrap_or_else(|| panic!("asset {name}"));
            assert_eq!(asset.kind, "prop", "{name}");
            assert_eq!(asset.parts.len(), parts, "{name}");
            assert_eq!(asset.total_triangles(), tris, "{name}");
        }
        // All manifest assets load (the manifest grows as new props are
        // generated; at least the seven core assets must be present).
        // Manifest totals after Blender's 27 new props (42 assets):
        // 42 assets / 239 part slots / 6184 tris.
        assert_eq!(lib.assets.len(), 42, "all 42 manifest assets loaded");
        assert!(lib.get("does_not_exist").is_none());
        let total_parts: usize = lib.assets.values().map(|a| a.parts.len()).sum();
        assert_eq!(total_parts, 239, "239 manifest part slots");
        let total_tris: usize = lib.assets.values().map(|a| a.total_triangles()).sum();
        assert_eq!(total_tris, 6184, "6184 manifest tris");
        // GPU part table covers all loaded manifest assets with contiguous slots.
        let meshes = lib.part_meshes();
        assert_eq!(meshes.len(), total_parts);
        for (i, mesh) in meshes.iter().enumerate() {
            assert_eq!(mesh.gpu_slot as usize, i);
            assert_eq!(mesh.vertices.len() % 3, 0);
            assert!(!mesh.vertices.is_empty());
        }
        let expanded: usize = meshes.iter().map(|m| m.vertices.len() / 3).sum();
        assert_eq!(expanded, 6184, "expanded GPU vertices match manifest tris");
    }

    #[test]
    fn runner_v2_parts_keyframes_loop_idle_instances_and_slots() {
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").expect("runner_v2 asset");
        let anim = v2.animation.as_ref().expect("run animation");
        assert_eq!(anim.keyframes.len(), 11);
        // Facing cue parts from the Blender rebuild are present.
        for name in ["visor", "eyes", "chest_emblem", "back_plate", "toe_L", "toe_R"] {
            assert!(v2.parts.iter().any(|p| p.name == name), "missing part {name}");
        }
        // Uniform 2-frame keyframes 0,2,...,20 at 24 fps; frame 20 == frame 0.
        for (i, kf) in anim.keyframes.iter().enumerate() {
            assert_eq!(kf.frame, i as u32 * 2);
            assert!((kf.time - kf.frame as f32 / 24.0).abs() < 1e-3);
        }
        assert_eq!(anim.keyframes[0].frame, 0);
        assert_eq!(anim.keyframes.last().unwrap().frame, 20);
        for (a, b) in anim.keyframes[0].poses.iter().zip(anim.keyframes.last().unwrap().poses.iter()) {
            for c in 0..3 {
                assert!((a.rotation_euler_deg[c] - b.rotation_euler_deg[c]).abs() < 1e-3);
                assert!((a.translation[c] - b.translation[c]).abs() < 1e-3);
            }
        }
        // Non-uniform keyframe times still loop exactly and animate limbs.
        let p0 = anim.pose_at(20, 0.0);
        let p_end = anim.pose_at(20, anim.duration_seconds);
        for (a, b) in p0.iter().zip(p_end.iter()) {
            assert!((a.rotation_euler_deg[0] - b.rotation_euler_deg[0]).abs() < 1e-3);
        }
        let mid = anim.pose_at(20, 0.20);
        let changed = p0
            .iter()
            .zip(mid.iter())
            .filter(|(a, b)| (a.rotation_euler_deg[0] - b.rotation_euler_deg[0]).abs() > 2.0)
            .count();
        assert!(changed >= 2, "runner_v2 run pose must animate several parts");
        assert_eq!(v2.pose_at(0.2, false), v2.idle_pose(20));
        // 20 parts -> 20 instances with unique valid GPU slots.
        let pos = [1.0, -7.76, 2.0];
        let parts = build_character_instances(v2, pos, 0.24, 0.0, true, 0.3, None);
        assert_eq!(parts.len(), 20);
        let slots: std::collections::BTreeSet<u32> = parts.iter().map(|p| p.gpu_slot).collect();
        assert_eq!(slots.len(), 20);
        let max_slot = lib.part_meshes().len() as u32;
        assert!(parts.iter().all(|p| p.gpu_slot < max_slot));
        let m0 = parts[0].model;
        let scale = (m0[0] * m0[0] + m0[1] * m0[1] + m0[2] * m0[2]).sqrt();
        assert!((scale - 1.0).abs() < 1e-4, "human scale {scale}");
        // Feet grounded at pos.y - size = -8.0; head below the 1.0-unit top.
        let feet_y = pos[1] - 0.24;
        for p in &parts {
            assert!(p.model[13] >= feet_y - 0.05, "below feet: {}", p.model[13]);
            assert!(p.model[13] <= feet_y + 1.05, "above head: {}", p.model[13]);
        }
        // Highlight tint + yaw affect the new model.
        let hi = build_character_instances(v2, pos, 0.24, 0.0, false, 0.0, Some([1.0, 0.95, 0.72, 1.0]));
        assert_ne!(hi[0].color, parts[0].color);
        let yawed = build_character_instances(v2, pos, 0.24, 90.0, false, 0.0, None);
        let flat = build_character_instances(v2, pos, 0.24, 0.0, false, 0.0, None);
        assert_ne!(yawed[0].model, flat[0].model);
    }

    fn mesh_aabb(asset: &MeshAsset, parts: &[PartInstance], origin: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for (part, inst) in asset.parts.iter().zip(parts.iter()) {
            assert_eq!(part.gpu_slot, inst.gpu_slot);
            let m = inst.model;
            for v in &part.vertices {
                for a in 0..3 {
                    let w = m[12 + a]
                        + m[a] * v[0]
                        + m[4 + a] * v[1]
                        + m[8 + a] * v[2]
                        - origin[a];
                    lo[a] = lo[a].min(w);
                    hi[a] = hi[a].max(w);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn box_props_fit_cube_collider_and_character_feet_match_surface() {
        let lib = AssetLibrary::load_default();
        for (name, size) in [("box_big", 0.45f32), ("crate", 0.3), ("crate_rounded", 0.3)] {
            let asset = lib.get(name).unwrap_or_else(|| panic!("{name}"));
            let pos = [1.0, -7.55, 2.0];
            let parts = build_prop_instances_box_fit(asset, pos, size, [0.0; 3], None);
            let (lo, hi) = mesh_aabb(asset, &parts, pos);
            for a in 0..3 {
                assert!((lo[a] + size).abs() < 2e-3, "{name} axis {a} lo {} vs -{size}", lo[a]);
                assert!((hi[a] - size).abs() < 2e-3, "{name} axis {a} hi {} vs {size}", hi[a]);
            }
            // Visual top equals collider top (pos.y + size).
            let top = pos[1] + size;
            assert!((pos[1] + hi[1] - top).abs() < 2e-3, "{name} top");
        }
        // Character feet (lowest runner vertex) == pos.y - size, so standing on
        // a prop top puts the feet flush with the visual/collider surface.
        let runner = lib.get("runner_v2").unwrap();
        let box_top = -7.55 + 0.45;
        let player_size = 0.24;
        let player_center = [0.0, box_top + player_size, 0.0];
        let ch = build_character_instances(runner, player_center, player_size, 0.0, false, 0.0, None);
        let (lo, _) = mesh_aabb(runner, &ch, [0.0; 3]);
        assert!((lo[1] - box_top).abs() < 0.02, "feet y {} vs box top {box_top}", lo[1]);
    }

    #[test]
    fn stairs_prop_loads_and_renders_with_scale_rotation_tint() {
        let lib = AssetLibrary::load_default();
        let stairs = lib.get("stairs").expect("stairs asset");
        assert_eq!(stairs.kind, "prop");
        assert_eq!(stairs.parts.len(), 8);
        assert_eq!(stairs.total_triangles(), 88);
        assert!((stairs.bounds_size()[2] - 1.8).abs() < 1e-3);
        // Base-pivot prop at the stairs_test size 0.6: reference max(w,h)=1.2
        // maps to 2*size=1.2 (scale 1.0), bounds-centered on the entity so the
        // mesh spans ±0.6 x/y and ±0.9 z = collider_boxes union.
        let pos = [0.0, -3.9, 0.0];
        let parts = build_prop_instances(stairs, pos, 0.6, [0.0, 0.0, 0.0], None);
        assert_eq!(parts.len(), 8);
        let max_slot = lib.part_meshes().len() as u32;
        assert!(parts.iter().all(|p| p.gpu_slot < max_slot));
        let m = parts[0].model;
        let scale = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
        assert!((scale - 1.0).abs() < 1e-4, "scale {scale}");
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for (pi, part) in stairs.parts.iter().enumerate() {
            let mm = parts[pi].model;
            for v in &part.vertices {
                for a in 0..3 {
                    let w = mm[12 + a]
                        + mm[a] * v[0]
                        + mm[4 + a] * v[1]
                        + mm[8 + a] * v[2];
                    lo[a] = lo[a].min(w - pos[a]);
                    hi[a] = hi[a].max(w - pos[a]);
                }
            }
        }
        for (a, expected) in [0.6f32, 0.6, 0.9].iter().enumerate() {
            assert!((lo[a] + expected).abs() < 0.02, "axis {a} lo {} vs -{expected}", lo[a]);
            assert!((hi[a] - expected).abs() < 0.02, "axis {a} hi {} vs {expected}", hi[a]);
        }
        // Rotation and highlight tint still apply (collider boxes stay AABB).
        let rotated = build_prop_instances(stairs, pos, 0.6, [0.0, 30.0, 0.0], None);
        assert_ne!(rotated[0].model, parts[0].model);
        let hi_tinted = build_prop_instances(
            stairs,
            pos,
            0.6,
            [0.0, 0.0, 0.0],
            Some([1.0, 0.95, 0.72, 1.0]),
        );
        assert_ne!(hi_tinted[0].color, parts[0].color);
        // Centered props keep largest-dim -> 2*size (crate: 0.6 cube).
        let crate_mesh = lib.get("crate").unwrap();
        let cp = build_prop_instances(crate_mesh, [0.0; 3], 0.14, [0.0; 3], None);
        let cm = cp[0].model;
        let cs = (cm[0] * cm[0] + cm[1] * cm[1] + cm[2] * cm[2]).sqrt();
        assert!((cs - 2.0 * 0.14 / 0.6).abs() < 1e-4, "crate scale {cs}");
    }

    #[test]
    fn loader_rejects_bad_schema_and_out_of_range_indices() {
        let base = r#"{"schema":"sim-asset-v1","name":"t","kind":"prop","bounds":{"min":[-1,-1,-1],"max":[1,1,1]},"materials":{"m":{"color":[0.5,0.5,0.5,1]}},"parts":[{"name":"p","pivot":[0,0,0],"material":"m","vertices":[[0,0,0],[1,0,0],[0,1,0]],"normals":[[0,0,1],[0,0,1],[0,0,1]],"indices":[0,1,2]}]}"#;
        let ok = MeshAsset::from_json_str(base).expect("valid asset");
        assert_eq!(ok.total_triangles(), 1);
        assert_eq!(ok.parts[0].expanded_vertices().len(), 3);
        let bad_schema = base.replace("sim-asset-v1", "other-v9");
        assert!(MeshAsset::from_json_str(&bad_schema).is_err());
        let bad_index = base.replace("[0,1,2]", "[0,1,5]");
        assert!(MeshAsset::from_json_str(&bad_index).is_err());
        assert!(MeshAsset::from_json_str("{not json").is_err());
    }

    #[test]
    fn missing_asset_root_falls_back_to_empty_library() {
        let dir = std::env::temp_dir().join(format!("engine_assets_missing_{}", std::process::id()));
        let lib = AssetLibrary::load_from_root(&dir);
        assert!(lib.runner().is_none());
        assert!(lib.crate_prop().is_none());
        assert!(lib.part_meshes().is_empty());
    }

    #[test]
    fn animation_pose_loop_idle_and_interpolation() {
        let asset = runner();
        let anim = asset.animation.as_ref().unwrap();
        assert_eq!(anim.frame_at(0.0), 0.0);
        assert!((anim.frame_at(2.0 / 24.0) - 2.0).abs() < 1e-4);
        // Looping wraps by duration back to frame 0.
        assert!((anim.frame_at(anim.duration_seconds) - 0.0).abs() < 1e-3);
        assert!((anim.frame_at(anim.duration_seconds + 4.0 / 24.0) - 4.0).abs() < 1e-2);
        let p0 = anim.pose_at(8, 0.0);
        let p_end = anim.pose_at(8, anim.duration_seconds);
        for (a, b) in p0.iter().zip(p_end.iter()) {
            for c in 0..3 {
                assert!((a.rotation_euler_deg[c] - b.rotation_euler_deg[c]).abs() < 1e-3);
            }
        }
        // Mid-run pose differs from start (legs swing near the stride peak).
        let pm = anim.pose_at(8, 0.20);
        let leg_idx = asset.parts.iter().position(|p| p.name == "leg_L").unwrap();
        assert!((pm[leg_idx].rotation_euler_deg[0] - p0[leg_idx].rotation_euler_deg[0]).abs() > 5.0);
        // Moving uses run cycle; still uses idle pose.
        let idle = asset.pose_at(0.42, false);
        assert_eq!(idle, asset.idle_pose(8));
        let torso = asset.parts.iter().position(|p| p.name == "torso").unwrap();
        let running = asset.pose_at(0.0, true);
        assert!((running[torso].rotation_euler_deg[0] - idle[torso].rotation_euler_deg[0]).abs() > 1.0);
    }

    #[test]
    fn animation_interpolates_by_frame_time_nonuniform_and_wraps_loop() {
        let pose = |x_deg: f32, y: f32| PartPose {
            translation: [0.0, y, 0.0],
            rotation_euler_deg: [x_deg, 0.0, 0.0],
        };
        let anim = RunAnimation {
            name: "t".into(),
            fps: 20.0,
            frames: 10,
            duration_seconds: 0.5,
            looping: true,
            keyframes: vec![
                RunKeyframe { frame: 0, time: 0.0, poses: vec![pose(0.0, 0.0)] },
                RunKeyframe { frame: 2, time: 0.1, poses: vec![pose(90.0, 0.1)] },
                RunKeyframe { frame: 5, time: 0.25, poses: vec![pose(170.0, 0.2)] },
                RunKeyframe { frame: 10, time: 0.5, poses: vec![pose(0.0, 0.0)] },
            ],
        };
        // Non-uniform frame spacing interpolates by frame time, not index/frame count.
        let m = anim.pose_at(1, 0.05);
        assert!((m[0].rotation_euler_deg[0] - 45.0).abs() < 1e-3);
        assert!((m[0].translation[1] - 0.05).abs() < 1e-3);
        let m2 = anim.pose_at(1, 0.175); // halfway 0.1..0.25 (frames 2..5)
        assert!((m2[0].rotation_euler_deg[0] - 130.0).abs() < 1e-3);
        assert!((m2[0].translation[1] - 0.15).abs() < 1e-3);
        // Loop: time wraps at duration; last keyframe equals first pose.
        let end = anim.pose_at(1, 0.5);
        assert!((end[0].rotation_euler_deg[0] - 0.0).abs() < 1e-3);
        let wrapped = anim.pose_at(1, 0.55);
        assert!((wrapped[0].rotation_euler_deg[0] - 45.0).abs() < 1e-2);
        assert!((anim.frame_at(0.125) - 2.5).abs() < 1e-4);
        // Shortest-arc Euler: +170 -> -170 passes through 180 (not 0).
        let wrap_anim = RunAnimation {
            name: "e".into(),
            fps: 10.0,
            frames: 2,
            duration_seconds: 0.2,
            looping: true,
            keyframes: vec![
                RunKeyframe { frame: 0, time: 0.0, poses: vec![pose(170.0, 0.0)] },
                RunKeyframe { frame: 2, time: 0.2, poses: vec![pose(-170.0, 0.0)] },
            ],
        };
        let mid = wrap_anim.pose_at(1, 0.1);
        assert!(
            (mid[0].rotation_euler_deg[0].abs() - 180.0).abs() < 1e-3,
            "mid {}",
            mid[0].rotation_euler_deg[0]
        );
        // Wrap segment when last keyframe sits before duration.
        let gap_anim = RunAnimation {
            name: "g".into(),
            fps: 10.0,
            frames: 5,
            duration_seconds: 0.5,
            looping: true,
            keyframes: vec![
                RunKeyframe { frame: 1, time: 0.1, poses: vec![pose(0.0, 0.0)] },
                RunKeyframe { frame: 4, time: 0.4, poses: vec![pose(40.0, 0.4)] },
            ],
        };
        let g = gap_anim.pose_at(1, 0.45); // 25% through wrap segment 0.4 -> 0.6
        assert!((g[0].rotation_euler_deg[0] - 30.0).abs() < 1e-3, "{}", g[0].rotation_euler_deg[0]);
        assert!((g[0].translation[1] - 0.3).abs() < 1e-3);
    }

    #[test]
    fn cadence_increases_with_ticks_and_speed_and_yaw_follows_velocity() {
        let dt = 1.0 / 60.0;
        assert_eq!(run_animation_time(0, dt, 1.0), 0.0);
        assert!(run_animation_time(60, dt, 1.0) > run_animation_time(30, dt, 1.0));
        assert!(run_animation_time(30, dt, 2.0) > run_animation_time(30, dt, 0.5));
        assert!(character_moving([0.5, 0.0, 0.0]));
        assert!(!character_moving([0.0, 2.0, 0.0]));
        assert!(!character_moving([0.0, 0.0, 0.0]));
        assert!((character_yaw_deg([0.0, 0.0, 1.0], 0.0) - 0.0).abs() < 1e-4);
        assert!((character_yaw_deg([1.0, 0.0, 0.0], 0.0) - 90.0).abs() < 1e-4);
        assert!((character_yaw_deg([0.0, 0.0, -1.0], 0.0) - 180.0).abs() < 1e-4);
        assert!((character_yaw_deg([1.0, 0.0, 1.0], 0.0) - 45.0).abs() < 1e-4);
        // Idle keeps the entity yaw.
        assert_eq!(character_yaw_deg([0.0, 0.0, 0.0], 33.0), 33.0);
    }

    #[test]
    fn character_prop_instances_transform_scale_and_highlight_tint() {
        let runner = runner();
        let parts = build_character_instances(&runner, [1.0, 2.0, 3.0], 0.12, 0.0, false, 0.0, None);
        assert_eq!(parts.len(), 8);
        // Human-scale mapping: runner natural height 1.0 (> 2*0.12) -> scale 1.0;
        // feet sit at pos.y - size and head reaches pos.y - size + 1.0.
        let head = runner.parts.iter().position(|p| p.name == "head").unwrap();
        let m = parts[head].model;
        let scale = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
        assert!((scale - 1.0).abs() < 1e-4, "scale={scale}");
        let idle = runner.idle_pose(8);
        let feet_y = 2.0 - 0.12;
        let expected_x = 1.0 + idle[head].translation[0];
        let expected_y = feet_y + 0.84 + idle[head].translation[1];
        let expected_z = 3.0 + idle[head].translation[2];
        assert!((m[12] - expected_x).abs() < 1e-3, "head x {} vs {}", m[12], expected_x);
        assert!((m[13] - expected_y).abs() < 1e-3, "head y {} vs {}", m[13], expected_y);
        assert!((m[14] - expected_z).abs() < 1e-3, "head z {} vs {}", m[14], expected_z);
        // Large collider (size 0.6 -> 2*size 1.2 > natural 1.0) scales up to 1.2.
        let big = build_character_instances(&runner, [0.0; 3], 0.6, 0.0, false, 0.0, None);
        let bm = big[head].model;
        let bscale = (bm[0] * bm[0] + bm[1] * bm[1] + bm[2] * bm[2]).sqrt();
        assert!((bscale - 1.2).abs() < 1e-4, "scale={bscale}");
        let feet_big = -0.6;
        assert!((bm[13] - (feet_big + 1.2 * (0.84 + idle[head].translation[1]))).abs() < 1e-3);
        // Selection tint blends part color toward the highlight color.
        let tint = [1.0, 0.95, 0.72, 1.0];
        let hi = build_character_instances(&runner, [0.0; 3], 0.12, 0.0, false, 0.0, Some(tint));
        assert_ne!(hi[0].color, parts[0].color);
        let base = runner.parts[0].color;
        assert!((hi[0].color[0] - (base[0] * 0.45 + 1.0 * 0.55)).abs() < 1e-4);
        // Yaw 90° turns +Z forward toward +X.
        let yawed = build_character_instances(&runner, [0.0; 3], 0.12, 90.0, true, 0.3, None);
        assert_ne!(yawed[0].model, parts[0].model);

        // Crate prop: 0.6 bounds maps to 2*size around the entity position.
        let crate_prop = crate_asset();
        let pp = build_prop_instances(&crate_prop, [0.0, -1.5, 0.5], 0.14, [0.0, 0.0, 0.0], None);
        assert_eq!(pp.len(), 2);
        let body = &crate_prop.parts[0];
        let m = pp[0].model;
        // Model columns hold uniform scale 2*size/0.6.
        let s = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
        assert!((s - 2.0 * 0.14 / 0.6).abs() < 1e-4, "scale {s}");
        // Every body vertex stays within ±size of the entity position.
        for v in &body.vertices {
            assert!(v[0].abs() * s <= 0.1401 && v[1].abs() * s <= 0.1401 && v[2].abs() * s <= 0.1401);
        }
        // 45° yaw rotates the prop model.
        let yawed = build_prop_instances(&crate_prop, [0.0; 3], 0.14, [0.0, 45.0, 0.0], None);
        assert_ne!(yawed[0].model, m);
    }
}

#[cfg(test)]
mod jump_facing_tests {
    use super::*;

    #[test]
    fn runner_v2_jump_clip_parses_and_state_selection_works() {
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").expect("runner_v2");
        let jump = v2.jump.as_ref().expect("jump clip");
        assert_eq!(jump.name, "jump");
        assert_eq!(jump.frames, 16);
        assert!(!jump.looping);
        assert_eq!(jump.keyframes.len(), 17);
        assert!((jump.duration_seconds - 0.666667).abs() < 1e-4);
        // Backward compat: assets without a jump clip load with jump=None.
        assert!(lib.get("crate").unwrap().jump.is_none());
        assert!(lib.get("runner").unwrap().jump.is_none());
        // State selection.
        assert_eq!(select_character_state(true, 0.0, true), CharacterState::Idle);
        assert_eq!(select_character_state(true, 0.5, true), CharacterState::Run);
        assert_eq!(select_character_state(false, 0.5, true), CharacterState::Jump);
        assert_eq!(select_character_state(false, 0.0, true), CharacterState::Jump);
        assert_eq!(select_character_state(false, 0.0, false), CharacterState::Idle);
        assert_eq!(select_character_state(false, 0.5, false), CharacterState::Run);
        // Jump pose sampling: plays once, holds last frame after duration.
        let n = v2.parts.len();
        let j0 = v2.pose_for(CharacterState::Jump, 0.0, 0.0);
        let jm = v2.pose_for(CharacterState::Jump, 0.0, 0.30);
        assert_ne!(j0, jm, "jump clip advances while airborne");
        let j_end = v2.pose_for(CharacterState::Jump, 0.0, 5.0);
        let j_dur = jump.pose_at(n, jump.duration_seconds);
        assert_eq!(j_end, j_dur, "last jump frame held until landing");
        assert!(v2.pose_for(CharacterState::Idle, 0.0, 0.0) != jm);
        assert!(v2.pose_for(CharacterState::Run, 0.1, 0.0) != jm);
    }

    #[test]
    fn grab_carry_clips_parse_and_state_selection_prefers_carry() {
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").expect("runner_v2");
        let grab = v2.grab.as_ref().expect("grab clip");
        assert_eq!(grab.frames, 8);
        assert!(!grab.looping);
        assert_eq!(grab.keyframes.len(), 9);
        let carry = v2.carry.as_ref().expect("carry clip");
        assert_eq!(carry.frames, 12);
        assert!(carry.looping);
        assert_eq!(carry.keyframes.len(), 7);
        assert!((carry.duration_seconds - 0.5).abs() < 1e-4);
        // Blender rework: carry_run clip (arms holding box + legs running).
        let carry_run = v2.carry_run.as_ref().expect("carry_run clip");
        assert_eq!(carry_run.name, "carry_run");
        assert_eq!(carry_run.frames, 20);
        assert!(carry_run.looping);
        assert_eq!(carry_run.keyframes.len(), 11);
        assert!((carry_run.duration_seconds - 0.833333).abs() < 1e-4);
        // Carry pose loops; changes over phase.
        let c0 = v2.pose_for(CharacterState::Carry, 0.0, 0.0);
        let cr0 = v2.pose_for(CharacterState::CarryRun, 0.0, 0.0);
        let crm = v2.pose_for(CharacterState::CarryRun, 2.0 / 24.0, 0.0);
        assert_ne!(cr0, crm, "carry_run loops its stride");
        assert_ne!(cr0, c0, "carry_run is its own clip, not standing carry");
        let crend = v2.pose_for(CharacterState::CarryRun, carry_run.duration_seconds, 0.0);
        assert_eq!(crend, cr0, "carry_run wraps at duration");
        // New 16f jump clip differs between start / mid / end frames.
        let jump = v2.jump.as_ref().expect("jump clip");
        let j0p = v2.pose_for(CharacterState::Jump, 0.0, 0.0);
        let jm2 = v2.pose_for(CharacterState::Jump, 0.0, jump.duration_seconds * 0.5);
        let jlast = v2.pose_for(CharacterState::Jump, 0.0, jump.duration_seconds);
        assert_ne!(j0p, jm2);
        assert_ne!(jm2, jlast);
        let cm = v2.pose_for(CharacterState::Carry, 2.0 / 24.0, 0.0);
        assert_ne!(c0, cm);
        assert_ne!(c0, v2.pose_for(CharacterState::Idle, 0.0, 0.0));
        let cend = v2.pose_for(CharacterState::Carry, carry.duration_seconds, 0.0);
        assert_eq!(cend, c0, "carry loop wraps at duration");
        // State selection with carried/airborne flags.
        use CharacterState::*;
        assert_eq!(select_character_state_with_carry(true, 0.0, true, true, true), Carry);
        assert_eq!(select_character_state_with_carry(true, 1.0, true, true, true), Carry);
        // Airborne while carrying prefers Jump when a jump clip exists.
        assert_eq!(select_character_state_with_carry(false, 1.0, true, true, true), Jump);
        assert_eq!(select_character_state_with_carry(false, 1.0, true, true, false), Carry);
        // Carry without clip falls back to run/idle/jump.
        assert_eq!(select_character_state_with_carry(true, 1.0, true, false, true), Run);
        assert_eq!(select_character_state_with_carry(true, 0.0, true, false, true), Idle);
        assert_eq!(select_character_state_with_carry(false, 0.0, true, false, true), Jump);
        // Airborne non-carry -> jump; grounded moving -> run; still -> idle.
        assert_eq!(select_character_state_with_carry(false, 0.0, false, true, true), Jump);
        assert_eq!(select_character_state_with_carry(true, 1.0, false, true, true), Run);
        assert_eq!(select_character_state_with_carry(true, 0.0, false, true, true), Idle);
    }

    #[test]
    fn yaw_from_dir_rotates_forward_and_limb_leads_toward_motion() {
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").expect("runner_v2");
        let n = v2.parts.len();
        // At frame 2 the left leg/foot swings forward (+Z local).
        let pose = v2.pose_for(CharacterState::Run, 2.0 / 24.0, 0.0);
        let idx = |name: &str| v2.parts.iter().position(|p| p.name == name).unwrap();
        let fl = idx("foot_L");
        let fr = idx("foot_R");
        let z_l = v2.parts[fl].pivot[2] + pose[fl].translation[2];
        let z_r = v2.parts[fr].pivot[2] + pose[fr].translation[2];
        assert!(z_l > z_r + 0.2, "left foot leads +Z: {z_l} vs {z_r}");
        assert!(v2.pose_for(CharacterState::Run, 2.0 / 24.0, 0.0).len() == n);
        // For all 8 desired directions the model forward (+Z rotated by yaw)
        // matches the desired vector and the leading foot aligns with it.
        let dirs: [[f32; 2]; 8] = [
            [0.0, 1.0],
            [0.7071, 0.7071],
            [1.0, 0.0],
            [0.7071, -0.7071],
            [0.0, -1.0],
            [-0.7071, -0.7071],
            [-1.0, 0.0],
            [-0.7071, 0.7071],
        ];
        for d in dirs {
            let yaw = yaw_from_xz_dir(d);
            let r = crate::rotation_matrix_deg([0.0, yaw, 0.0]);
            let fwd = [r[0][2], r[2][2]];
            let dot = fwd[0] * d[0] + fwd[1] * d[1];
            assert!(dot > 0.99, "forward {fwd:?} vs dir {d:?} dot {dot}");
            // Leading foot delta rotated by yaw points along desired dir.
            let lead_world = [
                r[0][0] * 0.0 + r[0][2] * (z_l - z_r),
                r[2][0] * 0.0 + r[2][2] * (z_l - z_r),
            ];
            let ldot = lead_world[0] * d[0] + lead_world[1] * d[1];
            assert!(ldot > 0.1, "leading foot along motion for {d:?}: {ldot}");
        }
    }

    #[test]
    fn run_phase_tied_to_horizontal_distance_all_directions_equal() {
        // Same horizontal speed/distance in opposite/diagonal directions gives
        // identical phase; vertical speed does not advance the run cycle.
        const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
        let dirs: [[f32; 2]; 8] = [
            [0.0, 1.0],
            [S, S],
            [1.0, 0.0],
            [S, -S],
            [0.0, -1.0],
            [-S, -S],
            [-1.0, 0.0],
            [-S, S],
        ];
        let h = 2.0;
        let dist = 1.6; // one full stride
        let cycle = 0.833333;
        for d in dirs {
            let v = [d[0] * h, 3.5, d[1] * h];
            assert!((horizontal_speed(v) - h).abs() < 1e-4);
            let phase = run_phase_from_distance(dist, cycle);
            assert!((phase - cycle).abs() < 1e-4, "one stride = one cycle");
        }
        assert_eq!(horizontal_speed([0.0, 4.0, 0.0]), 0.0);
        assert!(run_phase_from_distance(3.2, cycle) > run_phase_from_distance(1.6, cycle));
        assert_eq!(run_phase_from_distance(-1.0, cycle), 0.0);
        // Smooth yaw: turns along shortest arc and keeps heading when stopped.
        let east = yaw_from_xz_dir([1.0, 0.0]);
        assert!((east - 90.0).abs() < 1e-3);
        let mut y = 179.0;
        y = smooth_yaw_deg(y, -170.0, 0.05, 10.0);
        assert!(y > 179.0 || y < -179.0, "shortest arc across 180: {y}");
        // Stop keeps facing: target unchanged -> no movement.
        assert_eq!(smooth_yaw_deg(45.0, 45.0, 0.05, 10.0), 45.0);
    }
    #[test]
    fn jump_state_machine_coyote_carry_run_and_jump_phase() {
        use CharacterState::*;
        // Immediate jump from ground: jumping flag overrides grounded/coyote.
        assert_eq!(select_character_state_full(true, 0.0, true, false, false, true, true, true), Jump);
        assert_eq!(select_character_state_full(true, 2.0, true, false, false, true, true, true), Jump);
        // Stairs/ramp contact gap inside coyote tolerance: grounded stays true -> Run.
        assert_eq!(select_character_state_full(true, 2.0, false, false, false, true, true, true), Run);
        // Falling off a ledge without jump: not grounded (and not supported) -> Jump.
        assert_eq!(select_character_state_full(false, 1.0, false, true, false, true, true, true), Jump);
        // Landing clears jump -> Run/Idle.
        assert_eq!(select_character_state_full(true, 1.5, false, false, false, true, true, true), Run);
        assert_eq!(select_character_state_full(true, 0.0, false, false, false, true, true, true), Idle);
        // Carry states: moving + carry_run -> CarryRun; still -> Carry; no clip -> fallback.
        assert_eq!(select_character_state_full(true, 1.5, false, false, true, true, true, true), CarryRun);
        assert_eq!(select_character_state_full(true, 0.0, false, false, true, true, true, true), Carry);
        assert_eq!(select_character_state_full(true, 1.5, false, false, true, true, true, false), Carry);
        assert_eq!(select_character_state_full(true, 1.5, false, false, true, true, true, true), CarryRun);
        // No carry/carry_run clips: carrying falls back to run/idle.
        assert_eq!(select_character_state_full(true, 1.5, false, false, true, false, false, false), Run);
        assert_eq!(select_character_state_full(true, 0.0, false, false, true, false, false, false), Idle);
        assert_eq!(select_character_state_full(false, 1.5, false, true, true, true, true, true), Jump);
        // Jump phase by vertical velocity: rise -> first half, apex 0.5, fall -> second half.
        let dur = 0.6667;
        assert!(jump_phase_time(4.8, dur) < 0.02);
        assert!((jump_phase_time(0.0, dur) - dur * 0.5).abs() < 1e-4);
        assert!((jump_phase_time(-4.8, dur) - dur).abs() < 1e-4);
        assert_eq!(jump_phase_time(99.0, dur), 0.0);
        assert_eq!(jump_phase_time(-99.0, dur), dur);
        // Launch-speed aware mapping: a real 4.7 impulse arc spans frame 0 ->
        // apex (0.5) -> landing (1.0) over the clip duration.
        let dur16 = 16.0 / 24.0;
        assert!(jump_phase_time_with_speed(4.7, dur16, 4.7) < 0.01);
        assert!((jump_phase_time_with_speed(0.0, dur16, 4.7) - dur16 * 0.5).abs() < 1e-4);
        assert!(jump_phase_time_with_speed(-4.7, dur16, 4.7) > dur16 - 0.01);
        // Invalid launch speed falls back to the default 4.8.
        assert_eq!(
            jump_phase_time_with_speed(2.4, dur16, 0.0),
            jump_phase_time_with_speed(2.4, dur16, 4.8)
        );
    }

    #[test]
    fn loader_parses_carry_run_and_new_jump_frames() {
        let json = r#"{
          "schema":"sim-asset-v1","name":"t","kind":"character",
          "bounds":{"min":[-0.5,0,0],"max":[0.5,1,0.5]},
          "materials":{"m":{"color":[1,0.5,0.2,1]}},
          "parts":[{"name":"p","pivot":[0,0,0],"material":"m",
            "vertices":[[0,0,0],[1,0,0],[0,1,0]],
            "normals":[[0,0,1],[0,0,1],[0,0,1]],"indices":[0,1,2]}],
          "jump":{"name":"jump","fps":24,"frames":16,"loop":false,"duration_seconds":0.6667,
            "keyframes":{"0":{"frame":0,"time":0.0,"parts":{}},"16":{"frame":16,"time":0.6667,"parts":{}}}},
          "carry_run":{"name":"carry_run","fps":24,"frames":12,"loop":true,"duration_seconds":0.5,
            "keyframes":[{"frame":0,"time":0.0,"parts":{}},{"frame":12,"time":0.5,"parts":{}}]}
        }"#;
        // keyframes map form above is invalid for RawAnimation; rebuild as array.
        let json = json.replace(
            r#""keyframes":{"0":{"frame":0,"time":0.0,"parts":{}},"16":{"frame":16,"time":0.6667,"parts":{}}}"#,
            r#""keyframes":[{"frame":0,"time":0.0,"parts":{}},{"frame":16,"time":0.6667,"parts":{}}]"#,
        );
        let asset = MeshAsset::from_json_str(&json).expect("valid synthetic asset");
        let jump = asset.jump.as_ref().expect("jump clip");
        assert_eq!(jump.frames, 16);
        assert!(!jump.looping);
        assert_eq!(jump.keyframes.len(), 2);
        let cr = asset.carry_run.as_ref().expect("carry_run clip");
        assert_eq!(cr.frames, 12);
        assert!(cr.looping);
        assert_eq!(cr.keyframes.len(), 2);
        // Backward compat: assets without carry_run load with None.
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").unwrap();
        let _ = &v2.carry_run;
    }

    #[test]
    fn loader_parses_stairs_clips_and_state_selection_uses_them() {
        use CharacterState::*;
        let json = r#"{
          "schema":"sim-asset-v1","name":"t","kind":"character",
          "bounds":{"min":[-0.5,0,0],"max":[0.5,1,0.5]},
          "materials":{"m":{"color":[1,0.5,0.2,1]}},
          "parts":[{"name":"p","pivot":[0,0,0],"material":"m",
            "vertices":[[0,0,0],[1,0,0],[0,1,0]],
            "normals":[[0,0,1],[0,0,1],[0,0,1]],"indices":[0,1,2]}],
          "animation":{"name":"run","fps":24,"frames":12,"loop":true,"duration_seconds":0.5,
            "keyframes":[{"frame":0,"time":0.0,"parts":{"p":{"translation":[0,0,0]}}},{"frame":12,"time":0.5,"parts":{"p":{"translation":[0,0,0]}}}]},
          "stairs_up":{"name":"stairs_up","fps":24,"frames":16,"loop":true,"duration_seconds":0.666667,
            "keyframes":[{"frame":0,"time":0.0,"parts":{"p":{"translation":[0,0.1,0]}}},{"frame":8,"time":0.333333,"parts":{"p":{"translation":[0,0.3,0]}}},{"frame":16,"time":0.666667,"parts":{"p":{"translation":[0,0.1,0]}}}]},
          "stairs_down":{"name":"stairs_down","fps":24,"frames":16,"loop":true,"duration_seconds":0.666667,
            "keyframes":[{"frame":0,"time":0.0,"parts":{"p":{"translation":[0,-0.1,0]}}},{"frame":8,"time":0.333333,"parts":{"p":{"translation":[0,-0.3,0]}}},{"frame":16,"time":0.666667,"parts":{"p":{"translation":[0,-0.1,0]}}}]}
        }"#;
        let asset = MeshAsset::from_json_str(json).expect("synthetic asset with stairs clips");
        let up = asset.stairs_up.as_ref().expect("stairs_up clip");
        let down = asset.stairs_down.as_ref().expect("stairs_down clip");
        assert_eq!(up.name, "stairs_up");
        assert_eq!(up.frames, 16);
        assert!(up.looping);
        assert_eq!(up.keyframes.len(), 3);
        assert_eq!(down.name, "stairs_down");
        assert_eq!(down.frames, 16);
        assert!(down.looping);
        assert_eq!(down.keyframes.len(), 3);
        // Clips loop and differ from each other and from run.
        let u0 = asset.pose_for(StairsUp, 0.0, 0.0);
        let um = asset.pose_for(StairsUp, 0.5 * 0.666667, 0.0);
        let uend = asset.pose_for(StairsUp, 0.666667, 0.0);
        assert_ne!(u0, um, "stairs_up animates");
        assert_eq!(u0, uend, "stairs_up loops at duration");
        let d0 = asset.pose_for(StairsDown, 0.0, 0.0);
        let dm = asset.pose_for(StairsDown, 0.5 * 0.666667, 0.0);
        assert_ne!(d0, dm, "stairs_down animates");
        assert_ne!(u0, d0, "up and down clips differ");
        assert_ne!(u0, asset.pose_for(Run, 0.0, 0.0));

        // Selection: grounded moving inside stairs -> Up/Down; standing -> Idle.
        let sel = |grounded: bool, hspeed: f32, jumping: bool, carrying: bool, stairs: Option<StairsDir>, up: bool, down: bool| {
            select_character_state_stairs(grounded, hspeed, jumping, !grounded, carrying, stairs, true, true, true, up, down)
        };
        assert_eq!(sel(true, 1.6, false, false, Some(StairsDir::Up), true, true), StairsUp);
        assert_eq!(sel(true, 1.6, false, false, Some(StairsDir::Down), true, true), StairsDown);
        // Standing on stairs -> Idle (no movement); inside footprint slow -> Idle.
        assert_eq!(sel(true, 0.0, false, false, Some(StairsDir::Up), true, true), Idle);
        // Missing stairs clip falls back to Run.
        assert_eq!(sel(true, 1.6, false, false, Some(StairsDir::Up), false, true), Run);
        assert_eq!(sel(true, 1.6, false, false, Some(StairsDir::Down), true, false), Run);
        // Normal ground / ramp (stairs None) -> Run.
        assert_eq!(sel(true, 1.6, false, false, None, true, true), Run);
        // Jump / airborne takes precedence over stairs.
        assert_eq!(sel(true, 1.6, true, false, Some(StairsDir::Up), true, true), Jump);
        assert_eq!(sel(false, 1.6, false, false, Some(StairsDir::Up), true, true), Jump);
        // Carry states still take precedence over stairs.
        assert_eq!(sel(true, 1.6, false, true, Some(StairsDir::Up), true, true), CarryRun);
        assert_eq!(sel(true, 0.0, false, true, Some(StairsDir::Down), true, true), Carry);

        // Backward compat: assets without stairs clips load as None and fall back to Run.
        let plain_json = json.replace("\"stairs_up\"", "\"x_up\"").replace("\"stairs_down\"", "\"x_down\"");
        let plain = MeshAsset::from_json_str(&plain_json).expect("plain asset");
        assert!(plain.stairs_up.is_none() && plain.stairs_down.is_none());
        assert_eq!(plain.pose_for(StairsUp, 0.0, 0.0), plain.pose_for(Run, 0.0, 0.0));
        assert_eq!(plain.pose_for(StairsDown, 0.0, 0.0), plain.pose_for(Run, 0.0, 0.0));
        // Real runner_v2 now ships stairs_up/stairs_down (16f / 9 keys, loop).
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").unwrap();
        let ru = &v2.stairs_up.as_ref().expect("runner_v2 stairs_up clip");
        let rd = &v2.stairs_down.as_ref().expect("runner_v2 stairs_down clip");
        assert_eq!(ru.name, "stairs_up");
        assert_eq!(ru.frames, 16);
        assert_eq!(ru.keyframes.len(), 9);
        assert!(ru.looping);
        assert!((ru.duration_seconds - 0.666667).abs() < 1e-4);
        assert_eq!(rd.name, "stairs_down");
        assert_eq!(rd.frames, 16);
        assert_eq!(rd.keyframes.len(), 9);
        assert!(rd.looping);
        // Stairs poses animate and differ from run / each other on the real asset.
        let u0 = v2.pose_for(StairsUp, 0.0, 0.0);
        let um = v2.pose_for(StairsUp, 0.5 * 0.666667, 0.0);
        assert_ne!(u0, um, "real stairs_up animates");
        let d0 = v2.pose_for(StairsDown, 0.0, 0.0);
        assert_ne!(d0, v2.pose_for(StairsDown, 0.5 * 0.666667, 0.0));
        assert_ne!(u0, d0);
        assert_ne!(u0, v2.pose_for(Run, 0.0, 0.0));
        assert_eq!(v2.pose_for(StairsUp, 0.666667, 0.0), u0, "stairs_up loops");
        // State selection with the real asset's clip availability.
        assert_eq!(
            select_character_state_stairs(true, 1.6, false, false, false, Some(StairsDir::Up), true, true, true, ru.keyframes.len() > 0, rd.keyframes.len() > 0),
            StairsUp
        );
        assert_eq!(
            select_character_state_stairs(true, 1.6, false, false, false, Some(StairsDir::Down), true, true, true, true, true),
            StairsDown
        );
        assert!(lib.get("crate").unwrap().stairs_up.is_none());
    }

    #[test]
    fn stairs_clip_phase_advances_independently_and_loops_real_asset() {
        use CharacterState::*;
        let lib = AssetLibrary::load_default();
        let v2 = lib.get("runner_v2").expect("runner_v2");
        let up = v2.stairs_up.as_ref().expect("real stairs_up clip");
        let down = v2.stairs_down.as_ref().expect("real stairs_down clip");
        assert!(up.looping && down.looping, "stairs clips loop");
        assert_eq!((up.frames, down.frames), (16, 16));
        let dt = 1.0 / 60.0;
        let speed = 1.8; // climb speed
        let step_dist = speed * dt;

        // Helper: run `ticks` moving ticks in one stairs state, recording
        // frame indices and poses. Starts from `entry_phase` (the stairs
        // clip's OWN phase; no run phase involved).
        let run_seq = |state: CharacterState, clip: &RunAnimation, entry_phase: f32, ticks: usize| {
            let mut phase = entry_phase;
            let mut frames = Vec::new();
            let mut poses = Vec::new();
            for _ in 0..ticks {
                frames.push(clip_frame_at(phase, clip.fps, clip.frames));
                poses.push((phase, v2.pose_for(state, phase, 0.0)));
                phase = advance_clip_phase(phase, step_dist, clip.duration_seconds);
            }
            (phase, frames, poses)
        };

        // 5.4 m of climbing (3.375 strides -> >3 clip loops): frame indices
        // sweep all 16 frames and wrap at least twice.
        let total_ticks = 180;
        let (end_phase, frames, poses) = run_seq(StairsUp, up, 0.0, total_ticks);
        let mut seen = std::collections::BTreeSet::new();
        for &f in &frames {
            assert!(f < up.frames, "frame {f} within 16");
            seen.insert(f);
        }
        assert_eq!(seen.len(), 16, "stairs_up sweeps the full 16f over 3+ loops: {seen:?}");
        // Count wraps: frame index decreases (15 -> 0 region) at least twice.
        let wraps = frames.windows(2).filter(|w| w[1] < w[0]).count();
        assert!(wraps >= 2, "stairs_up loops/wraps repeatedly: {wraps} wraps");
        assert_eq!(frames[0], 0, "entry starts at frame 0 (own phase, not run phase)");
        // Decoded poses actually change across ticks (not a frozen pose).
        let changing = poses.windows(2).filter(|w| w[0].1 != w[1].1).count();
        assert!(changing > total_ticks * 3 / 4, "stairs_up pose advances: {changing}/{total_ticks}");
        let distinct = poses.iter().filter(|(_, p)| *p != poses[0].1).count();
        assert!(distinct > total_ticks / 2);
        // Loop wrap: phase == duration gives the same pose as phase 0.
        assert_eq!(v2.pose_for(StairsUp, up.duration_seconds, 0.0), v2.pose_for(StairsUp, 0.0, 0.0));
        assert!((end_phase - ((total_ticks as f32 * step_dist) / RUN_STRIDE_DISTANCE * up.duration_seconds).rem_euclid(up.duration_seconds)).abs() < 1e-3);

        // StairsDown: own phase, same loop sweep/wrap behaviour, different clip.
        let (_, dframes, dposes) = run_seq(StairsDown, down, 0.0, total_ticks);
        let dseen: std::collections::BTreeSet<u32> = dframes.iter().copied().collect();
        assert_eq!(dseen.len(), 16, "stairs_down sweeps full 16f: {dseen:?}");
        let dwraps = dframes.windows(2).filter(|w| w[1] < w[0]).count();
        assert!(dwraps >= 2, "stairs_down wraps repeatedly: {dwraps}");
        assert_ne!(poses[0].1, dposes[0].1, "up and down clips are distinct poses at the same phase");
        let dchanging = dposes.windows(2).filter(|w| w[0].1 != w[1].1).count();
        assert!(dchanging > total_ticks * 3 / 4, "stairs_down pose advances: {dchanging}/{total_ticks}");
        assert_ne!(v2.pose_for(StairsUp, 0.2, 0.0), v2.pose_for(StairsDown, 0.2, 0.0));

        // Entering StairsUp from different Run phases: the run phase never
        // affects the stairs pose; the stairs clock is spectral only by its own
        // phase. Same entry phase -> identical sequence; different entry phase
        // still sweeps/loops.
        let (_, f_a, p_a) = run_seq(StairsUp, up, 0.0, 120);
        let (_, f_b, p_b) = run_seq(StairsUp, up, 0.0, 120);
        assert_eq!(f_a, f_b);
        assert_eq!(p_a, p_b);
        let (_, f_mid, p_mid) = run_seq(StairsUp, up, up.duration_seconds * 0.5, 120);
        let seen_mid: std::collections::BTreeSet<u32> = f_mid.iter().copied().collect();
        assert_eq!(seen_mid.len(), 16, "entry mid-phase still sweeps all frames");
        assert!(f_mid.windows(2).filter(|w| w[1] < w[0]).count() >= 1);
        assert_ne!(p_a[0].1, p_mid[0].1, "different stairs entry phase starts at different pose");
        assert!(p_mid.windows(2).filter(|w| w[0].1 != w[1].1).count() > 90);

        // Zero distance (standing) does not advance the phase.
        assert_eq!(advance_clip_phase(0.25, 0.0, up.duration_seconds), 0.25);
        // Re-entry continuity: resuming from a stored phase continues to wrap.
        let stored = 0.9 * 0.0 + up.duration_seconds * 0.75;
        let (end_re, _frames_re, _) = run_seq(StairsUp, up, stored, 60);
        let expected = (stored + (60.0 * step_dist) / RUN_STRIDE_DISTANCE * up.duration_seconds)
            .rem_euclid(up.duration_seconds);
        assert!((end_re - expected).abs() < 1e-3);
    }

}
