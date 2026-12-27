struct Uniforms {
    view_proj: mat4x4<f32>,
    grid: vec4<f32>,
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world: vec3<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.clip_position = u.view_proj * vec4<f32>(position, 1.0);
    out.color = color;
    out.world = position;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dist = distance(in.world, u.eye.xyz);
    let fade = 1.0 - smoothstep(u.grid.x, u.grid.y, dist);
    return vec4<f32>(in.color.rgb, in.color.a * fade);
}
