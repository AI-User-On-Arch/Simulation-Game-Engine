struct Uniforms {
    view_proj: mat4x4<f32>,
    // x = half_extent (floor height), y = grid spacing, z/w = target x/z
    grid: vec4<f32>,
    // camera eye position for distance fade
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let c = corners[vertex_index];
    let extent = 400.0;
    let center = vec2<f32>(u.grid.z, u.grid.w);
    let p = center + c * extent;
    let world = vec3<f32>(p.x, -u.grid.x + 0.004, p.y);
    var out: VsOut;
    out.clip_position = u.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    return out;
}

fn grid_line(coord: vec2<f32>) -> f32 {
    let fw = max(fwidth(coord), vec2<f32>(1.0e-5, 1.0e-5));
    let d = abs(fract(coord - vec2<f32>(0.5, 0.5)) - vec2<f32>(0.5, 0.5)) / fw;
    return 1.0 - clamp(min(d.x, d.y), 0.0, 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let spacing = u.grid.y;
    let fine = grid_line(in.world.xz / spacing);
    let coarse = grid_line(in.world.xz / (spacing * 8.0));
    var color = vec3<f32>(0.27, 0.23, 0.18);
    color = mix(color, vec3<f32>(0.36, 0.31, 0.25), coarse);
    var alpha = fine * (1.0 - coarse) * 0.85 + coarse * 0.95;

    // Brighter colored X and Z axes at the world origin.
    let fx = max(fwidth(in.world.z), 1.0e-5);
    let fz = max(fwidth(in.world.x), 1.0e-5);
    let axis_x = 1.0 - clamp(abs(in.world.z) / fx, 0.0, 1.0);
    let axis_z = 1.0 - clamp(abs(in.world.x) / fz, 0.0, 1.0);
    if (axis_x > 0.0) {
        color = mix(color, vec3<f32>(0.78, 0.30, 0.28), axis_x);
        alpha = max(alpha, axis_x);
    }
    if (axis_z > 0.0) {
        color = mix(color, vec3<f32>(0.62, 0.50, 0.78), axis_z);
        alpha = max(alpha, axis_z);
    }

    let dist = distance(in.world, u.eye.xyz);
    let fade = 1.0 - smoothstep(62.0, 96.0, dist);
    return vec4<f32>(color, alpha * fade);
}
