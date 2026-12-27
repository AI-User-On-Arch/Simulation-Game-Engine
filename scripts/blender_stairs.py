#!/usr/bin/env python3
"""Stairs prop (sim-asset-v1), standalone low-poly staircase.
Run: blender -b -P scripts/blender_stairs.py [-- --preview assets/props/stairs/preview.png]
Outputs assets/props/stairs/stairs.{json,glb,blend} (+ optional preview.png).
6 steps (rise 0.20, tread 0.30, 1.20 tall, 1.80 deep, 1.20 wide) + 2 side stringers.
Pivot at base center on ground y=0, footprint centered x/z, faces +Z, +Y up.
Does not modify scripts/blender_assets.py, assets/manifest.json or existing assets.
"""
import argparse, json, math, os, sys
import bpy

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_DIR = os.path.join(ROOT, "assets", "props", "stairs")
BASE = "stairs"
STEPS = 6
RISE, TREAD, WIDTH = 0.20, 0.30, 1.20
STRINGER_W = 0.05
STEP_HALF_W = WIDTH / 2.0 - STRINGER_W  # 0.55, steps between stringers
DEPTH = STEPS * TREAD                   # 1.80
HEIGHT = STEPS * RISE                   # 1.20
Z0 = -DEPTH / 2.0                       # -0.9, ascends toward +Z

MATERIALS = {
    "stairs_wood_a": {"color": [0.824, 0.545, 0.290, 1.0], "hex": "#D28B4A", "roughness": 0.60},
    "stairs_wood_b": {"color": [0.722, 0.455, 0.235, 1.0], "hex": "#B8743C", "roughness": 0.60},
    "stairs_dark":   {"color": [0.361, 0.310, 0.263, 1.0], "hex": "#5C4F43", "roughness": 0.70},
}


def r6(x):
    v = round(float(x), 6)
    return 0.0 if v == 0.0 else v


def vec(v):
    return [r6(v[0]), r6(v[1]), r6(v[2])]


def emit(tris, a, b, c, center):
    ux, uy, uz = b[0] - a[0], b[1] - a[1], b[2] - a[2]
    vx, vy, vz = c[0] - a[0], c[1] - a[1], c[2] - a[2]
    n = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx)
    cx, cy, cz = (a[0] + b[0] + c[0]) / 3 - center[0], (a[1] + b[1] + c[1]) / 3 - center[1], (a[2] + b[2] + c[2]) / 3 - center[2]
    if n[0] * cx + n[1] * cy + n[2] * cz < 0:
        b, c = c, b
        n = (-n[0], -n[1], -n[2])
    ln = math.sqrt(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]) or 1.0
    tris.append(((a, b, c), (n[0] / ln, n[1] / ln, n[2] / ln)))


def box_tris(minv, maxv):
    """Axis-aligned box in part-local space (12 flat tris)."""
    x0, y0, z0 = minv
    x1, y1, z1 = maxv
    v = [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1),
         (x0, y1, z0), (x1, y1, z0), (x1, y1, z1), (x0, y1, z1)]
    c = ((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2)
    tris = []
    for quad in [(0, 1, 2, 3), (4, 7, 6, 5), (0, 4, 5, 1),
                 (3, 2, 6, 7), (0, 3, 7, 4), (1, 5, 6, 2)]:
        a, b, cc, d = [v[i] for i in quad]
        emit(tris, a, b, cc, c)
        emit(tris, a, cc, d, c)
    return tris


def prism_x(x0, x1, profile, center):
    """Extrude a (z, y) polygon (triangular profile) along X; flat tris."""
    (z1, y1), (z2, y2), (z3, y3) = profile
    a = [(x0, y1, z1), (x0, y2, z2), (x0, y3, z3)]
    b = [(x1, y1, z1), (x1, y2, z2), (x1, y3, z3)]
    tris = []
    emit(tris, a[0], a[1], a[2], center)
    emit(tris, b[0], b[1], b[2], center)
    for i in range(3):
        j = (i + 1) % 3
        emit(tris, a[i], a[j], b[j], center)
        emit(tris, a[i], b[j], b[i], center)
    return tris


def build_part(name, pivot, mat, tris):
    verts, norms, idx = [], [], []
    for tri, n in tris:
        for p in tri:
            idx.append(len(verts))
            verts.append(vec(p))
            norms.append(vec(n))
    return {"name": name, "pivot": vec(pivot), "material": mat,
            "vertices": verts, "normals": norms, "indices": idx,
            "triangles": len(tris), "vertex_count": len(verts)}


# ---------------------------------------------------------------- geometry
PARTS = []
COLLIDER_STEPS = []
for i in range(1, STEPS + 1):
    bx0, bx1 = -STEP_HALF_W, STEP_HALF_W
    by0, by1 = 0.0, i * RISE
    bz0, bz1 = Z0 + (i - 1) * TREAD, Z0 + i * TREAD
    pv = [(bx0 + bx1) / 2, (by0 + by1) / 2, (bz0 + bz1) / 2]
    # local box around pivot
    tris = box_tris((-STEP_HALF_W, -i * RISE / 2, -TREAD / 2),
                    (STEP_HALF_W, i * RISE / 2, TREAD / 2))
    mat = "stairs_wood_a" if i % 2 == 1 else "stairs_wood_b"
    PARTS.append(build_part("step_%d" % i, pv, mat, tris))
    COLLIDER_STEPS.append({"step": i,
                           "min": vec([-WIDTH / 2, 0.0, bz0]),
                           "max": vec([WIDTH / 2, i * RISE, bz1])})

# Side stringers: triangular prism, profile (z,y) (-0.9,0) -> (0.9,0) -> (0.9,1.2)
profile = [(Z0, 0.0), (Z0 + DEPTH, 0.0), (Z0 + DEPTH, HEIGHT)]
for side, sx in (("L", 1.0), ("R", -1.0)):
    xa, xb = sorted((sx * STEP_HALF_W, sx * WIDTH / 2.0))
    pv = [(xa + xb) / 2, HEIGHT / 2.0, 0.0]
    lp = [(z, y - pv[1]) for (z, y) in profile]
    c = (0.0, (profile[0][1] + profile[1][1] + profile[2][1]) / 3.0 - pv[1],
         (profile[0][0] + profile[1][0] + profile[2][0]) / 3.0)
    tris = prism_x(xa - pv[0], xb - pv[0], lp, c)
    PARTS.append(build_part("stringer_" + side, pv, "stairs_dark", tris))

parts_json = PARTS
mins = [1e9, 1e9, 1e9]
maxs = [-1e9, -1e9, -1e9]
for p in parts_json:
    pv = p["pivot"]
    for v in p["vertices"]:
        for k in range(3):
            w = pv[k] + v[k]
            mins[k] = min(mins[k], w)
            maxs[k] = max(maxs[k], w)
bounds = {"min": vec(mins), "max": vec(maxs),
          "size": vec([maxs[k] - mins[k] for k in range(3)])}

sim_json = {
    "schema": "sim-asset-v1", "name": "stairs", "kind": "prop",
    "units": "meters", "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
    "pivot": [0.0, 0.0, 0.0],
    "pivot_description": "base center on ground y=0; footprint centered x/z; faces +Z (ascends toward +Z)",
    "bounds": bounds,
    "dimensions": [bounds["size"][0], bounds["size"][1], bounds["size"][2]],
    "collider": "aabb",
    "collider_note": "aabb covers whole stair; stairs need per-step box colliders - see collider_steps metadata (visual-only asset otherwise)",
    "step_count": STEPS, "step_rise": RISE, "step_tread": TREAD,
    "collider_steps": COLLIDER_STEPS,
    "materials": MATERIALS,
    "parts": parts_json,
}

# ---------------------------------------------------------------- Blender scene / exports
def e2b(v):
    return (v[0], -v[2], v[1])


def reset_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    try:
        bpy.context.preferences.filepaths.save_version = 0
    except Exception:
        pass


def make_material(name, spec):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    bsdf = next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    bsdf.inputs["Base Color"].default_value = spec["color"]
    bsdf.inputs["Roughness"].default_value = spec["roughness"]
    mat.diffuse_color = spec["color"]
    return mat


def make_part_object(part, mats, coll):
    me = bpy.data.meshes.new("mesh_" + part["name"])
    verts = [e2b(v) for v in part["vertices"]]
    idx = part["indices"]
    faces = [(idx[i], idx[i + 1], idx[i + 2]) for i in range(0, len(idx), 3)]
    me.from_pydata(verts, [], faces)
    me.update()
    ob = bpy.data.objects.new(part["name"], me)
    coll.objects.link(ob)
    me.materials.append(mats[part["material"]])
    ob.location = e2b(part["pivot"])
    return ob


def render_preview(path):
    scene = bpy.context.scene
    cam_data = bpy.data.cameras.new("preview_cam")
    cam_data.type = "ORTHO"
    cam_data.ortho_scale = 3.1
    cam = bpy.data.objects.new("preview_cam", cam_data)
    scene.collection.objects.link(cam)
    loc = (-2.7, 3.5, 2.2)
    target = (0.0, 0.0, 0.55)
    cam.location = loc
    from mathutils import Vector
    direction = Vector(target) - Vector(loc)
    cam.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam
    # simple ground plane for context (preview only, not exported)
    pm = bpy.data.meshes.new("ground")
    s = 3.0
    pm.from_pydata([(-s, -s, 0), (s, -s, 0), (s, s, 0), (-s, s, 0)], [], [(0, 1, 2, 3)])
    pm.update()
    g = bpy.data.objects.new("ground", pm)
    scene.collection.objects.link(g)
    gm = bpy.data.materials.new("ground_mat")
    gm.diffuse_color = (0.16, 0.135, 0.11, 1.0)
    pm.materials.append(gm)
    world = bpy.data.worlds.new("preview_world")
    world.color = (0.078, 0.066, 0.055)
    scene.world = world
    try:
        scene.render.engine = "BLENDER_WORKBENCH"
    except Exception:
        pass
    try:
        sh = scene.display.shading
        sh.light = "STUDIO"
        sh.color_type = "MATERIAL"
        sh.show_shadows = True
        sh.show_cavity = True
    except Exception:
        pass
    scene.render.resolution_x = 960
    scene.render.resolution_y = 720
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("preview:", path)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--preview", default=None)
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    args = ap.parse_args(argv)
    os.makedirs(OUT_DIR, exist_ok=True)
    json_path = os.path.join(OUT_DIR, BASE + ".json")
    glb_path = os.path.join(OUT_DIR, BASE + ".glb")
    blend_path = os.path.join(OUT_DIR, BASE + ".blend")
    with open(json_path, "w") as f:
        json.dump(sim_json, f, indent=1)
        f.write("\n")
    reset_scene()
    mats = {name: make_material(name, spec) for name, spec in MATERIALS.items()}
    coll = bpy.context.scene.collection
    for part in parts_json:
        make_part_object(part, mats, coll)
    bpy.ops.export_scene.gltf(filepath=glb_path, export_format="GLB", export_apply=True)
    bpy.ops.wm.save_as_mainfile(filepath=blend_path)
    if args.preview:
        render_preview(args.preview)
    tris = sum(p["triangles"] for p in parts_json)
    print("stairs: parts=%d tris=%d verts=%d bounds_size=%s" % (
        len(parts_json), tris, sum(p["vertex_count"] for p in parts_json), bounds["size"]))
    print("wrote:", json_path, glb_path, blend_path)


if __name__ == "__main__":
    main()
