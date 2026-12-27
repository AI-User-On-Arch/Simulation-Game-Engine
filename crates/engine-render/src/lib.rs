//! `engine-render`: wgpu renderer (Vulkan backend configured by the app) for 2D and 3D scenes.
//!
//! The crate owns all wgpu types. Callers use only the small engine-owned
//! interface (`Instance`, `Camera`, `ViewMode`, `SceneFrame`, `paint_scene`) plus
//! `wgpu_configuration` for the Vulkan-only adapter setup.

use std::borrow::Cow;
use std::mem::size_of;
use std::num::NonZeroU64;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::{
    CallbackResources, CallbackTrait, ScreenDescriptor, WgpuConfiguration, WgpuSetup,
    WgpuSetupCreateNew,
};
use glam::camera::rh::{proj::directx as proj, view};
use glam::{Mat4, Vec3, Vec4};
use wgpu::util::DeviceExt;

pub mod assets;
pub use assets::{
    AssetLibrary, AssetPartMesh, CharacterState, MeshAsset, PartInstance, RUN_STRIDE_DISTANCE,
    assets, build_character_instances, build_character_instances_state, build_prop_instances,
    build_prop_instances_arc, build_prop_instances_box_fit, build_prop_instances_fitted,
    build_prop_instances_ramp, character_moving,
    character_yaw_deg, horizontal_speed, run_animation_time, run_phase_from_distance,
    StairsDir, advance_clip_phase, clip_frame_at, jump_phase_time, jump_phase_time_with_speed,
    select_character_state,
    select_character_state_full, select_character_state_stairs, select_character_state_with_carry,
    smooth_yaw_deg, yaw_from_xz_dir,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_TARGET_DIM: u32 = 8192;

/// Background color in sRGB space (#14110E, the warm dark page background).
const CLEAR_COLOR_SRGB: [f32; 3] = [0.078, 0.067, 0.055];

/// Which projection/pipeline renders the current scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Perspective 3D viewport (instanced meshes, depth-tested).
    View3D,
    /// Orthographic top-down 2D schematic view (instanced quads).
    View2D,
}

/// Orbit camera for the 3D viewport. Controlled by the app (input handling).
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    /// Orbit pivot / pan centre in world space.
    pub target: [f32; 3],
    /// Independent 2D schematic view: XY centre and zoom factor (1 = default
    /// fixed ortho window, ±PAN_HALF_H vertically).
    pub pan_2d: [f32; 2],
    pub zoom_2d: f32,
    /// Dynamic upper orbit-distance limit (default [`Camera::MAX_DISTANCE`];
    /// raised for large worlds via [`Camera::set_world_extent`]).
    pub max_distance: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.65,
            pitch: 0.42,
            distance: 4.6,
            target: [0.0, 0.0, 0.0],
            pan_2d: [0.0, 0.0],
            zoom_2d: 1.0,
            max_distance: Self::MAX_DISTANCE,
        }
    }
}

impl Camera {
    /// 3/4 orbit camera framing a world-space AABB: target at the bounds
    /// center, slightly higher pitch (0.55 rad) and a modest distance scaled
    /// from the bounding radius (clamped to ~3.4–8 world units).
    pub fn framing_bounds(bounds_min: [f32; 3], bounds_max: [f32; 3]) -> Self {
        let target = [
            (bounds_min[0] + bounds_max[0]) * 0.5,
            (bounds_min[1] + bounds_max[1]) * 0.5,
            (bounds_min[2] + bounds_max[2]) * 0.5,
        ];
        let half = [
            (bounds_max[0] - bounds_min[0]) * 0.5,
            (bounds_max[1] - bounds_min[1]) * 0.5,
            (bounds_max[2] - bounds_min[2]) * 0.5,
        ];
        let radius = (half[0] * half[0] + half[1] * half[1] + half[2] * half[2])
            .sqrt()
            .max(0.75);
        let distance = (radius * 1.9).clamp(4.0, 14.0);
        Self {
            yaw: 0.65,
            pitch: 0.55,
            distance,
            target,
            pan_2d: [0.0, 0.0],
            zoom_2d: 1.0,
            max_distance: Self::MAX_DISTANCE,
        }
    }
}

/// One gentle follow step for the play-window camera target: exponential blend
/// toward `goal` (no lock — yaw/pitch/distance stay under user control).
pub fn follow_camera_target(current: [f32; 3], goal: [f32; 3], dt: f32) -> [f32; 3] {
    let k = 1.0 - (-dt.max(0.0) * 2.5).exp();
    [
        current[0] + (goal[0] - current[0]) * k,
        current[1] + (goal[1] - current[1]) * k,
        current[2] + (goal[2] - current[2]) * k,
    ]
}

/// A clickable sphere in world space, used by the picking helpers.
#[derive(Clone, Copy, Debug)]
pub struct PickTarget {
    pub position: [f32; 3],
    pub radius: f32,
}

impl PickTarget {
    pub fn new(position: [f32; 3], radius: f32) -> Self {
        Self { position, radius }
    }
}

const FOV_Y_DEGREES: f32 = 45.0;
const PAN_HALF_H: f32 = 1.25;

impl Camera {
    pub const MIN_DISTANCE: f32 = 1.2;
    pub const MAX_DISTANCE: f32 = 24.0;
    pub const MAX_PITCH: f32 = 1.45;

    /// Restore the default view.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Orbit around the target: drag right/left changes yaw, up/down changes pitch.
    pub fn orbit(&mut self, delta_px: [f32; 2]) {
        self.yaw -= delta_px[0] * 0.008;
        self.pitch = (self.pitch + delta_px[1] * 0.006).clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }

    /// Dynamic orbit-distance limit from the scenario world size: at least
    /// the classic [`Camera::MAX_DISTANCE`], raised to `half_extent * 5` so a
    /// 24/32-unit world can be framed completely (e.g. 80 for half_extent 16).
    pub fn set_world_extent(&mut self, half_extent: f32) {
        let h = if half_extent.is_finite() { half_extent.max(0.0) } else { 0.0 };
        self.max_distance = Self::MAX_DISTANCE.max(h * 5.0);
        self.distance = self.distance.clamp(Self::MIN_DISTANCE, self.max_distance);
    }

    /// Zoom in/out with a scroll wheel delta (positive scroll = closer).
    pub fn zoom(&mut self, scroll: f32) {
        self.distance = (self.distance * (-scroll * 0.0015).exp())
            .clamp(Self::MIN_DISTANCE, self.max_distance);
    }

    /// Pan the target in the camera plane; `delta_px` is the pointer drag in pixels
    /// (positive x = drag right, positive y = drag down) for a viewport of `viewport_height`.
    pub fn pan(&mut self, delta_px: [f32; 2], viewport_height: f32) {
        let (right, up) = self.basis();
        let world_per_px = 2.0 * self.distance * (FOV_Y_DEGREES.to_radians() * 0.5).tan()
            / viewport_height.max(1.0);
        let target = Vec3::from_array(self.target) - right * (delta_px[0] * world_per_px)
            + up * (delta_px[1] * world_per_px);
        self.target = target.to_array();
    }

    /// Pan the 2D schematic view in the XY plane (camera centre = pan_2d).
    pub fn pan_2d(&mut self, delta_px: [f32; 2], viewport_height: f32) {
        let wpp = 2.0 * self.half_height_2d() / viewport_height.max(1.0);
        self.pan_2d[0] -= delta_px[0] * wpp;
        self.pan_2d[1] -= delta_px[1] * wpp;
    }

    /// Zoom the 2D schematic view (positive scroll = closer); independent of
    /// the 3D camera distance.
    pub fn zoom_2d(&mut self, scroll: f32) {
        self.zoom_2d = (self.zoom_2d * (scroll * 0.0015).exp()).clamp(0.05, 8.0);
    }

    pub fn half_height_2d(&self) -> f32 {
        PAN_HALF_H / self.zoom_2d.clamp(0.05, 8.0)
    }

    /// Frame the 2D XZ floor plan to cover `half_extent` (with margin) around
    /// the world origin; 3D camera fields are left untouched.
    pub fn frame_2d_world(&mut self, half_extent: f32) {
        let h = half_extent.max(1.0) * 1.12;
        self.pan_2d = [0.0, 0.0];
        self.zoom_2d = (PAN_HALF_H / h).clamp(0.05, 8.0);
    }

    /// Camera basis: (right, up) unit vectors in world space.
    fn basis(&self) -> (Vec3, Vec3) {
        let eye = self.eye();
        let target = Vec3::from_array(self.target);
        let forward = (target - eye).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        (right, up)
    }

    /// World-space camera eye position (same value used by the renderer).
    pub fn eye_position(&self) -> [f32; 3] {
        self.eye().to_array()
    }

    fn eye(&self) -> Vec3 {
        let cp = self.pitch.cos();
        let dir = Vec3::new(self.yaw.cos() * cp, self.pitch.sin(), self.yaw.sin() * cp);
        Vec3::from_array(self.target) + dir * self.distance
    }

    fn view_proj_3d(&self, aspect: f32) -> Mat4 {
        let view_matrix = view::look_at_mat4(self.eye(), Vec3::from_array(self.target), Vec3::Y);
        // wgpu/WebGPU clip space: Z in [0, 1], Y up -> DirectX-style projection.
        let projection =
            proj::perspective(FOV_Y_DEGREES.to_radians(), aspect.max(0.01), 0.05, 100.0);
        projection * view_matrix
    }

    /// Top-down XZ floor plan: world X -> screen right, world Z -> screen
    /// down (north = -Z up), Y used only for depth ordering (higher = on top).
    fn view_proj_2d(&self, aspect: f32) -> Mat4 {
        let half_h = self.half_height_2d();
        let half_w = half_h * aspect.max(0.01);
        // clip.x = (x - pan_x) / half_w
        // clip.y = (pan_z - z) / half_h
        // clip.z = 0.5 - y * 0.001 (higher surfaces closer under depth Less)
        Mat4::from_cols(
            Vec4::new(1.0 / half_w, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, -0.001, 0.0),
            Vec4::new(0.0, -1.0 / half_h, 0.0, 0.0),
            Vec4::new(
                -self.pan_2d[0] / half_w,
                self.pan_2d[1] / half_h,
                0.5,
                1.0,
            ),
        )
    }

    /// Screen-space direction vectors (x right, y down, normalised to length
    /// 1; `[0,0]` when an axis points straight along the view direction) for
    /// the world +X/+Y/+Z axes projected through the camera rotation only (no
    /// translation). 2D schematic: X right, Y up, Z points out of screen
    /// (`[0,0]` indicator).
    pub fn axis_gizmo_vectors(&self, mode: ViewMode) -> [[f32; 2]; 3] {
        match mode {
            ViewMode::View2D => {
                // Top-down floor plan: +X right, +Y is out-of-plan, +Z down.
                [[1.0, 0.0], [0.0, 0.0], [0.0, 1.0]]
            }
            ViewMode::View3D => {
                let eye = self.eye();
                let forward = (Vec3::from_array(self.target) - eye).normalize_or_zero();
                let right = forward.cross(Vec3::Y).normalize_or_zero();
                let up = right.cross(forward).normalize_or_zero();
                let proj = |a: Vec3| -> [f32; 2] {
                    let x = a.dot(right);
                    let y = -a.dot(up);
                    let len = (x * x + y * y).sqrt();
                    if len > 1e-4 { [x / len, y / len] } else { [0.0, 0.0] }
                };
                [proj(Vec3::X), proj(Vec3::Y), proj(Vec3::Z)]
            }
        }
    }

    fn view_proj(&self, mode: ViewMode, aspect: f32) -> Mat4 {
        match mode {
            ViewMode::View3D => self.view_proj_3d(aspect),
            ViewMode::View2D => self.view_proj_2d(aspect),
        }
    }

    /// Project a world position into normalised viewport coordinates:
    /// `[0, 0]` = top-left, `[1, 1]` = bottom-right. Returns `None` behind the camera.
    pub fn project(&self, mode: ViewMode, aspect: f32, position: [f32; 3]) -> Option<[f32; 2]> {
        let clip =
            self.view_proj(mode, aspect) * Vec4::new(position[0], position[1], position[2], 1.0);
        if clip.w <= 1.0e-6 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if ndc.z < 0.0 || ndc.z > 1.0 {
            return None;
        }
        Some([ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5])
    }

    /// World-space ray for a normalised 3D viewport cursor (`[0, 0]` top-left).
    /// Returns `(origin, direction)` with a unit direction.
    pub fn ray_3d(&self, aspect: f32, cursor: [f32; 2]) -> Option<([f32; 3], [f32; 3])> {
        let inv = self.view_proj_3d(aspect).inverse();
        let ndc = glam::Vec2::new(cursor[0] * 2.0 - 1.0, 1.0 - cursor[1] * 2.0);
        let near4 = inv * Vec4::new(ndc.x, ndc.y, 0.0, 1.0);
        let far4 = inv * Vec4::new(ndc.x, ndc.y, 1.0, 1.0);
        if near4.w.abs() < 1.0e-8 || far4.w.abs() < 1.0e-8 {
            return None;
        }
        let origin = near4.truncate() / near4.w;
        let far = far4.truncate() / far4.w;
        let dir = (far - origin).normalize_or_zero();
        if dir.length_squared() < 0.5 {
            return None;
        }
        Some((origin.to_array(), dir.to_array()))
    }

    /// Intersect the 3D cursor ray with a horizontal drag plane `y = plane_y`.
    /// Returns `None` when the ray is parallel to the plane or points away.
    pub fn hit_horizontal_plane(
        &self,
        aspect: f32,
        cursor: [f32; 2],
        plane_y: f32,
    ) -> Option<[f32; 3]> {
        let (origin, dir) = self.ray_3d(aspect, cursor)?;
        if dir[1].abs() < 1.0e-5 {
            return None;
        }
        let t = (plane_y - origin[1]) / dir[1];
        if t < 0.0 {
            return None;
        }
        Some([
            origin[0] + dir[0] * t,
            plane_y,
            origin[2] + dir[2] * t,
        ])
    }

    /// Cursor position on the 2D XZ floor plan at elevation `y` (world
    /// coordinates `[x, y, z]`).
    pub fn cursor_to_world_2d(&self, aspect: f32, cursor: [f32; 2], y: f32) -> [f32; 3] {
        let half_h = self.half_height_2d();
        let half_w = half_h * aspect.max(0.01);
        let wx = self.pan_2d[0] + (cursor[0] * 2.0 - 1.0) * half_w;
        let wz = self.pan_2d[1] + (cursor[1] * 2.0 - 1.0) * half_h;
        [wx, y, wz]
    }

    /// Pick the nearest target under a cursor in the 3D perspective view.
    /// `cursor` is in normalised viewport coordinates (`[0, 0]` top-left).
    pub fn pick_3d(&self, aspect: f32, cursor: [f32; 2], targets: &[PickTarget]) -> Option<usize> {
        let (origin, dir) = self.ray_3d(aspect, cursor)?;
        let origin = Vec3::from_array(origin);
        let dir = Vec3::from_array(dir);
        let mut best: Option<(usize, f32)> = None;
        for (index, target) in targets.iter().enumerate() {
            let oc = Vec3::from_array(target.position) - origin;
            let t = oc.dot(dir);
            let closest_sq = oc.length_squared() - t * t;
            let r2 = target.radius.max(1.0e-4).powi(2);
            if closest_sq > r2 {
                continue;
            }
            let half_chord = (r2 - closest_sq).max(0.0).sqrt();
            let t_hit = if t - half_chord >= 0.0 {
                t - half_chord
            } else if t + half_chord >= 0.0 {
                t + half_chord
            } else {
                continue;
            };
            if best.is_none_or(|(_, best_t)| t_hit < best_t) {
                best = Some((index, t_hit));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Pick a target in the 2D top-down XZ view (XZ distance, Y ignored).
    pub fn pick_2d(&self, aspect: f32, cursor: [f32; 2], targets: &[PickTarget]) -> Option<usize> {
        let world = self.cursor_to_world_2d(aspect, cursor, 0.0);
        let (wx, wz) = (world[0], world[2]);
        let mut best: Option<(usize, f32)> = None;
        for (index, target) in targets.iter().enumerate() {
            let dx = target.position[0] - wx;
            let dz = target.position[2] - wz;
            let dist_sq = dx * dx + dz * dz;
            let r = target.radius.max(1.0e-4);
            if dist_sq <= r * r && best.is_none_or(|(_, best_d)| dist_sq < best_d) {
                best = Some((index, dist_sq));
            }
        }
        best.map(|(index, _)| index)
    }
}

/// Primitive shape drawn for an instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Box,
    Sphere,
    Octahedron,
    Cylinder,
    Cone,
    Capsule,
    Torus,
    Icosahedron,
    Dodecahedron,
    Pyramid,
}

pub const SHAPE_COUNT: usize = 10;

impl Shape {
    pub fn all() -> [Shape; SHAPE_COUNT] {
        [
            Shape::Box,
            Shape::Sphere,
            Shape::Octahedron,
            Shape::Cylinder,
            Shape::Cone,
            Shape::Capsule,
            Shape::Torus,
            Shape::Icosahedron,
            Shape::Dodecahedron,
            Shape::Pyramid,
        ]
    }

    fn code(self) -> u32 {
        match self {
            Shape::Box => 0,
            Shape::Sphere => 1,
            Shape::Octahedron => 2,
            Shape::Cylinder => 3,
            Shape::Cone => 4,
            Shape::Capsule => 5,
            Shape::Torus => 6,
            Shape::Icosahedron => 7,
            Shape::Dodecahedron => 8,
            Shape::Pyramid => 9,
        }
    }

    fn from_code(code: u32) -> Self {
        match code {
            1 => Shape::Sphere,
            2 => Shape::Octahedron,
            3 => Shape::Cylinder,
            4 => Shape::Cone,
            5 => Shape::Capsule,
            6 => Shape::Torus,
            7 => Shape::Icosahedron,
            8 => Shape::Dodecahedron,
            9 => Shape::Pyramid,
            _ => Shape::Box,
        }
    }
}

/// One renderable item. Colors are in sRGB (converted to linear if the target expects it).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Instance {
    pub position: [f32; 3],
    /// 3D: half-extent / radius of the shape; 2D: base half-size of the quad.
    pub scale: f32,
    pub color: [f32; 4],
    /// Visual-only Euler rotation in degrees (X, Y, Z; applied Z*Y*X).
    pub rotation: [f32; 3],
    /// One of the `Shape` codes (box/sphere/octahedron/...).
    pub shape: u32,
}

impl Instance {
    pub fn new(position: [f32; 3], scale: f32, color: [f32; 4]) -> Self {
        Self::with_shape(position, scale, color, Shape::Box)
    }

    pub fn with_shape(position: [f32; 3], scale: f32, color: [f32; 4], shape: Shape) -> Self {
        Self::with_shape_rotation(position, scale, color, shape, [0.0; 3])
    }

    pub fn with_shape_rotation(
        position: [f32; 3],
        scale: f32,
        color: [f32; 4],
        shape: Shape,
        rotation: [f32; 3],
    ) -> Self {
        Self {
            position,
            scale,
            color,
            rotation,
            shape: shape.code(),
        }
    }

    pub fn shape(&self) -> Shape {
        Shape::from_code(self.shape)
    }
}

/// Euler XYZ rotation matrix (degrees), matching the scene3d vertex shader
/// (`R = Rz * Ry * Rx`, column vectors). Returns rows `[r0, r1, r2]`.
pub fn rotation_matrix_deg(deg: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = deg[0].to_radians().sin_cos();
    let (sy, cy) = deg[1].to_radians().sin_cos();
    let (sz, cz) = deg[2].to_radians().sin_cos();
    // Columns of Rz*Ry*Rx applied to a vector:
    let m00 = cz * cy;
    let m01 = cz * sy * sx - sz * cx;
    let m02 = cz * sy * cx + sz * sx;
    let m10 = sz * cy;
    let m11 = sz * sy * sx + cz * cx;
    let m12 = sz * sy * cx - cz * sx;
    let m20 = -sy;
    let m21 = cy * sx;
    let m22 = cy * cx;
    [[m00, m01, m02], [m10, m11, m12], [m20, m21, m22]]
}

/// Everything the renderer needs for one frame of the scene viewport.
#[derive(Clone)]
pub struct SceneFrame {
    pub instances: Arc<[Instance]>,
    /// Arbitrary-part asset meshes (runner character, crate prop) drawn with
    /// per-part model matrices and material colors.
    pub parts: Arc<[PartInstance]>,
    pub mode: ViewMode,
    pub camera: Camera,
    /// Scenario world half-extent (grid spans ±half_extent on the floor plane).
    pub half_extent: f32,
}

/// GPU-side part instance: model matrix columns + final color.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PartGpu {
    model: [[f32; 4]; 4],
    color: [f32; 4],
}

fn part_gpu_from_instance(p: &PartInstance, srgb: bool) -> PartGpu {
    let m = p.model;
    let mut color = p.color;
    if srgb {
        color[0] = srgb_to_linear(color[0]);
        color[1] = srgb_to_linear(color[1]);
        color[2] = srgb_to_linear(color[2]);
    }
    PartGpu {
        model: [
            [m[0], m[1], m[2], m[3]],
            [m[4], m[5], m[6], m[7]],
            [m[8], m[9], m[10], m[11]],
            [m[12], m[13], m[14], m[15]],
        ],
        color,
    }
}

/// Subtle world-space ground grid anchored to a fixed world lattice. The grid
/// covers a radius large enough to include the whole camera far plane around
/// the camera target, so every visible floor point always has grid lines
/// regardless of yaw/pitch/zoom/pan. Lines never shift with the camera.
const GRID_COLOR_SRGB: [f32; 4] = [0.27, 0.23, 0.18, 1.0];
const GRID_COARSE_SRGB: [f32; 4] = [0.36, 0.31, 0.25, 1.0];
const GRID_AXIS_X_SRGB: [f32; 4] = [0.78, 0.30, 0.28, 1.0];
const GRID_AXIS_Z_SRGB: [f32; 4] = [0.62, 0.50, 0.78, 1.0];
#[allow(dead_code)]
const GRID_FAR_PLANE: f32 = 100.0;
const GRID_2D_SPACING: f32 = 0.25;

/// Fixed world-space fine cell size (depends only on scenario extent, never on
/// camera pose, so lattice lines stay put while orbiting/zooming/panning).
pub fn grid_spacing(half_extent: f32) -> f32 {
    (half_extent * 0.5).clamp(1.0, 4.0)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

fn grid_2d_bounds_view(aspect: f32, pan: [f32; 2], zoom: f32) -> (f32, f32, f32, f32) {
    let half_h = PAN_HALF_H / zoom.clamp(0.05, 8.0) * 1.15;
    let half_w = half_h * aspect.max(0.01);
    let s = GRID_2D_SPACING;
    (
        ((pan[0] - half_w) / s).floor() * s,
        ((pan[0] + half_w) / s).ceil() * s,
        ((pan[1] - half_h) / s).floor() * s,
        ((pan[1] + half_h) / s).ceil() * s,
    )
}

#[allow(dead_code)]
fn grid_2d_bounds(aspect: f32) -> (f32, f32, f32, f32) {
    grid_2d_bounds_view(aspect, [0.0; 2], 1.0)
}

#[allow(dead_code)]
fn grid_2d_vertices(aspect: f32, linear: bool) -> Vec<LineVertex> {
    grid_2d_vertices_view(aspect, [0.0; 2], 1.0, linear)
}

fn grid_2d_vertices_view(
    aspect: f32,
    pan: [f32; 2],
    zoom: f32,
    linear: bool,
) -> Vec<LineVertex> {
    let (min_x, max_x, min_y, max_y) = grid_2d_bounds_view(aspect, pan, zoom);
    let spacing = GRID_2D_SPACING;
    let convert = |c: [f32; 4]| -> [f32; 4] {
        if linear {
            [
                srgb_to_linear(c[0]),
                srgb_to_linear(c[1]),
                srgb_to_linear(c[2]),
                c[3],
            ]
        } else {
            c
        }
    };
    let fine = convert(GRID_COLOR_SRGB);
    let coarse = convert(GRID_COARSE_SRGB);
    let axis_x = convert(GRID_AXIS_X_SRGB);
    let axis_y = convert(GRID_AXIS_Z_SRGB);
    let mut verts = Vec::new();
    let kx0 = (min_x / spacing).round() as i64;
    let kx1 = (max_x / spacing).round() as i64;
    for k in kx0..=kx1 {
        if k == 0 {
            continue;
        }
        let x = k as f32 * spacing;
        let color = if k % 8 == 0 { coarse } else { fine };
        verts.push(LineVertex {
            position: [x, 0.0, min_y],
            color,
        });
        verts.push(LineVertex {
            position: [x, 0.0, max_y],
            color,
        });
    }
    let ky0 = (min_y / spacing).round() as i64;
    let ky1 = (max_y / spacing).round() as i64;
    for k in ky0..=ky1 {
        if k == 0 {
            continue;
        }
        let z = k as f32 * spacing;
        let color = if k % 8 == 0 { coarse } else { fine };
        verts.push(LineVertex {
            position: [min_x, 0.0, z],
            color,
        });
        verts.push(LineVertex {
            position: [max_x, 0.0, z],
            color,
        });
    }
    verts.push(LineVertex {
        position: [min_x, 0.0, 0.0],
        color: axis_x,
    });
    verts.push(LineVertex {
        position: [max_x, 0.0, 0.0],
        color: axis_x,
    });
    verts.push(LineVertex {
        position: [0.0, 0.0, min_y],
        color: axis_y,
    });
    verts.push(LineVertex {
        position: [0.0, 0.0, max_y],
        color: axis_y,
    });
    verts
}

/// World-box wireframe edges (12 segments) for the simulation bounds.
pub fn world_bounds_edges(half_extent: f32) -> Vec<([f32; 3], [f32; 3])> {
    let h = half_extent.max(0.0);
    let corners: [[f32; 3]; 8] = [
        [-h, -h, -h],
        [h, -h, -h],
        [h, -h, h],
        [-h, -h, h],
        [-h, h, -h],
        [h, h, -h],
        [h, h, h],
        [-h, h, h],
    ];
    const EDGES: [(usize, usize); 12] = [
        (0, 1), (1, 2), (2, 3), (3, 0),
        (4, 5), (5, 6), (6, 7), (7, 4),
        (0, 4), (1, 5), (2, 6), (3, 7),
    ];
    EDGES.iter().map(|&(a, b)| (corners[a], corners[b])).collect()
}

/// 2D view bounds rectangle corners (counter-clockwise, XY plane).
pub fn world_bounds_rect_2d(half_extent: f32) -> [[f32; 2]; 4] {
    let h = half_extent.max(0.0);
    [[-h, -h], [h, -h], [h, h], [-h, h]]
}

fn bounds_vertices() -> Vec<LineVertex> {
    let color = [0.71, 0.55, 0.96, 0.62];
    let edges = world_bounds_edges(1.0);
    let mut out = Vec::with_capacity(24);
    for (a, b) in edges {
        out.push(LineVertex {
            position: a,
            color,
        });
        out.push(LineVertex {
            position: b,
            color,
        });
    }
    out
}

/// Add a custom scene viewport to an egui painter (e.g. inside a CentralPanel).
///
/// The renderer draws the scene into its own offscreen target (with depth) during
/// egui's prepare phase, then blits it into the callback rectangle during paint.
pub fn paint_scene(
    painter: &egui::Painter,
    rect: egui::Rect,
    render_state: &egui_wgpu::RenderState,
    frame: SceneFrame,
) {
    let callback = SceneCallback {
        frame,
        target_format: render_state.target_format,
    };
    painter.add(egui::Shape::Callback(
        egui_wgpu::Callback::new_paint_callback(rect, callback),
    ));
}

/// wgpu configuration used by the app: Vulkan backend only, high-performance adapter.
pub fn wgpu_configuration() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::VULKAN;
    setup.power_preference = wgpu::PowerPreference::HighPerformance;
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

// --- Internal wgpu implementation -----------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    /// `[fade_start, fade_end, 0, 0]` (distance from camera eye).
    grid: [f32; 4],
    /// Camera eye position for the distance fade.
    eye: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CubeVertex {
    position: [f32; 3],
    normal: [f32; 3],
}

const CUBE_VERTICES: [CubeVertex; 36] = [
    // +X
    v([1.0, -1.0, -1.0], [1.0, 0.0, 0.0]),
    v([1.0, 1.0, -1.0], [1.0, 0.0, 0.0]),
    v([1.0, 1.0, 1.0], [1.0, 0.0, 0.0]),
    v([1.0, -1.0, -1.0], [1.0, 0.0, 0.0]),
    v([1.0, 1.0, 1.0], [1.0, 0.0, 0.0]),
    v([1.0, -1.0, 1.0], [1.0, 0.0, 0.0]),
    // -X
    v([-1.0, -1.0, -1.0], [-1.0, 0.0, 0.0]),
    v([-1.0, -1.0, 1.0], [-1.0, 0.0, 0.0]),
    v([-1.0, 1.0, 1.0], [-1.0, 0.0, 0.0]),
    v([-1.0, -1.0, -1.0], [-1.0, 0.0, 0.0]),
    v([-1.0, 1.0, 1.0], [-1.0, 0.0, 0.0]),
    v([-1.0, 1.0, -1.0], [-1.0, 0.0, 0.0]),
    // +Y
    v([-1.0, 1.0, -1.0], [0.0, 1.0, 0.0]),
    v([-1.0, 1.0, 1.0], [0.0, 1.0, 0.0]),
    v([1.0, 1.0, 1.0], [0.0, 1.0, 0.0]),
    v([-1.0, 1.0, -1.0], [0.0, 1.0, 0.0]),
    v([1.0, 1.0, 1.0], [0.0, 1.0, 0.0]),
    v([1.0, 1.0, -1.0], [0.0, 1.0, 0.0]),
    // -Y
    v([-1.0, -1.0, -1.0], [0.0, -1.0, 0.0]),
    v([1.0, -1.0, -1.0], [0.0, -1.0, 0.0]),
    v([1.0, -1.0, 1.0], [0.0, -1.0, 0.0]),
    v([-1.0, -1.0, -1.0], [0.0, -1.0, 0.0]),
    v([1.0, -1.0, 1.0], [0.0, -1.0, 0.0]),
    v([-1.0, -1.0, 1.0], [0.0, -1.0, 0.0]),
    // +Z
    v([-1.0, -1.0, 1.0], [0.0, 0.0, 1.0]),
    v([1.0, -1.0, 1.0], [0.0, 0.0, 1.0]),
    v([1.0, 1.0, 1.0], [0.0, 0.0, 1.0]),
    v([-1.0, -1.0, 1.0], [0.0, 0.0, 1.0]),
    v([1.0, 1.0, 1.0], [0.0, 0.0, 1.0]),
    v([-1.0, 1.0, 1.0], [0.0, 0.0, 1.0]),
    // -Z
    v([-1.0, -1.0, -1.0], [0.0, 0.0, -1.0]),
    v([-1.0, 1.0, -1.0], [0.0, 0.0, -1.0]),
    v([1.0, 1.0, -1.0], [0.0, 0.0, -1.0]),
    v([-1.0, -1.0, -1.0], [0.0, 0.0, -1.0]),
    v([1.0, 1.0, -1.0], [0.0, 0.0, -1.0]),
    v([1.0, -1.0, -1.0], [0.0, 0.0, -1.0]),
];

const fn v(position: [f32; 3], normal: [f32; 3]) -> CubeVertex {
    CubeVertex { position, normal }
}

fn norm3(p: [f32; 3]) -> [f32; 3] {
    let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    if len > 1.0e-6 {
        [p[0] / len, p[1] / len, p[2] / len]
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// Low-poly UV sphere (unit radius) for instanced physics bodies.
fn sphere_vertices(lon: usize, lat: usize) -> Vec<CubeVertex> {
    let lon = lon.max(3);
    let lat = lat.max(2);
    let point = |iy: usize, ix: usize| -> [f32; 3] {
        let phi = -std::f32::consts::FRAC_PI_2
            + std::f32::consts::PI * iy as f32 / lat as f32;
        let theta = std::f32::consts::TAU * ix as f32 / lon as f32;
        let cp = phi.cos();
        [cp * theta.cos(), phi.sin(), cp * theta.sin()]
    };
    let mut out = Vec::with_capacity(lon * lat * 6);
    for iy in 0..lat {
        for ix in 0..lon {
            let a = point(iy, ix);
            let b = point(iy + 1, ix);
            let c = point(iy + 1, ix + 1);
            let d = point(iy, ix + 1);
            for p in [a, b, c, a, c, d] {
                out.push(CubeVertex {
                    position: p,
                    normal: p,
                });
            }
        }
    }
    out
}

/// Unit-radius octahedron for bounce particles.
fn octahedron_vertices() -> Vec<CubeVertex> {
    let pts: [[f32; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let faces: [(usize, usize, usize); 8] = [
        (0, 2, 4),
        (4, 2, 1),
        (1, 2, 5),
        (5, 2, 0),
        (0, 4, 3),
        (4, 1, 3),
        (1, 5, 3),
        (5, 0, 3),
    ];
    let mut out = Vec::with_capacity(24);
    for (ia, ib, ic) in faces {
        let (a, b, c) = (pts[ia], pts[ib], pts[ic]);
        let normal = norm3([
            a[0] + b[0] + c[0],
            a[1] + b[1] + c[1],
            a[2] + b[2] + c[2],
        ]);
        for p in [a, b, c] {
            out.push(CubeVertex {
                position: p,
                normal,
            });
        }
    }
    out
}

fn tri_with_normal(out: &mut Vec<CubeVertex>, a: [f32; 3], b: [f32; 3], c: [f32; 3], n: [f32; 3]) {
    let n = norm3(n);
    for p in [a, b, c] {
        out.push(CubeVertex {
            position: p,
            normal: n,
        });
    }
}

fn face_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3], center: [f32; 3]) -> [f32; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let mut n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let mid = [
        (a[0] + b[0] + c[0]) / 3.0 - center[0],
        (a[1] + b[1] + c[1]) / 3.0 - center[1],
        (a[2] + b[2] + c[2]) / 3.0 - center[2],
    ];
    if n[0] * mid[0] + n[1] * mid[1] + n[2] * mid[2] < 0.0 {
        n = [-n[0], -n[1], -n[2]];
    }
    norm3(n)
}

fn cylinder_vertices(segments: usize) -> Vec<CubeVertex> {
    let segments = segments.max(6);
    let mut out = Vec::new();
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let n0 = [a0.cos(), 0.0, a0.sin()];
        let n1 = [a1.cos(), 0.0, a1.sin()];
        let top0 = [n0[0], 1.0, n0[2]];
        let top1 = [n1[0], 1.0, n1[2]];
        let bot0 = [n0[0], -1.0, n0[2]];
        let bot1 = [n1[0], -1.0, n1[2]];
        // Side quad (two triangles with per-vertex smooth radial normals).
        for (p, n) in [(bot0, n0), (bot1, n1), (top1, n1), (bot0, n0), (top1, n1), (top0, n0)] {
            out.push(CubeVertex { position: p, normal: n });
        }
        tri_with_normal(&mut out, [0.0, 1.0, 0.0], [n0[0], 1.0, n0[2]], [n1[0], 1.0, n1[2]], [0.0, 1.0, 0.0]);
        tri_with_normal(&mut out, [0.0, -1.0, 0.0], [n1[0], -1.0, n1[2]], [n0[0], -1.0, n0[2]], [0.0, -1.0, 0.0]);
    }
    out
}

fn cone_vertices(segments: usize) -> Vec<CubeVertex> {
    let segments = segments.max(6);
    let mut out = Vec::new();
    let apex = [0.0, 1.0, 0.0];
    let center = [0.0, -0.3, 0.0];
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let p0 = [a0.cos(), -1.0, a0.sin()];
        let p1 = [a1.cos(), -1.0, a1.sin()];
        let n = face_normal(p0, p1, apex, center);
        tri_with_normal(&mut out, p0, p1, apex, n);
        tri_with_normal(&mut out, [0.0, -1.0, 0.0], p1, p0, [0.0, -1.0, 0.0]);
    }
    out
}

fn capsule_vertices(segments: usize, rings: usize) -> Vec<CubeVertex> {
    let segments = segments.max(8);
    let rings = rings.max(2);
    let r = 0.65f32;
    let half_cyl = 1.0 - r;
    let mut out = Vec::new();
    let point = |ring: usize, seg: usize, sign: f32| -> ([f32; 3], [f32; 3]) {
        let phi = std::f32::consts::FRAC_PI_2 * (1.0 - ring as f32 / rings as f32);
        let theta = std::f32::consts::TAU * seg as f32 / segments as f32;
        let n = [phi.cos() * theta.cos(), sign * phi.sin(), phi.cos() * theta.sin()];
        let p = [
            n[0] * r,
            sign * (half_cyl + phi.sin() * r),
            n[2] * r,
        ];
        (p, n)
    };
    // Cylinder middle band.
    for i in 0..segments {
        let a0 = std::f32::consts::TAU * i as f32 / segments as f32;
        let a1 = std::f32::consts::TAU * (i + 1) as f32 / segments as f32;
        let n0 = [a0.cos(), 0.0, a0.sin()];
        let n1 = [a1.cos(), 0.0, a1.sin()];
        let bot0 = [n0[0] * r, -half_cyl, n0[2] * r];
        let bot1 = [n1[0] * r, -half_cyl, n1[2] * r];
        let top0 = [n0[0] * r, half_cyl, n0[2] * r];
        let top1 = [n1[0] * r, half_cyl, n1[2] * r];
        for (p, n) in [(bot0, n0), (bot1, n1), (top1, n1), (bot0, n0), (top1, n1), (top0, n0)] {
            out.push(CubeVertex { position: p, normal: n });
        }
    }
    for sign in [1.0f32, -1.0] {
        for ring in 0..rings {
            for i in 0..segments {
                let (p00, n00) = point(ring, i, sign);
                let (p01, n01) = point(ring, i + 1, sign);
                let (p10, n10) = point(ring + 1, i, sign);
                let (p11, n11) = point(ring + 1, i + 1, sign);
                if sign > 0.0 {
                    for (p, n) in [(p00, n00), (p01, n01), (p11, n11), (p00, n00), (p11, n11), (p10, n10)] {
                        out.push(CubeVertex { position: p, normal: n });
                    }
                } else {
                    for (p, n) in [(p00, n00), (p11, n11), (p01, n01), (p00, n00), (p10, n10), (p11, n11)] {
                        out.push(CubeVertex { position: p, normal: n });
                    }
                }
            }
        }
    }
    out
}

fn torus_vertices(major: usize, minor: usize) -> Vec<CubeVertex> {
    let major = major.max(8);
    let minor = minor.max(4);
    let big_r = 0.65f32;
    let small_r = 0.35f32;
    let mut out = Vec::new();
    let point = |i: usize, j: usize| -> ([f32; 3], [f32; 3]) {
        let u = std::f32::consts::TAU * i as f32 / major as f32;
        let v = std::f32::consts::TAU * j as f32 / minor as f32;
        let n = [v.cos() * u.cos(), v.sin(), v.cos() * u.sin()];
        let p = [(big_r + small_r * v.cos()) * u.cos(), small_r * v.sin(), (big_r + small_r * v.cos()) * u.sin()];
        (p, n)
    };
    for i in 0..major {
        for j in 0..minor {
            let (p00, n00) = point(i, j);
            let (p10, n10) = point(i + 1, j);
            let (p11, n11) = point(i + 1, j + 1);
            let (p01, n01) = point(i, j + 1);
            for (p, n) in [(p00, n00), (p10, n10), (p11, n11), (p00, n00), (p11, n11), (p01, n01)] {
                out.push(CubeVertex { position: p, normal: n });
            }
        }
    }
    out
}

fn icosahedron_points() -> Vec<[f32; 3]> {
    let phi = (1.0 + 5.0f32.sqrt()) / 2.0;
    let pts = [
        [-1.0, phi, 0.0],
        [1.0, phi, 0.0],
        [-1.0, -phi, 0.0],
        [1.0, -phi, 0.0],
        [0.0, -1.0, phi],
        [0.0, 1.0, phi],
        [0.0, -1.0, -phi],
        [0.0, 1.0, -phi],
        [phi, 0.0, -1.0],
        [phi, 0.0, 1.0],
        [-phi, 0.0, -1.0],
        [-phi, 0.0, 1.0],
    ];
    pts.iter().map(|p| norm3(*p)).collect()
}

const ICOSA_FACES: [[usize; 3]; 20] = [
    [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
    [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
    [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
    [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
];

fn icosahedron_vertices() -> Vec<CubeVertex> {
    let pts = icosahedron_points();
    let mut out = Vec::new();
    for [a, b, c] in ICOSA_FACES {
        let (pa, pb, pc) = (pts[a], pts[b], pts[c]);
        let n = face_normal(pa, pb, pc, [0.0; 3]);
        tri_with_normal(&mut out, pa, pb, pc, n);
    }
    out
}

fn dodecahedron_vertices() -> Vec<CubeVertex> {
    let ico = icosahedron_points();
    // Dual vertices: normalized centroids of icosahedron faces.
    let mut dual: Vec<[f32; 3]> = Vec::new();
    for [a, b, c] in ICOSA_FACES {
        let p = [ico[a][0] + ico[b][0] + ico[c][0], ico[a][1] + ico[b][1] + ico[c][1], ico[a][2] + ico[b][2] + ico[c][2]];
        let n = norm3(p);
        if !dual.iter().any(|q| (q[0] - n[0]).abs() < 1e-4 && (q[1] - n[1]).abs() < 1e-4 && (q[2] - n[2]).abs() < 1e-4) {
            dual.push(n);
        }
    }
    let mut out = Vec::new();
    for n in &ico {
        let mut face: Vec<[f32; 3]> = dual
            .iter()
            .copied()
            .filter(|p| p[0] * n[0] + p[1] * n[1] + p[2] * n[2] > 0.79)
            .collect();
        if face.len() < 3 {
            continue;
        }
        let helper = if n[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
        let u = norm3([
            n[1] * helper[2] - n[2] * helper[1],
            n[2] * helper[0] - n[0] * helper[2],
            n[0] * helper[1] - n[1] * helper[0],
        ]);
        let v = [
            n[1] * u[2] - n[2] * u[1],
            n[2] * u[0] - n[0] * u[2],
            n[0] * u[1] - n[1] * u[0],
        ];
        face.sort_by(|a, b| {
            let aa = (a[0] * u[0] + a[1] * u[1] + a[2] * u[2]).atan2(a[0] * v[0] + a[1] * v[1] + a[2] * v[2]);
            let ba = (b[0] * u[0] + b[1] * u[1] + b[2] * u[2]).atan2(b[0] * v[0] + b[1] * v[1] + b[2] * v[2]);
            aa.total_cmp(&ba)
        });
        for i in 1..face.len() - 1 {
            tri_with_normal(&mut out, face[0], face[i], face[i + 1], *n);
        }
    }
    out
}

fn pyramid_vertices() -> Vec<CubeVertex> {
    let b = [[-1.0, -1.0, -1.0], [1.0, -1.0, -1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0]];
    let apex = [0.0, 1.0, 0.0];
    let center = [0.0, -0.5, 0.0];
    let mut out = Vec::new();
    for i in 0..4 {
        let p0 = b[i];
        let p1 = b[(i + 1) % 4];
        let n = face_normal(p0, p1, apex, center);
        tri_with_normal(&mut out, p0, p1, apex, n);
    }
    tri_with_normal(&mut out, b[0], b[2], b[1], [0.0, -1.0, 0.0]);
    tri_with_normal(&mut out, b[0], b[3], b[2], [0.0, -1.0, 0.0]);
    out
}

fn shape_mesh(shape: Shape) -> Vec<CubeVertex> {
    match shape {
        Shape::Box => CUBE_VERTICES.to_vec(),
        Shape::Sphere => sphere_vertices(16, 10),
        Shape::Octahedron => octahedron_vertices(),
        Shape::Cylinder => cylinder_vertices(16),
        Shape::Cone => cone_vertices(16),
        Shape::Capsule => capsule_vertices(16, 4),
        Shape::Torus => torus_vertices(16, 8),
        Shape::Icosahedron => icosahedron_vertices(),
        Shape::Dodecahedron => dodecahedron_vertices(),
        Shape::Pyramid => pyramid_vertices(),
    }
}

struct Target {
    _color: wgpu::Texture,
    _depth: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    blit_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        blit_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene_color"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene_depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let blit_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_blit_bind_group"),
            layout: blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            _color: color,
            _depth: depth,
            color_view,
            depth_view,
            blit_bind_group,
            width,
            height,
        }
    }
}

struct SceneResources {
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    pipeline_3d: wgpu::RenderPipeline,
    part_pipeline: wgpu::RenderPipeline,
    part_instance_buffer: wgpu::Buffer,
    part_instance_capacity: usize,
    part_meshes: Vec<(wgpu::Buffer, u32)>,
    grid_pipeline: wgpu::RenderPipeline,
    grid_plane_pipeline: wgpu::RenderPipeline,
    bounds_pipeline: wgpu::RenderPipeline,
    bounds_buffer: wgpu::Buffer,
    bounds_count: u32,
    grid_buffer: wgpu::Buffer,
    grid_capacity_verts: usize,
    grid_vertex_count: u32,
    grid_key: Option<[u32; 8]>,
    blit_layout: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    shape_meshes: Vec<(wgpu::Buffer, u32)>,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    target_format: wgpu::TextureFormat,
    target_is_srgb: bool,
    clear_color: wgpu::Color,
    target: Option<Target>,
}

impl SceneResources {
    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let target_is_srgb = target_format.is_srgb();
        let clear_rgb = if target_is_srgb {
            [
                srgb_to_linear(CLEAR_COLOR_SRGB[0]),
                srgb_to_linear(CLEAR_COLOR_SRGB[1]),
                srgb_to_linear(CLEAR_COLOR_SRGB[2]),
            ]
        } else {
            CLEAR_COLOR_SRGB
        };
        let clear_color = wgpu::Color {
            r: clear_rgb[0] as f64,
            g: clear_rgb[1] as f64,
            b: clear_rgb[2] as f64,
            a: 1.0,
        };

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_uniform_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(size_of::<Uniforms>() as u64),
                },
                count: None,
            }],
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_uniform_bind_group"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: 0,
                    size: None,
                }),
            }],
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene_pipeline_layout"),
            bind_group_layouts: &[Some(&uniform_layout)],
            immediate_size: 0,
        });

        let shader_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene3d_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/scene3d.wgsl"))),
        });
        let shader_grid = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grid_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/grid.wgsl"))),
        });

        let cube_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<CubeVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
        };
        let instance_layout_3d = wgpu::VertexBufferLayout {
            array_stride: size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![2 => Float32x3, 3 => Float32, 4 => Float32x4, 5 => Float32x3],
        };
        let target_state = wgpu::ColorTargetState {
            format: target_format,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let pipeline_3d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_3d_pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader_3d,
                entry_point: Some("vs_main"),
                buffers: &[Some(cube_layout.clone()), Some(instance_layout_3d.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader_3d,
                entry_point: Some("fs_main"),
                targets: &[Some(target_state.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        // Arbitrary-part asset meshes: per-part vertex buffers uploaded once
        // from the `sim-asset-v1` library; instances carry a full model matrix.
        let shader_part = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("asset_part_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/asset_part.wgsl"))),
        });
        let part_instance_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<PartGpu>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
                5 => Float32x4, 6 => Float32x4
            ],
        };
        let part_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_asset_part_pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader_part,
                entry_point: Some("vs_main"),
                buffers: &[Some(cube_layout.clone()), Some(part_instance_layout)],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader_part,
                entry_point: Some("fs_main"),
                targets: &[Some(target_state.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let part_meshes: Vec<(wgpu::Buffer, u32)> = assets::assets()
            .part_meshes()
            .iter()
            .map(|mesh| {
                let verts: Vec<CubeVertex> = mesh
                    .vertices
                    .iter()
                    .map(|&(position, normal)| CubeVertex { position, normal })
                    .collect();
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("asset_part_mesh"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (buffer, verts.len() as u32)
            })
            .collect();
        const INITIAL_PART_CAPACITY: usize = 64;
        let part_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_part_instances"),
            size: (INITIAL_PART_CAPACITY * size_of::<PartGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Blit pipeline: samples the offscreen color target into egui's render pass.
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_blit_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene_blit_pipeline_layout"),
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene_blit_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/blit.wgsl"))),
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_blit_pipeline"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(target_state.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("scene_blit_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let line_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
        };
        let grid_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_grid_pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader_grid,
                entry_point: Some("vs_main"),
                buffers: &[Some(line_layout.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader_grid,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let shader_grid_plane = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grid_plane_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/grid_plane.wgsl"))),
        });
        let grid_plane_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_grid_plane_pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader_grid_plane,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader_grid_plane,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let shader_bounds = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bounds_shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shaders/bounds.wgsl"))),
        });
        let bounds_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene_bounds_pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader_bounds,
                entry_point: Some("vs_main"),
                buffers: &[Some(line_layout.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader_bounds,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let bounds_verts = bounds_vertices();
        let bounds_count = bounds_verts.len() as u32;
        let bounds_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_bounds_buffer"),
            contents: bytemuck::cast_slice(&bounds_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        const INITIAL_GRID_CAPACITY: usize = 1024;
        let grid_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_grid_buffer"),
            size: (INITIAL_GRID_CAPACITY * size_of::<LineVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mesh_list: Vec<Vec<CubeVertex>> = Shape::all().iter().map(|s| shape_mesh(*s)).collect();
        let shape_meshes: Vec<(wgpu::Buffer, u32)> = mesh_list
            .iter()
            .enumerate()
            .map(|(i, verts)| {
                let count = verts.len() as u32;
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("scene_shape_template"),
                    contents: bytemuck::cast_slice(verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let _ = i;
                (buffer, count)
            })
            .collect();

        const INITIAL_INSTANCE_CAPACITY: usize = 256;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene_instances"),
            size: (INITIAL_INSTANCE_CAPACITY * size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            uniform_buffer,
            uniform_bind_group,
            pipeline_3d,
            part_pipeline,
            part_instance_buffer,
            part_instance_capacity: INITIAL_PART_CAPACITY,
            part_meshes,
            grid_pipeline,
            grid_plane_pipeline,
            bounds_pipeline,
            bounds_buffer,
            bounds_count,
            grid_buffer,
            grid_capacity_verts: INITIAL_GRID_CAPACITY,
            grid_vertex_count: 0,
            grid_key: None,
            blit_layout,
            blit_pipeline,
            sampler,
            shape_meshes,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            target_format,
            target_is_srgb,
            clear_color,
            target: None,
        }
    }
}

struct SceneCallback {
    frame: SceneFrame,
    target_format: wgpu::TextureFormat,
}

impl CallbackTrait for SceneCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &ScreenDescriptor,
        egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if callback_resources.get::<SceneResources>().is_none() {
            callback_resources.insert(SceneResources::new(device, self.target_format));
        }
        let res = callback_resources
            .get_mut::<SceneResources>()
            .expect("scene resources were just inserted");

        let width = screen_descriptor.size_in_pixels[0].clamp(1, MAX_TARGET_DIM);
        let height = screen_descriptor.size_in_pixels[1].clamp(1, MAX_TARGET_DIM);
        let needs_target = res
            .target
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if needs_target {
            res.target = Some(Target::new(
                device,
                &res.blit_layout,
                &res.sampler,
                res.target_format,
                width,
                height,
            ));
        }

        let aspect = width as f32 / height as f32;
        let view_proj = match self.frame.mode {
            ViewMode::View3D => self.frame.camera.view_proj_3d(aspect),
            ViewMode::View2D => self.frame.camera.view_proj_2d(aspect),
        };
        let eye = self.frame.camera.eye();
        let (grid_uniform, eye4) = match self.frame.mode {
            ViewMode::View3D => (
                [
                    self.frame.half_extent.max(0.001),
                    grid_spacing(self.frame.half_extent),
                    self.frame.camera.target[0],
                    self.frame.camera.target[2],
                ],
                [eye.x, eye.y, eye.z, 1.0],
            ),
            ViewMode::View2D => ([1.0e6, 2.0e6, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
        };
        let uniforms = Uniforms {
            view_proj: view_proj.to_cols_array_2d(),
            grid: grid_uniform,
            eye: eye4,
        };
        queue.write_buffer(&res.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        // 2D orthographic grid lines are cached; the 3D grid is a single
        // procedural floor quad (world-anchored lattice via fwidth).
        let grid_key: [u32; 8] = match self.frame.mode {
            ViewMode::View3D => [2, 0, 0, 0, 0, 0, 0, 0],
            ViewMode::View2D => {
                let (a, b, c, d) =
                    grid_2d_bounds_view(aspect, self.frame.camera.pan_2d, self.frame.camera.zoom_2d);
                [1, aspect.to_bits(), a.to_bits(), b.to_bits(), c.to_bits(), d.to_bits(), 0, 0]
            }
        };
        if res.grid_key != Some(grid_key) {
            let verts = match self.frame.mode {
                ViewMode::View3D => Vec::new(),
                ViewMode::View2D => grid_2d_vertices_view(
                    aspect,
                    self.frame.camera.pan_2d,
                    self.frame.camera.zoom_2d,
                    res.target_is_srgb,
                ),
            };
            if verts.len() > res.grid_capacity_verts {
                let capacity = verts.len().next_power_of_two().max(1024);
                res.grid_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene_grid_buffer"),
                    size: (capacity * size_of::<LineVertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                res.grid_capacity_verts = capacity;
            }
            if !verts.is_empty() {
                queue.write_buffer(&res.grid_buffer, 0, bytemuck::cast_slice(&verts));
            }
            res.grid_vertex_count = verts.len() as u32;
            res.grid_key = Some(grid_key);
        }

        let instances = self.frame.instances.as_ref();
        let count = instances.len();
        if count > res.instance_capacity {
            let capacity = count.next_power_of_two();
            res.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene_instances"),
                size: (capacity * size_of::<Instance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            res.instance_capacity = capacity;
        }
        // Group instances by shape for instanced draws.
        let mut buckets: Vec<Vec<Instance>> = vec![Vec::new(); SHAPE_COUNT];
        for i in instances {
            let mut inst = *i;
            if res.target_is_srgb {
                inst.color[0] = srgb_to_linear(inst.color[0]);
                inst.color[1] = srgb_to_linear(inst.color[1]);
                inst.color[2] = srgb_to_linear(inst.color[2]);
            }
            let bucket = (inst.shape as usize).min(SHAPE_COUNT - 1);
            buckets[bucket].push(inst);
        }
        let shape_counts: Vec<usize> = buckets.iter().map(Vec::len).collect();
        let ordered: Vec<Instance> = buckets.into_iter().flatten().collect();
        if count == 0 || ordered.is_empty() {
            // Nothing to upload; still draw the grid below if in 3D.
        } else {
            queue.write_buffer(&res.instance_buffer, 0, bytemuck::cast_slice(&ordered));
        }

        // Arbitrary-part asset instances, grouped per part slot.
        let part_slots = res.part_meshes.len();
        let mut part_counts = vec![0usize; part_slots];
        let total_parts: usize = self
            .frame
            .parts
            .iter()
            .filter(|p| (p.gpu_slot as usize) < part_slots)
            .count();
        if total_parts > 0 {
            if total_parts > res.part_instance_capacity {
                let capacity = total_parts.next_power_of_two();
                res.part_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene_part_instances"),
                    size: (capacity * size_of::<PartGpu>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                res.part_instance_capacity = capacity;
            }
            let mut buckets: Vec<Vec<PartGpu>> = vec![Vec::new(); part_slots];
            for p in self.frame.parts.iter() {
                let slot = p.gpu_slot as usize;
                if slot < part_slots {
                    buckets[slot].push(part_gpu_from_instance(p, res.target_is_srgb));
                    part_counts[slot] += 1;
                }
            }
            let ordered_parts: Vec<PartGpu> = buckets.into_iter().flatten().collect();
            queue.write_buffer(
                &res.part_instance_buffer,
                0,
                bytemuck::cast_slice(&ordered_parts),
            );
        }

        let target = res.target.as_ref().expect("target was just ensured");
        let mut pass = egui_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene_offscreen_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(res.clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        pass.set_bind_group(0, &res.uniform_bind_group, &[]);
        match self.frame.mode {
            ViewMode::View3D => {
                pass.set_pipeline(&res.grid_plane_pipeline);
                pass.draw(0..6, 0..1);
            }
            ViewMode::View2D => {
                if res.grid_vertex_count > 0 {
                    pass.set_pipeline(&res.grid_pipeline);
                    pass.set_vertex_buffer(0, res.grid_buffer.slice(..));
                    pass.draw(0..res.grid_vertex_count, 0..1);
                }
            }
        }
        if count > 0 {
            // Both views draw the same shape meshes/instances (Euler rotation,
            // scale, color); 2D simply uses the orthographic XY projection.
            pass.set_pipeline(&res.pipeline_3d);
            let mut offset = 0usize;
            for (shape_index, (mesh_buffer, mesh_vertex_count)) in
                res.shape_meshes.iter().enumerate()
            {
                let inst_count = shape_counts.get(shape_index).copied().unwrap_or(0);
                if inst_count > 0 {
                    let stride = size_of::<Instance>() as u64;
                    let start = offset as u64 * stride;
                    let end = (offset + inst_count) as u64 * stride;
                    pass.set_vertex_buffer(0, mesh_buffer.slice(..));
                    pass.set_vertex_buffer(1, res.instance_buffer.slice(start..end));
                    pass.draw(0..*mesh_vertex_count, 0..inst_count as u32);
                }
                offset += inst_count;
            }
        }
        if total_parts > 0 {
            // Asset part meshes draw in both 3D and 2D (ortho XY projection).
            pass.set_pipeline(&res.part_pipeline);
            let mut offset = 0usize;
            let stride = size_of::<PartGpu>() as u64;
            for (slot, (mesh_buffer, mesh_vertex_count)) in res.part_meshes.iter().enumerate() {
                let cnt = part_counts.get(slot).copied().unwrap_or(0);
                if cnt > 0 {
                    let start = offset as u64 * stride;
                    let end = (offset + cnt) as u64 * stride;
                    pass.set_vertex_buffer(0, mesh_buffer.slice(..));
                    pass.set_vertex_buffer(1, res.part_instance_buffer.slice(start..end));
                    pass.draw(0..*mesh_vertex_count, 0..cnt as u32);
                    offset += cnt;
                }
            }
        }
        if matches!(self.frame.mode, ViewMode::View3D) {
            pass.set_bind_group(0, &res.uniform_bind_group, &[]);
            pass.set_pipeline(&res.bounds_pipeline);
            pass.set_vertex_buffer(0, res.bounds_buffer.slice(..));
            pass.draw(0..res.bounds_count, 0..1);
        }

        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(res) = callback_resources.get::<SceneResources>() else {
            return;
        };
        let Some(target) = res.target.as_ref() else {
            return;
        };
        let viewport = info.viewport_in_pixels();
        if viewport.width_px <= 0 || viewport.height_px <= 0 {
            return;
        }
        render_pass.set_viewport(
            viewport.left_px as f32,
            viewport.top_px as f32,
            viewport.width_px as f32,
            viewport.height_px as f32,
            0.0,
            1.0,
        );
        render_pass.set_pipeline(&res.blit_pipeline);
        render_pass.set_bind_group(0, &target.blit_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_gpu_instance_keeps_model_columns_and_linearizes_color() {
        let inst = PartInstance {
            gpu_slot: 3,
            model: [
                0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0,
                14.0, 15.0,
            ],
            color: [0.5, 0.25, 1.0, 1.0],
        };
        let g = part_gpu_from_instance(&inst, true);
        assert_eq!(g.model[0], [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(g.model[3], [12.0, 13.0, 14.0, 15.0]);
        assert!((g.color[0] - srgb_to_linear(0.5)).abs() < 1e-6);
        assert!((g.color[1] - srgb_to_linear(0.25)).abs() < 1e-6);
        assert_eq!(g.color[3], 1.0);
        let raw = part_gpu_from_instance(&inst, false);
        assert_eq!(raw.color, inst.color);
    }

    #[test]
    fn shape_meshes_are_unit_sized_with_normals() {
        let sphere = sphere_vertices(16, 10);
        assert_eq!(sphere.len(), 16 * 10 * 6);
        for v in &sphere {
            let r = (v.position[0].powi(2) + v.position[1].powi(2) + v.position[2].powi(2)).sqrt();
            assert!((r - 1.0).abs() < 1.0e-4);
            let n = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
            assert!((n - 1.0).abs() < 1.0e-4);
        }
        let octa = octahedron_vertices();
        assert_eq!(octa.len(), 24);
        for v in &octa {
            for c in v.position {
                assert!(c.abs() <= 1.0);
            }
            let out = v.normal[0] * v.position[0]
                + v.normal[1] * v.position[1]
                + v.normal[2] * v.position[2];
            assert!(out > 0.0);
        }
        assert_eq!(Instance::new([0.0; 3], 1.0, [1.0; 4]).shape(), Shape::Box);
        assert_eq!(
            Instance::with_shape([0.0; 3], 1.0, [1.0; 4], Shape::Sphere).shape(),
            Shape::Sphere
        );
    }

    #[test]
    fn all_shape_meshes_are_valid_low_poly_units() {
        for shape in Shape::all() {
            let verts = shape_mesh(shape);
            assert!(verts.len() >= 12, "{shape:?} has too few vertices");
            assert_eq!(verts.len() % 3, 0, "{shape:?} triangles");
            for v in &verts {
                for c in v.position {
                    assert!(c.is_finite() && c.abs() <= 1.05, "{shape:?} pos {c}");
                }
                let n = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
                assert!(n.is_finite() && (n - 1.0).abs() < 0.05, "{shape:?} normal {n}");
            }
            assert_eq!(Instance::with_shape([0.0; 3], 1.0, [1.0; 4], shape).shape(), shape);
        }
        assert!(shape_mesh(Shape::Dodecahedron).len() > shape_mesh(Shape::Pyramid).len());
    }

    #[test]
    fn procedural_grid_quad_covers_whole_far_plane_for_all_poses() {
        const GRID_QUAD_EXTENT: f32 = 400.0;
        assert!(GRID_QUAD_EXTENT > GRID_FAR_PLANE + Camera::MAX_DISTANCE + 16.0);
        let poses = [
            Camera::default(),
            Camera { pitch: 0.03, distance: 6.0, yaw: 0.2, target: [0.0, 0.0, 0.0], ..Camera::default() },
            Camera { pitch: 1.3, distance: Camera::MAX_DISTANCE, yaw: -1.0, target: [0.0, 0.0, 0.0], ..Camera::default() },
            Camera { pitch: 0.3, distance: Camera::MIN_DISTANCE, yaw: 2.0, target: [5.0, 0.0, -3.0], ..Camera::default() },
            Camera { pitch: 0.4, distance: 8.0, yaw: 1.0, target: [-20.0, 0.0, 15.0], ..Camera::default() },
        ];
        for cam in poses {
            let aspect = 1.6;
            let floor_y = -2.0;
            let inv = cam.view_proj_3d(aspect).inverse();
            let mut hits = 0usize;
            for iy in 0..9 {
                for ix in 0..9 {
                    let nx = -1.0 + ix as f32 * 0.25;
                    let ny = -1.0 + iy as f32 * 0.25;
                    let near4 = inv * Vec4::new(nx, ny, 0.0, 1.0);
                    let far4 = inv * Vec4::new(nx, ny, 1.0, 1.0);
                    if near4.w.abs() < 1.0e-8 || far4.w.abs() < 1.0e-8 { continue; }
                    let origin = near4.truncate() / near4.w;
                    let far = far4.truncate() / far4.w;
                    let dir = far - origin;
                    if dir.y.abs() < 1.0e-6 { continue; }
                    let t = (floor_y - origin.y) / dir.y;
                    if t <= 0.0 { continue; }
                    let hit = origin + dir * t;
                    if (hit - cam.eye()).length() > GRID_FAR_PLANE { continue; }
                    if hit.x.is_finite() && hit.z.is_finite() {
                        hits += 1;
                        assert!((hit.x - cam.target[0]).abs() <= GRID_QUAD_EXTENT);
                        assert!((hit.z - cam.target[2]).abs() <= GRID_QUAD_EXTENT);
                    }
                }
            }
            assert!(hits > 0, "pose should see floor: {cam:?}");
        }
        // Spacing depends only on scenario extent (never on camera pose), so the
        // shader lattice is world-anchored while orbiting/zooming/panning.
        assert_eq!(grid_spacing(2.0), 1.0);
        assert_eq!(grid_spacing(1.0), 1.0);
        assert_eq!(grid_spacing(100.0), 4.0);
    }

    #[test]
    fn world_bounds_edges_and_rect_match_half_extent() {
        let h = 2.5;
        let edges = world_bounds_edges(h);
        assert_eq!(edges.len(), 12);
        for (a, b) in &edges {
            for c in a.iter().chain(b.iter()) {
                assert!(c.abs() <= h + 1.0e-6);
            }
            let axis_aligned = (0..3).filter(|&i| (a[i] - b[i]).abs() > 1.0e-6).count();
            assert_eq!(axis_aligned, 1, "edge must be axis-aligned");
            let varying = (0..3).find(|&i| (a[i] - b[i]).abs() > 1.0e-6).unwrap();
            assert!((b[varying] - a[varying]).abs() - 2.0 * h < 1.0e-5);
        }
        let rect = world_bounds_rect_2d(h);
        assert_eq!(rect, [[-h, -h], [h, -h], [h, h], [-h, h]]);
        assert_eq!(bounds_vertices().len(), 24);
        assert_eq!(bounds_vertices()[0].color[3], 0.62);
    }

    #[test]
    fn grid_2d_lines_are_anchored_and_cover_the_view() {
        let aspect = 1.6;
        let (min_x, max_x, min_y, max_y) = grid_2d_bounds(aspect);
        let half_h = PAN_HALF_H;
        let half_w = PAN_HALF_H * aspect;
        assert!(min_x <= -half_w && max_x >= half_w);
        assert!(min_y <= -half_h && max_y >= half_h);
        let g2d = grid_2d_vertices(aspect, false);
        assert!(g2d.len() >= 8 && g2d.len() < 300);
        for v in &g2d {
            assert_eq!(v.position[1], 0.0, "grid lines lie in the XZ plane");
            let kx = (v.position[0] / GRID_2D_SPACING).round();
            let kz = (v.position[2] / GRID_2D_SPACING).round();
            assert!((v.position[0] - kx * GRID_2D_SPACING).abs() < 1.0e-4);
            assert!((v.position[2] - kz * GRID_2D_SPACING).abs() < 1.0e-4);
        }
    }

    #[test]
    fn view2d_is_top_down_xz_ignoring_y_for_screen_position() {
        let aspect = 1.6;
        let cam = Camera::default();
        let low = cam.project(ViewMode::View2D, aspect, [2.0, -12.0, -3.0]).unwrap();
        let high = cam.project(ViewMode::View2D, aspect, [2.0, 5.0, -3.0]).unwrap();
        // Y only changes depth ordering, never the screen XY position.
        assert!((low[0] - high[0]).abs() < 1e-5 && (low[1] - high[1]).abs() < 1e-5);
        // X moves right, +Z moves down on screen.
        let right = cam.project(ViewMode::View2D, aspect, [2.4, 0.0, -3.0]).unwrap();
        let south = cam.project(ViewMode::View2D, aspect, [2.0, 0.0, -2.6]).unwrap();
        assert!(right[0] > low[0]);
        assert!(south[1] > low[1]);
        // Picking uses XZ distance, ignoring Y.
        let targets = [
            PickTarget::new([2.0, -12.0, -3.0], 0.3),
            PickTarget::new([2.0, 4.0, 5.0], 0.3),
        ];
        assert_eq!(cam.pick_2d(aspect, low, &targets), Some(0));
        // Framing the world box fits ±half_extent in the XZ plan.
        let mut framed = Camera::default();
        framed.frame_2d_world(12.0);
        let corner = framed.project(ViewMode::View2D, aspect, [12.0, 0.0, 12.0]).unwrap();
        assert!(corner[0] > 0.5 && corner[0] < 1.0 && corner[1] > 0.5 && corner[1] < 1.0, "{corner:?}");
    }

    #[test]
    fn origin_projects_to_viewport_center() {
        let camera = Camera::default();
        let uv = camera
            .project(ViewMode::View3D, 16.0 / 9.0, [0.0, 0.0, 0.0])
            .expect("origin in front of camera");
        assert!((uv[0] - 0.5).abs() < 1.0e-4, "uv={uv:?}");
        assert!((uv[1] - 0.5).abs() < 1.0e-4, "uv={uv:?}");
    }

    #[test]
    fn orbit_changes_angles_and_clamps_pitch() {
        let mut camera = Camera::default();
        let before = camera;
        camera.orbit([40.0, 20.0]);
        assert!(camera.yaw < before.yaw);
        assert!(camera.pitch > before.pitch);
        camera.orbit([0.0, 100_000.0]);
        assert_eq!(camera.pitch, Camera::MAX_PITCH);
        camera.orbit([0.0, -100_000.0]);
        assert_eq!(camera.pitch, -Camera::MAX_PITCH);
    }

    #[test]
    fn zoom_changes_distance_and_clamps() {
        let mut camera = Camera::default();
        camera.zoom(100.0);
        assert!(camera.distance < 4.6);
        camera.zoom(1_000_000.0);
        assert_eq!(camera.distance, Camera::MIN_DISTANCE);
        camera.zoom(-1_000_000.0);
        assert_eq!(camera.distance, Camera::MAX_DISTANCE);
    }

    #[test]
    fn pan_moves_target_and_keeps_distance() {
        let mut camera = Camera::default();
        camera.pan([100.0, 50.0], 800.0);
        assert!(Vec3::from_array(camera.target).length() > 1.0e-3);
        // Panned camera still looks at its target from the same distance.
        let eye = camera.eye();
        assert!((eye.distance(Vec3::from_array(camera.target)) - camera.distance).abs() < 1.0e-4);
    }

    #[test]
    fn pick_3d_hits_projected_target_and_misses_empty_space() {
        let camera = Camera::default();
        let aspect = 16.0 / 9.0;
        let position = [0.25, -0.1, 0.15];
        let targets = [
            PickTarget::new(position, 0.08),
            PickTarget::new([-0.4, 0.2, -0.3], 0.06),
        ];
        let uv = camera
            .project(ViewMode::View3D, aspect, position)
            .expect("target visible");
        let picked = camera.pick_3d(aspect, uv, &targets);
        assert_eq!(picked, Some(0));
        assert_eq!(camera.pick_3d(aspect, [0.02, 0.02], &targets), None);
    }

    #[test]
    fn world_extent_raises_max_zoom_out_distance_and_fit_world() {
        let mut cam = Camera::default();
        assert_eq!(cam.max_distance, Camera::MAX_DISTANCE);
        cam.set_world_extent(16.0);
        assert!(cam.max_distance >= 70.0, "32x32 world limit: {}", cam.max_distance);
        cam.zoom(-1.0e9);
        assert!((cam.distance - cam.max_distance).abs() < 1e-4, "wheel zoom-out reaches limit: {}", cam.distance);
        cam.zoom(1.0e9);
        assert_eq!(cam.distance, Camera::MIN_DISTANCE, "min distance kept");
        // Small worlds keep the classic 24-unit limit.
        let mut small = Camera::default();
        small.set_world_extent(2.0);
        assert_eq!(small.max_distance, Camera::MAX_DISTANCE);
        // 2D floor-plan zoom out still fits the 32x32 world.
        let mut c2 = Camera::default();
        c2.set_world_extent(16.0);
        c2.frame_2d_world(16.0);
        let corner = c2.project(ViewMode::View2D, 1.6, [16.0, 0.0, 16.0]).unwrap();
        assert!(corner[0] > 0.5 && corner[0] < 1.0 && corner[1] > 0.5 && corner[1] < 1.0, "{corner:?}");
    }

    #[test]
    fn framing_bounds_centers_target_and_scales_distance() {
        let c = Camera::framing_bounds([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]);
        assert_eq!(c.target, [0.0, 0.0, 0.0]);
        assert!(c.pitch > Camera::default().pitch, "higher 3/4 angle");
        assert!((4.0..=14.0).contains(&c.distance), "distance {}", c.distance);
        let off = Camera::framing_bounds([2.0, 4.0, 6.0], [4.0, 6.0, 8.0]);
        assert_eq!(off.target, [3.0, 5.0, 7.0]);
        // Same-sized box has the same modest distance.
        assert!((off.distance - c.distance).abs() < 1e-4);
        // Larger level -> farther camera (still clamped to 14).
        let wide = Camera::framing_bounds([-6.0, -6.0, -6.0], [6.0, 6.0, 6.0]);
        assert!(wide.distance >= c.distance && wide.distance <= 14.0);
        let tiny = Camera::framing_bounds([0.0; 3], [0.01, 0.01, 0.01]);
        assert!((tiny.distance - 4.0).abs() < 1e-4);
        // Gentle follow moves toward the goal without overshooting.
        let mut cur = [0.0, 0.0, 0.0];
        for _ in 0..60 {
            cur = follow_camera_target(cur, [1.0, 2.0, -3.0], 1.0 / 60.0);
        }
        assert!((cur[0] - 1.0).abs() < 0.2 && cur[1] < 2.0 && cur[1] > 1.8);
        assert_eq!(follow_camera_target([0.0; 3], [5.0; 3], 0.0), [0.0; 3]);
    }

    #[test]
    fn horizontal_plane_hit_matches_projected_point() {
        let camera = Camera::default();
        let aspect = 16.0 / 9.0;
        let point = [0.3, 0.0, -0.2];
        let uv = camera
            .project(ViewMode::View3D, aspect, point)
            .expect("point visible");
        let hit = camera
            .hit_horizontal_plane(aspect, uv, 0.0)
            .expect("ray hits y=0 plane");
        assert!((hit[0] - point[0]).abs() < 1.0e-3, "hit={hit:?}");
        assert!((hit[1] - 0.0).abs() < 1.0e-4);
        assert!((hit[2] - point[2]).abs() < 1.0e-3, "hit={hit:?}");
        // Off-plane height intersects the y=0.4 plane at the ray's crossing.
        assert!(camera.hit_horizontal_plane(aspect, uv, 0.4).is_some());
    }

    #[test]
    fn camera_2d_pan_and_zoom_roundtrip_and_move_view() {
        let aspect = 1.6;
        let mut cam = Camera::default();
        let center = [0.0, 0.0, 0.0];
        let uv = cam.project(ViewMode::View2D, aspect, center).unwrap();
        assert!((uv[0] - 0.5).abs() < 1e-4 && (uv[1] - 0.5).abs() < 1e-4);
        // Pan: view centre moves to pan_2d (drag right shows content right).
        cam.pan_2d([100.0, 50.0], 600.0);
        assert!(cam.pan_2d[0] < 0.0, "drag right pans view centre left");
        assert!(cam.pan_2d[1] < 0.0, "drag down pans the XZ view toward -Z");
        let uv = cam.project(ViewMode::View2D, aspect, [cam.pan_2d[0], 0.0, cam.pan_2d[1]]).unwrap();
        assert!((uv[0] - 0.5).abs() < 1e-4 && (uv[1] - 0.5).abs() < 1e-4);
        // Zoom in shrinks world-per-pixel; roundtrip holds at non-default view.
        let before = cam.cursor_to_world_2d(aspect, [0.8, 0.3], 0.0);
        cam.zoom_2d(200.0);
        assert!(cam.zoom_2d > 1.0);
        let after = cam.cursor_to_world_2d(aspect, [0.8, 0.3], 0.0);
        assert_ne!(before, after);
        let world = cam.cursor_to_world_2d(aspect, [0.7, 0.25], 0.0);
        let back = cam.project(ViewMode::View2D, aspect, world).unwrap();
        assert!((back[0] - 0.7).abs() < 1e-4 && (back[1] - 0.25).abs() < 1e-4);
        // Grid covers the panned/zoomed view and moves with it.
        let (min_x, max_x, min_y, max_y) =
            grid_2d_bounds_view(aspect, cam.pan_2d, cam.zoom_2d);
        let half_h = cam.half_height_2d();
        let half_w = half_h * aspect;
        assert!(min_x <= cam.pan_2d[0] - half_w && max_x >= cam.pan_2d[0] + half_w);
        assert!(min_y <= cam.pan_2d[1] - half_h && max_y >= cam.pan_2d[1] + half_h);
        // Zoom stays clamped.
        for _ in 0..200 {
            cam.zoom_2d(1000.0);
        }
        assert!(cam.zoom_2d <= 8.0);
        for _ in 0..400 {
            cam.zoom_2d(-1000.0);
        }
        assert!(cam.zoom_2d >= 0.05);
    }

    #[test]
    fn cursor_to_world_2d_roundtrips_projection() {
        let camera = Camera::default();
        let aspect = 1.6;
        let point = [0.25, -0.3, 0.7];
        let uv = camera
            .project(ViewMode::View2D, aspect, point)
            .expect("point in 2D view");
        let world = camera.cursor_to_world_2d(aspect, uv, point[1]);
        assert!((world[0] - point[0]).abs() < 1e-4 && (world[2] - point[2]).abs() < 1e-4, "xz roundtrip {world:?}");
        assert!((world[0] - point[0]).abs() < 1.0e-4, "world={world:?}");
        assert!((world[1] - point[1]).abs() < 1.0e-4, "world={world:?}");
        assert!((world[2] - point[2]).abs() < 1.0e-4, "world={world:?}");
    }

    #[test]
    fn rotation_matrix_matches_shader_euler_order() {
        // Identity at zero rotation.
        let id = rotation_matrix_deg([0.0, 0.0, 0.0]);
        for (r, row) in id.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                assert!((v - if r == c { 1.0 } else { 0.0 }).abs() < 1e-6);
            }
        }
        // Y = +90° maps +X to -Z.
        let y = rotation_matrix_deg([0.0, 90.0, 0.0]);
        let apply = |m: [[f32; 3]; 3], p: [f32; 3]| -> [f32; 3] {
            [
                m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2],
                m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2],
                m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2],
            ]
        };
        let v = apply(y, [1.0, 0.0, 0.0]);
        assert!(v[0].abs() < 1e-5 && v[1].abs() < 1e-5 && (v[2] + 1.0).abs() < 1e-5, "{v:?}");
        // X = +90° maps +Y to +Z; Z = +90° maps +X to +Y.
        let x = apply(rotation_matrix_deg([90.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        assert!(x[1].abs() < 1e-5 && (x[2] - 1.0).abs() < 1e-5, "{x:?}");
        let z = apply(rotation_matrix_deg([0.0, 0.0, 90.0]), [1.0, 0.0, 0.0]);
        assert!((z[1] - 1.0).abs() < 1e-5 && z[2].abs() < 1e-5, "{z:?}");
    }

    #[test]
    fn pick_2d_hits_projected_target_in_xy() {
        let camera = Camera::default();
        let aspect = 1.6;
        let position = [0.3, 0.2, -0.5];
        let targets = [
            PickTarget::new(position, 0.08),
            PickTarget::new([-0.5, -0.4, 0.6], 0.08),
        ];
        let uv = camera
            .project(ViewMode::View2D, aspect, position)
            .expect("target visible in 2D");
        assert_eq!(camera.pick_2d(aspect, uv, &targets), Some(0));
        assert_eq!(camera.pick_2d(aspect, [0.98, 0.98], &targets), None);
    }
    #[test]
    fn axis_gizmo_vectors_default_rotated_and_2d() {
        let cam = Camera::default();
        let v = cam.axis_gizmo_vectors(ViewMode::View3D);
        // Unit lengths (normalized) for all visible axes.
        for a in v {
            let len = (a[0] * a[0] + a[1] * a[1]).sqrt();
            assert!((len - 1.0).abs() < 1e-2, "axis len {len}");
        }
        // Default camera: +X projects right, +Y projects upward (screen y < 0).
        assert!(v[0][0] > 0.2, "X right: {:?}", v[0]);
        assert!(v[1][1] < -0.2, "Y up: {:?}", v[1]);
        // Rotating yaw by 90 deg changes the projected axes.
        let mut rotated = cam;
        rotated.yaw += std::f32::consts::FRAC_PI_2;
        let vr = rotated.axis_gizmo_vectors(ViewMode::View3D);
        assert_ne!(
            (vr[0][0] * 1000.0).round(),
            (v[0][0] * 1000.0).round()
        );
        assert_ne!((vr[2][0] * 1000.0).round(), (v[2][0] * 1000.0).round());
        for a in vr {
            let len = (a[0] * a[0] + a[1] * a[1]).sqrt();
            assert!((len - 1.0).abs() < 1e-2 || len < 1e-3);
        }
        // Pitching changes the projected X/Z axis directions (3/4 view vs top-down).
        let mut pitched = cam;
        pitched.pitch = 1.2;
        let vp = pitched.axis_gizmo_vectors(ViewMode::View3D);
        assert_ne!(
            (vp[0][1] * 1000.0).round(),
            (v[0][1] * 1000.0).round()
        );
        // 2D top-down XZ: +X right, +Y out-of-plan (zero dir), +Z down.
        assert_eq!(
            Camera::default().axis_gizmo_vectors(ViewMode::View2D),
            [[1.0, 0.0], [0.0, 0.0], [0.0, 1.0]]
        );
    }

}
