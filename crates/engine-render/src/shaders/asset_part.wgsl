struct Uniforms {
    view_proj: mat4x4<f32>,
    grid: vec4<f32>,
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let m = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let world = m * vec4<f32>(in.position, 1.0);
    out.clip_position = u.view_proj * world;
    // Inverse-transpose normal for rotation + per-axis scale: R * S^-1 * n
    // = sum_i m_i * n_i / |m_i|^2.
    let s0 = max(dot(in.m0.xyz, in.m0.xyz), 1e-8);
    let s1 = max(dot(in.m1.xyz, in.m1.xyz), 1e-8);
    let s2 = max(dot(in.m2.xyz, in.m2.xyz), 1e-8);
    let nw = in.m0.xyz * (in.normal.x / s0)
        + in.m1.xyz * (in.normal.y / s1)
        + in.m2.xyz * (in.normal.z / s2);
    out.normal = normalize(nw);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let key = normalize(vec3<f32>(0.35, 0.85, 0.4));
    let rim = normalize(vec3<f32>(-0.6, 0.2, -0.7));
    let light = max(dot(n, key), 0.0);
    let back = max(dot(n, rim), 0.0);
    let shade = 0.32 + 0.68 * light + 0.18 * back;
    return vec4<f32>(in.color.rgb * shade, in.color.a);
}
