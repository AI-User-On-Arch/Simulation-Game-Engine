#!/usr/bin/env python3
"""Procedural 3D assets for the AI-first Rust simulation engine.

Run (headless, reproducible):
    blender -b --python scripts/blender_assets.py

Outputs (all generated from scratch on every run):
    assets/characters/runner/runner.json   simple mesh + animation JSON
    assets/characters/runner/runner.blend  Blender source scene (reference)
    assets/characters/runner/runner.glb    glTF binary (reference)
    assets/props/crate.json / .blend / .glb
    assets/props/crate_rounded.json / .blend / .glb
    assets/props/box_big.json / .blend / .glb
    assets/props/ramp_wedge.json / .blend / .glb
    assets/manifest.json                   index with sizes/tri counts/sha256

Coordinate system / asset conventions (JSON, "sim-asset-v1"):
  * Right-handed, +Y up, +Z forward, +X = character's left (when facing +Z).
    Blender's native Z-up scene stores the same geometry with
    b = (x, -z, y); export maps back with e = (x, z, -y).
  * Character "runner": height 1.0 unit (y = 0 feet .. y = 1.0 head top),
    pivot at feet center (0, 0, 0), faces +Z. 1.0 unit matches engine entity
    size semantics (a 1.0-unit-tall entity).
  * Runner parts are stored in part-local space centered on the part's rest
    pivot. Each part has a `pivot` in character space. A keyframe transform
    is applied as: vertex_char = pivot + translation + R(euler_deg) * local.
  * Runner animation "run": 20-frame loop at 24 fps (duration 0.8333 s),
    sampled every 2 frames => 11 keyframes at frames 0,2,...,20; frame 20 is
    identical to frame 0. `time = frame / fps`. Per-part transforms are fully
    baked in character space (no hierarchy needed by the renderer).
  * Idle pose uses the same per-part transform convention.
  * Props: pivot at geometric center (AABB center) so they can be placed at
    the engine entity position; +Y up, +Z forward. Physics colliders stay
    AABB regardless of visual bevels (ramp_wedge is visual-only; its collider
    remains the AABB of its vertices).

JSON schema "sim-asset-v1":
{
  "schema": "sim-asset-v1", "name": str, "kind": "character"|"prop",
  "units": "meters", "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
  "pivot": [x,y,z], "bounds": {"min":[x,y,z], "max":[x,y,z], "size":[w,h,d]},
  "materials": {name: {"color":[r,g,b,a], "hex":"#rrggbb", "roughness":f}},
  "parts": [{
    "name": str, "pivot": [x,y,z], "material": str,
    "vertices": [[x,y,z], ...],   # part-local, centered on pivot
    "normals":  [[x,y,z], ...],   # one per vertex (flat-shaded => split verts)
    "indices":  [i0,i1,i2, ...],  # triangle list, CCW outward
    "triangles": int, "vertex_count": int
  }],
  // characters only:
  "animation": {
    "name": "run", "fps": 24, "frames": 20, "loop": true,
    "duration_seconds": 0.833333, "keyframes": [
      {"frame": 0, "time": 0.0, "parts": {
         part_name: {"translation":[dx,dy,dz],
                     "rotation_euler_deg":[rx,ry,rz]} ...}}
    ]
  },
  "idle": {"name":"idle", "parts": {part_name: {...}}},
  // props only:
  "dimensions": [w,h,d], "collider": "aabb"
}
All floats are rounded to 6 decimals; output order is fixed => byte-identical
JSON and GLB across runs on the same Blender version. .blend files are
reference-only: Blender internal metadata makes them non-byte-stable.
"""
import bpy
import bmesh
import json
import math
import os
import hashlib
from mathutils import Vector, Matrix, Euler

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ASSETS = os.path.join(ROOT, "assets")


# ---------------------------------------------------------------- coordinate
def e2b(v):
    """Engine (Y up, +Z fwd) -> Blender (Z up, -Y fwd)."""
    return (v[0], -v[2], v[1])


def b2e(v):
    """Blender (Z up, -Y fwd) -> engine (Y up, +Z fwd)."""
    return (v[0], v[2], -v[1])


def r6(x):
    v = round(float(x), 6)
    return 0.0 if v == 0.0 else v


def vec6(v):
    return [r6(v[0]), r6(v[1]), r6(v[2])]


# ---------------------------------------------------------------- materials
MATERIALS = {
    "runner_metal":   {"color": [0.72, 0.67, 0.61, 1.0], "hex": "#B8ABA0", "roughness": 0.55},
    "runner_dark":    {"color": [0.18, 0.16, 0.14, 1.0], "hex": "#2E2924", "roughness": 0.65},
    "runner_orange":  {"color": [1.00, 0.54, 0.24, 1.0], "hex": "#FF8A3D", "roughness": 0.45},
    "runner_yellow":  {"color": [1.00, 0.76, 0.20, 1.0], "hex": "#FFC233", "roughness": 0.35},
    "crate_wood":     {"color": [0.71, 0.54, 0.35, 1.0], "hex": "#B58A5A", "roughness": 0.78},
    "crate_frame":    {"color": [0.42, 0.31, 0.21, 1.0], "hex": "#6B4F36", "roughness": 0.72},
    "crate_soft":     {"color": [0.87, 0.58, 0.32, 1.0], "hex": "#DE9452", "roughness": 0.55},
    "box_big_dark":   {"color": [0.30, 0.26, 0.22, 1.0], "hex": "#4D4338", "roughness": 0.68},
    "ramp_yellow":    {"color": [1.00, 0.76, 0.20, 1.0], "hex": "#FFC233", "roughness": 0.5},
}


# ---------------------------------------------------------------- scene utils
def reset_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    try:
        bpy.context.preferences.filepaths.save_version = 0
    except Exception:
        pass
    for coll in (bpy.data.meshes, bpy.data.materials, bpy.data.objects):
        for item in list(coll):
            try:
                coll.remove(item)
            except Exception:
                pass


def make_material(name):
    spec = MATERIALS[name]
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = tuple(spec["color"])
    mat.use_nodes = True
    bsdf = next((n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED"), None)
    if bsdf is not None:
        bsdf.inputs["Base Color"].default_value = tuple(spec["color"])
        bsdf.inputs["Roughness"].default_value = spec["roughness"]
    return mat


def add_beveled_box_objects(parts, name):
    """Create one combined flat-shaded mesh object in Blender space.

    parts: list of (center_engine_xyz, size_engine_xyz, bevel, segments).
    Geometry is built around the part-local origin (rest pivot). Each box is
    beveled with its own width so thin details (visor/antenna) stay valid.
    Returns a Blender object whose mesh is in part-local Blender coordinates.
    """
    combined = bmesh.new()
    temps = []
    for idx, (center, size, bevel, seg) in enumerate(parts):
        bm = bmesh.new()
        res = bmesh.ops.create_cube(bm, size=1.0)
        bc = Vector(e2b(center))
        bs = Vector((size[0], size[2], size[1]))  # engine (x,y,z) -> blender (x,z,y)
        for v in res["verts"]:
            v.co = Vector((v.co.x * bs.x, v.co.y * bs.y, v.co.z * bs.z)) + bc
        mesh = bpy.data.meshes.new(f"{name}_box{idx}")
        bm.to_mesh(mesh)
        bm.free()
        obj = bpy.data.objects.new(f"{name}_box{idx}", mesh)
        bpy.context.collection.objects.link(obj)
        if bevel > 0.0:
            # Keep bevel width below half the smallest box extent.
            width = min(bevel, min(size) * 0.42)
            mod = obj.modifiers.new("Bevel", "BEVEL")
            mod.width = width
            mod.segments = seg
            mod.limit_method = "NONE"
            mod.offset_type = "OFFSET"
            mod.harden_normals = False
            bpy.context.view_layer.objects.active = obj
            obj.select_set(True)
            bpy.ops.object.modifier_apply(modifier=mod.name)
            obj.select_set(False)
        combined.from_mesh(obj.data)
        temps.append(obj)
    for obj in temps:
        mesh = obj.data
        bpy.data.objects.remove(obj, do_unlink=True)
        bpy.data.meshes.remove(mesh)
    mesh = bpy.data.meshes.new(name + "_mesh")
    combined.to_mesh(mesh)
    combined.free()
    for poly in mesh.polygons:
        poly.use_smooth = False
    mesh.update()
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    return obj


# ---------------------------------------------------------------- export mesh
def extract_mesh(obj, part_name, pivot_engine, material):
    """Triangulate obj mesh and extract engine-space indexed geometry.

    Vertices are in part-local engine coordinates (centered on pivot).
    Flat shading => corners are split by (position, triangle normal).
    Returns dict for the JSON "parts" entry, plus bounds in engine space.
    """
    mesh = obj.data
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.triangulate(bm, faces=bm.faces[:], quad_method="BEAUTY", ngon_method="BEAUTY")
    bm.to_mesh(mesh)
    bm.free()
    mesh.update()
    mesh.calc_loop_triangles()

    verts = []
    normals = []
    indices = []
    lookup = {}
    minv = [1e9, 1e9, 1e9]
    maxv = [-1e9, -1e9, -1e9]
    for tri in mesh.loop_triangles:
        iv = list(tri.vertices)
        p = [Vector(b2e(mesh.vertices[k].co)) for k in iv]
        for k in range(3):
            c = p[k]
            for a in range(3):
                minv[a] = min(minv[a], c[a])
                maxv[a] = max(maxv[a], c[a])
        n = (p[1] - p[0]).cross(p[2] - p[0])
        if n.length < 1e-12:
            n = Vector((0.0, 1.0, 0.0))
        else:
            n.normalize()
        nk = (r6(n.x), r6(n.y), r6(n.z))
        for k in range(3):
            pk = (r6(p[k].x), r6(p[k].y), r6(p[k].z))
            key = (pk, nk)
            idx = lookup.get(key)
            if idx is None:
                idx = len(verts)
                lookup[key] = idx
                verts.append([pk[0], pk[1], pk[2]])
                normals.append([nk[0], nk[1], nk[2]])
            indices.append(idx)
    return {
        "entry": {
            "name": part_name,
            "pivot": vec6(pivot_engine),
            "material": material,
            "vertices": verts,
            "normals": normals,
            "indices": indices,
            "triangles": len(indices) // 3,
            "vertex_count": len(verts),
        },
        "min": minv,
        "max": maxv,
    }


def finalize_part(obj, part_name, pivot_engine, material, mat_obj):
    """Extract geometry, assign material, place object at rest pivot."""
    obj.data.materials.clear()
    obj.data.materials.append(mat_obj)
    data = extract_mesh(obj, part_name, pivot_engine, material)
    obj.location = Vector(e2b(pivot_engine))
    return data


def write_json(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, sort_keys=False)
        f.write("\n")


def save_blend_glb(base_no_ext, filepath_note=True):
    blend_path = base_no_ext + ".blend"
    glb_path = base_no_ext + ".glb"
    # Save with relative/clean state; .blend reference only.
    bpy.ops.wm.save_as_mainfile(filepath=blend_path, check_existing=False)
    bpy.ops.export_scene.gltf(
        filepath=glb_path,
        export_format="GLB",
        export_cameras=False,
        export_lights=False,
        export_apply=True,
    )
    return blend_path, glb_path


# ---------------------------------------------------------------- runner rig
RUNNER_PIVOTS = {
    "pelvis": (0.0, 0.44, 0.0),
    "torso": (0.0, 0.52, 0.0),
    "head": (0.0, 0.84, 0.0),
    "visor": (0.0, 0.90, 0.085),
    "arm_L": (0.22, 0.78, 0.0),
    "arm_R": (-0.22, 0.78, 0.0),
    "leg_L": (0.085, 0.44, 0.0),
    "leg_R": (-0.085, 0.44, 0.0),
}
RUNNER_PARENTS = {
    "pelvis": None,
    "torso": "pelvis",
    "head": "torso",
    "visor": "head",
    "arm_L": "torso",
    "arm_R": "torso",
    "leg_L": "pelvis",
    "leg_R": "pelvis",
}
RUNNER_ORDER = ["pelvis", "torso", "head", "visor", "arm_L", "arm_R", "leg_L", "leg_R"]

# Boxes are part-local (relative to the part rest pivot), engine coords
# (+Y up, +Z forward, +X character-left). Sizes are full extents.
RUNNER_SPECS = {
    "pelvis": {
        "material": "runner_dark",
        "boxes": [((0.0, 0.02, 0.0), (0.24, 0.12, 0.18), 0.018, 1)],
    },
    "torso": {
        "material": "runner_orange",
        "boxes": [((0.0, 0.16, 0.0), (0.34, 0.32, 0.20), 0.028, 1)],
    },
    "head": {
        "material": "runner_metal",
        "boxes": [
            ((0.0, 0.06, 0.0), (0.19, 0.12, 0.17), 0.02, 1),
            ((0.055, 0.14, 0.0), (0.03, 0.04, 0.03), 0.004, 1),  # antenna (top y=1.0)
        ],
    },
    "visor": {
        "material": "runner_yellow",
        "boxes": [((0.0, 0.0, 0.0), (0.14, 0.035, 0.025), 0.006, 1)],
    },
    "arm_L": {
        "material": "runner_metal",
        "boxes": [
            ((0.0, -0.17, 0.0), (0.10, 0.34, 0.12), 0.018, 1),
            ((0.0, -0.36, 0.01), (0.085, 0.07, 0.10), 0.014, 1),  # hand
        ],
    },
    "arm_R": {
        "material": "runner_metal",
        "boxes": [
            ((0.0, -0.17, 0.0), (0.10, 0.34, 0.12), 0.018, 1),
            ((0.0, -0.36, 0.01), (0.085, 0.07, 0.10), 0.014, 1),
        ],
    },
    "leg_L": {
        "material": "runner_dark",
        "boxes": [
            ((0.0, -0.16, 0.0), (0.12, 0.32, 0.14), 0.02, 1),
            ((0.0, -0.38, 0.04), (0.13, 0.12, 0.24), 0.02, 1),  # boot, bottom y=0
        ],
    },
    "leg_R": {
        "material": "runner_dark",
        "boxes": [
            ((0.0, -0.16, 0.0), (0.12, 0.32, 0.14), 0.02, 1),
            ((0.0, -0.38, 0.04), (0.13, 0.12, 0.24), 0.02, 1),
        ],
    },
}


def rot_x_deg(deg):
    return Matrix.Rotation(math.radians(deg), 3, "X")


def euler_xyz_deg(mat3):
    e = mat3.to_euler("XYZ")
    return [r6(math.degrees(e.x)), r6(math.degrees(e.y)), r6(math.degrees(e.z))]


def solve_runner_pose(angles_deg, translations):
    """Bake hierarchical joint rotations into flat per-part transforms.

    All articulation here is about the engine +X axis, so world rotations are
    exactly additive X angles (kept exact in degrees, no euler drift).
    Returns {part: {"translation": [..], "rotation_euler_deg": [..]}} where
    vertex_char = rest_pivot + translation + R(euler) * local_vertex.
    """
    world = {}
    world_angle = {}
    for name in RUNNER_ORDER:
        pivot = Vector(RUNNER_PIVOTS[name])
        angle = float(angles_deg.get(name, 0.0))
        t_local = Vector(translations.get(name, (0.0, 0.0, 0.0)))
        parent = RUNNER_PARENTS[name]
        if parent is None:
            pw = pivot + t_local
            total = angle
        else:
            ppw, pangle = world[parent]
            rpw = Matrix.Rotation(math.radians(pangle), 3, "X")
            pw = ppw + rpw @ (pivot - Vector(RUNNER_PIVOTS[parent])) + t_local
            total = pangle + angle
        world[name] = (pw, total)
        world_angle[name] = total
    out = {}
    for name in RUNNER_ORDER:
        pw, total = world[name]
        rest = Vector(RUNNER_PIVOTS[name])
        # Normalize into (-180, 180] for a compact, exact representation.
        norm = ((total + 180.0) % 360.0) - 180.0
        if norm == -180.0:
            norm = 180.0
        out[name] = {
            "translation": vec6(pw - rest),
            "rotation_euler_deg": [r6(norm), 0.0, 0.0],
        }
    return out


RUN_FRAMES = 20
RUN_FPS = 24
RUN_KEY_STEP = 2


def run_pose_at(frame):
    phase = 2.0 * math.pi * frame / RUN_FRAMES
    s = math.sin(phase)
    leg_amp = 42.0
    arm_amp = 34.0
    angles = {
        "torso": 8.0 + 1.5 * math.sin(2.0 * phase),
        "head": -5.0,
        "arm_L": arm_amp * s,
        "arm_R": -arm_amp * s,
        "leg_L": -leg_amp * s,
        "leg_R": leg_amp * s,
    }
    bob = 0.018 * (0.5 - 0.5 * math.cos(2.0 * phase))
    return solve_runner_pose(angles, {"pelvis": (0.0, bob, 0.0)})


def idle_pose():
    return solve_runner_pose(
        {"torso": 1.5, "head": -1.0, "arm_L": 2.0, "arm_R": -2.0},
        {"pelvis": (0.0, 0.0, 0.0)},
    )


def build_runner():
    reset_scene()
    scene = bpy.context.scene
    scene.render.fps = RUN_FPS
    scene.frame_start = 0
    scene.frame_end = RUN_FRAMES
    mats = {n: make_material(n) for n in set(s["material"] for s in RUNNER_SPECS.values())}
    objects = {}
    parts_json = []
    gmin = [1e9, 1e9, 1e9]
    gmax = [-1e9, -1e9, -1e9]
    for name in RUNNER_ORDER:
        spec = RUNNER_SPECS[name]
        pivot = RUNNER_PIVOTS[name]
        obj = add_beveled_box_objects(spec["boxes"], name)
        data = finalize_part(obj, name, pivot, spec["material"], mats[spec["material"]])
        parts_json.append(data["entry"])
        objects[name] = obj
        for a in range(3):
            gmin[a] = min(gmin[a], pivot[a] + data["min"][a])
            gmax[a] = max(gmax[a], pivot[a] + data["max"][a])

    # Sample run keyframes (frames 0,2,...,20; 20 == 0) and bake to JSON.
    keyframes_json = []
    key_frames = list(range(0, RUN_FRAMES + 1, RUN_KEY_STEP))
    poses = {f: run_pose_at(f) for f in key_frames}
    for frame in key_frames:
        keyframes_json.append({
            "frame": frame,
            "time": r6(frame / RUN_FPS),
            "parts": poses[frame],
        })

    # Insert Blender keyframes (reference .blend/.glb animation).
    C = Matrix(((1, 0, 0), (0, 0, -1), (0, 1, 0)))
    CT = C.transposed()
    for frame in key_frames:
        pose = poses[frame]
        for name in RUNNER_ORDER:
            obj = objects[name]
            tr = pose[name]
            rest = Vector(RUNNER_PIVOTS[name])
            world_pivot = rest + Vector(tr["translation"])
            obj.location = Vector(e2b(world_pivot))
            e = tr["rotation_euler_deg"]
            Re = Euler((math.radians(e[0]), math.radians(e[1]), math.radians(e[2])), "XYZ").to_matrix()
            Rb = C @ Re @ CT
            obj.rotation_mode = "XYZ"
            obj.rotation_euler = Rb.to_euler("XYZ")
            obj.keyframe_insert(data_path="location", frame=frame)
            obj.keyframe_insert(data_path="rotation_euler", frame=frame)
    # Leave the scene in the idle pose at frame 0? Use run frame 0 for preview.
    scene.frame_set(0)

    bounds = {
        "min": [r6(v) for v in gmin],
        "max": [r6(v) for v in gmax],
        "size": [r6(gmax[a] - gmin[a]) for a in range(3)],
    }
    document = {
        "schema": "sim-asset-v1",
        "name": "runner",
        "kind": "character",
        "units": "meters",
        "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
        "pivot": [0.0, 0.0, 0.0],
        "pivot_description": "feet center on ground plane y=0; height 1.0; faces +Z",
        "bounds": bounds,
        "materials": {k: MATERIALS[k] for k in sorted(mats.keys())},
        "parts": parts_json,
        "animation": {
            "name": "run",
            "fps": RUN_FPS,
            "frames": RUN_FRAMES,
            "frame_duration_seconds": r6(1.0 / RUN_FPS),
            "duration_seconds": r6(RUN_FRAMES / RUN_FPS),
            "loop": True,
            "keyframe_step": RUN_KEY_STEP,
            "keyframe_eval": "linear interpolation of translation and rotation_euler_deg between adjacent keyframes; wrap frame 20 -> 0",
            "keyframes": keyframes_json,
        },
        "idle": {"name": "idle", "parts": idle_pose()},
    }
    base = os.path.join(ASSETS, "characters", "runner", "runner")
    os.makedirs(os.path.dirname(base), exist_ok=True)
    write_json(base + ".json", document)
    blend, glb = save_blend_glb(base)
    return document, base + ".json", blend, glb


# ---------------------------------------------------------------- props
def add_beveled_prism_object(verts_engine, faces, bevel, segments, name):
    bm = bmesh.new()
    bverts = [bm.verts.new(Vector(e2b(v))) for v in verts_engine]
    bm.verts.ensure_lookup_table()
    for f in faces:
        bm.faces.new([bverts[i] for i in f])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces[:])
    mesh = bpy.data.meshes.new(name + "_mesh")
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    if bevel > 0.0:
        mod = obj.modifiers.new("Bevel", "BEVEL")
        mod.width = bevel
        mod.segments = segments
        mod.limit_method = "NONE"
        mod.offset_type = "OFFSET"
        bpy.context.view_layer.objects.active = obj
        obj.select_set(True)
        bpy.ops.object.modifier_apply(modifier=mod.name)
        obj.select_set(False)
    for poly in obj.data.polygons:
        poly.use_smooth = False
    obj.data.update()
    return obj


def build_prop(name, parts_spec, collider_note="aabb"):
    """parts_spec: list of {name, material, boxes? or prism?}. Pivot = origin."""
    reset_scene()
    used_mats = sorted(set(p["material"] for p in parts_spec))
    mats = {m: make_material(m) for m in used_mats}
    parts_json = []
    gmin = [1e9, 1e9, 1e9]
    gmax = [-1e9, -1e9, -1e9]
    for pspec in parts_spec:
        if "prism" in pspec:
            pr = pspec["prism"]
            obj = add_beveled_prism_object(pr["verts"], pr["faces"], pr["bevel"], pr["segments"], pspec["name"])
        else:
            obj = add_beveled_box_objects(pspec["boxes"], pspec["name"])
        data = finalize_part(obj, pspec["name"], (0.0, 0.0, 0.0), pspec["material"], mats[pspec["material"]])
        parts_json.append(data["entry"])
        for a in range(3):
            gmin[a] = min(gmin[a], data["min"][a])
            gmax[a] = max(gmax[a], data["max"][a])
    bounds = {
        "min": [r6(v) for v in gmin],
        "max": [r6(v) for v in gmax],
        "size": [r6(gmax[a] - gmin[a]) for a in range(3)],
    }
    document = {
        "schema": "sim-asset-v1",
        "name": name,
        "kind": "prop",
        "units": "meters",
        "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
        "pivot": [0.0, 0.0, 0.0],
        "pivot_description": "geometric/AABB center; +Y up, +Z forward",
        "bounds": bounds,
        "dimensions": bounds["size"],
        "collider": "aabb",
        "collider_note": collider_note,
        "materials": {m: MATERIALS[m] for m in used_mats},
        "parts": parts_json,
    }
    base = os.path.join(ASSETS, "props", name)
    os.makedirs(os.path.dirname(base), exist_ok=True)
    write_json(base + ".json", document)
    blend, glb = save_blend_glb(base)
    return document, base + ".json", blend, glb


WEDGE_VERTS = [
    (-0.40, -0.15, -0.30), (-0.40, 0.15, -0.30), (-0.40, -0.15, 0.30),
    (0.40, -0.15, -0.30), (0.40, 0.15, -0.30), (0.40, -0.15, 0.30),
]
WEDGE_FACES = [
    (0, 2, 5, 3),  # bottom
    (0, 3, 4, 1),  # back (high vertical face at z=-0.3)
    (1, 4, 5, 2),  # sloped ramp face (high back -> low front)
    (0, 1, 2),     # left side
    (3, 5, 4),     # right side
]

PROP_SPECS = {
    "crate": [
        {"name": "body", "material": "crate_wood",
         "boxes": [((0.0, 0.0, 0.0), (0.56, 0.56, 0.56), 0.025, 1)]},
        {"name": "frame", "material": "crate_frame",
         "boxes": [
             ((0.27, 0.0, 0.27), (0.06, 0.60, 0.06), 0.01, 1),
             ((0.27, 0.0, -0.27), (0.06, 0.60, 0.06), 0.01, 1),
             ((-0.27, 0.0, 0.27), (0.06, 0.60, 0.06), 0.01, 1),
             ((-0.27, 0.0, -0.27), (0.06, 0.60, 0.06), 0.01, 1),
         ]},
    ],
    "crate_rounded": [
        {"name": "body", "material": "crate_soft",
         "boxes": [((0.0, 0.0, 0.0), (0.60, 0.60, 0.60), 0.09, 3)]},
    ],
    "box_big": [
        {"name": "body", "material": "box_big_dark",
         "boxes": [((0.0, 0.0, 0.0), (1.20, 0.80, 1.00), 0.04, 1)]},
    ],
    "ramp_wedge": [
        {"name": "body", "material": "ramp_yellow",
         "prism": {"verts": WEDGE_VERTS, "faces": WEDGE_FACES, "bevel": 0.02, "segments": 1}},
    ],
}


# ---------------------------------------------------------------- manifest
def rel(path):
    return os.path.relpath(path, ROOT).replace(os.sep, "/")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


def file_info(path):
    ext = os.path.splitext(path)[1].lstrip(".")
    info = {"path": rel(path)}
    # .blend files carry Blender-internal non-deterministic metadata (bytes
    # vary slightly, hashes differ); JSON and GLB are byte-stable and hashed.
    if ext == "blend":
        info["bytes"] = "unstable (reference only)"
    else:
        info["bytes"] = os.path.getsize(path)
        info["sha256"] = sha256_file(path)
    return info


def summarize_character(doc, paths):
    tris = sum(p["triangles"] for p in doc["parts"])
    vcount = sum(p["vertex_count"] for p in doc["parts"])
    entry = {
        "name": doc["name"],
        "kind": "character",
        "tris": tris,
        "verts": vcount,
        "parts": len(doc["parts"]),
        "bounds": doc["bounds"],
        "animation": {
            "name": doc["animation"]["name"],
            "frames": doc["animation"]["frames"],
            "fps": doc["animation"]["fps"],
            "keyframes": len(doc["animation"]["keyframes"]),
            "loop": doc["animation"]["loop"],
        },
        "files": {
            os.path.splitext(os.path.basename(p))[1].lstrip("."): file_info(p)
            for p in paths
        },
    }
    return entry


def summarize_prop(doc, paths):
    tris = sum(p["triangles"] for p in doc["parts"])
    vcount = sum(p["vertex_count"] for p in doc["parts"])
    return {
        "name": doc["name"],
        "kind": "prop",
        "tris": tris,
        "verts": vcount,
        "parts": len(doc["parts"]),
        "bounds": doc["bounds"],
        "collider": doc["collider"],
        "files": {
            os.path.splitext(os.path.basename(p))[1].lstrip("."): file_info(p)
            for p in paths
        },
    }


def main():
    os.makedirs(ASSETS, exist_ok=True)
    entries = []
    doc, jpath, blend, glb = build_runner()
    entries.append(summarize_character(doc, [jpath, blend, glb]))
    for name in ["crate", "crate_rounded", "box_big", "ramp_wedge"]:
        note = "aabb (visual wedge only; collider stays the AABB of the mesh)"
        doc, jpath, blend, glb = build_prop(name, PROP_SPECS[name], collider_note=note if name == "ramp_wedge" else "aabb")
        entries.append(summarize_prop(doc, [jpath, blend, glb]))
    manifest = {
        "schema": "sim-asset-manifest-v1",
        "generator": "scripts/blender_assets.py",
        "blender_version": bpy.app.version_string,
        "reproduce": "blender -b --python scripts/blender_assets.py",
        "determinism": "JSON and GLB outputs are byte-identical across runs; .blend files are reference-only and carry Blender-internal metadata (hashes omitted).",
        "assets": entries,
    }
    write_json(os.path.join(ASSETS, "manifest.json"), manifest)
    print("[blender_assets] generated", len(entries), "assets under", ASSETS)


if __name__ == "__main__":
    main()
