struct Uniforms {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) instance_position: vec3<f32>,
    @location(3) instance_scale: f32,
    @location(4) instance_color: vec4<f32>,
    @location(5) instance_rotation: vec3<f32>,
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    // Cube template is a unit primitive; instance_scale is the half-extent.
    let r = radians(in.instance_rotation);
    let cx = cos(r.x);
    let sx = sin(r.x);
    let cy = cos(r.y);
    let sy = sin(r.y);
    let cz = cos(r.z);
    let sz = sin(r.z);
    // R = Rz * Ry * Rx applied to the local position.
    let p = in.position;
    let x1 = p.x;
    let y1 = cx * p.y - sx * p.z;
    let z1 = sx * p.y + cx * p.z;
    let x2 = cy * x1 + sy * z1;
    let z2 = -sy * x1 + cy * z1;
    let x3 = cz * x2 - sz * y1;
    let y3 = sz * x2 + cz * y1;
    let rotated = vec3<f32>(x3, y3, z2);
    let n1 = vec3<f32>(in.normal.x, cx * in.normal.y - sx * in.normal.z, sx * in.normal.y + cx * in.normal.z);
    let n2 = vec3<f32>(cy * n1.x + sy * n1.z, n1.y, -sy * n1.x + cy * n1.z);
    let n3 = vec3<f32>(cz * n2.x - sz * n2.y, sz * n2.x + cz * n2.y, n2.z);
    let world = in.instance_position + rotated * in.instance_scale;
    out.clip_position = u.view_proj * vec4<f32>(world, 1.0);
    out.normal = n3;
    out.color = in.instance_color;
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
