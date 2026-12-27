#!/usr/bin/env python3
"""Prop asset batch (sim-asset-v1), standalone low-poly props in warm palette.
Run: blender -b -P scripts/blender_props.py [-- --preview-prefix /tmp/opencode/props]
Outputs assets/props/<name>/<name>.{json,glb,blend} and updates only the new
entries in assets/manifest.json (existing entries untouched).
Assets: wall, wall_tall, bridge, elevator_platform, button, door,
wall_curved, conveyor. Pivot: base center on ground y=0, +Y up, faces +Z.
Does not modify scripts/blender_assets.py, scripts/blender_stairs.py or any
existing asset files; deterministic (JSON/GLB byte-stable, .blend reference-only).
"""
import argparse, hashlib, json, math, os, sys
import bpy

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROPS_DIR = os.path.join(ROOT, "assets", "props")
MANIFEST = os.path.join(ROOT, "assets", "manifest.json")
AXES = {"up": "+Y", "forward": "+Z", "right": "-X"}

PALETTE = {
    "wood_light":    {"color": [0.824, 0.545, 0.290, 1.0], "hex": "#D28B4A", "roughness": 0.60},
    "wood_mid":      {"color": [0.722, 0.455, 0.235, 1.0], "hex": "#B8743C", "roughness": 0.60},
    "wood_dark":     {"color": [0.361, 0.310, 0.263, 1.0], "hex": "#5C4F43", "roughness": 0.70},
    "stone_light":   {"color": [0.788, 0.717, 0.620, 1.0], "hex": "#C9B79E", "roughness": 0.80},
    "stone_mid":     {"color": [0.549, 0.482, 0.400, 1.0], "hex": "#8C7B66", "roughness": 0.80},
    "frame_dark":    {"color": [0.227, 0.200, 0.169, 1.0], "hex": "#3A332B", "roughness": 0.65},
    "belt_dark":     {"color": [0.125, 0.110, 0.094, 1.0], "hex": "#201C18", "roughness": 0.55},
    "accent_yellow": {"color": [1.000, 0.761, 0.200, 1.0], "hex": "#FFC233", "roughness": 0.45},
    "accent_orange": {"color": [1.000, 0.541, 0.239, 1.0], "hex": "#FF8A3D", "roughness": 0.45},
    "accent_red":    {"color": [0.937, 0.357, 0.357, 1.0], "hex": "#EF5B5B", "roughness": 0.50},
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
    cx = (a[0] + b[0] + c[0]) / 3 - center[0]
    cy = (a[1] + b[1] + c[1]) / 3 - center[1]
    cz = (a[2] + b[2] + c[2]) / 3 - center[2]
    if n[0] * cx + n[1] * cy + n[2] * cz < 0:
        b, c = c, b
        n = (-n[0], -n[1], -n[2])
    ln = math.sqrt(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]) or 1.0
    tris.append(((a, b, c), (n[0] / ln, n[1] / ln, n[2] / ln)))


def quad(tris, p0, p1, p2, p3, center):
    emit(tris, p0, p1, p2, center)
    emit(tris, p0, p2, p3, center)


def box_tris(minv, maxv):
    x0, y0, z0 = minv
    x1, y1, z1 = maxv
    v = [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1),
         (x0, y1, z0), (x1, y1, z0), (x1, y1, z1), (x0, y1, z1)]
    c = ((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2)
    tris = []
    for q in [(0, 1, 2, 3), (4, 7, 6, 5), (0, 4, 5, 1),
              (3, 2, 6, 7), (0, 3, 7, 4), (1, 5, 6, 2)]:
        a, b, cc, d = [v[i] for i in q]
        quad(tris, a, b, cc, d, c)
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


class Asset:
    def __init__(self, name):
        self.name = name
        self.parts = []
        self.mats = set()

    def add(self, name, mat, minv, maxv, pivot=None):
        x0, y0, z0 = minv
        x1, y1, z1 = maxv
        if pivot is None:
            pivot = ((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2)
        loc = (x0 - pivot[0], y0 - pivot[1], z0 - pivot[2])
        loc1 = (x1 - pivot[0], y1 - pivot[1], z1 - pivot[2])
        self.mats.add(mat)
        self.parts.append(build_part(name, pivot, mat, box_tris(loc, loc1)))
        return self

    def add_tris(self, name, mat, pivot, tris):
        local = []
        for tri, n in tris:
            local.append((tuple((p[0] - pivot[0], p[1] - pivot[1], p[2] - pivot[2]) for p in tri), n))
        self.mats.add(mat)
        self.parts.append(build_part(name, pivot, mat, local))
        return self

    def bounds(self):
        mins = [1e9, 1e9, 1e9]
        maxs = [-1e9, -1e9, -1e9]
        for p in self.parts:
            pv = p["pivot"]
            for v in p["vertices"]:
                for k in range(3):
                    w = pv[k] + v[k]
                    mins[k] = min(mins[k], w)
                    maxs[k] = max(maxs[k], w)
        return {"min": vec(mins), "max": vec(maxs),
                "size": vec([maxs[k] - mins[k] for k in range(3)])}


def arc_shell(r_in, r_out, y0, y1, a0_deg, a1_deg, segs):
    """Solid arc section around +Y axis (θ measured from +X toward +Z)."""
    tris = []
    ring_in, ring_out = [], []
    for i in range(segs + 1):
        t = math.radians(a0_deg + (a1_deg - a0_deg) * i / segs)
        c, s = math.cos(t), math.sin(t)
        ring_in.append((r_in * c, r_in * s))
        ring_out.append((r_out * c, r_out * s))
    cx = (r_in + r_out) * 0.5 * math.cos(math.radians((a0_deg + a1_deg) * 0.5))
    cz = (r_in + r_out) * 0.5 * math.sin(math.radians((a0_deg + a1_deg) * 0.5))
    center = (cx, (y0 + y1) * 0.5, cz)
    for i in range(segs):
        (xi0, zi0), (xi1, zi1) = ring_in[i], ring_in[i + 1]
        (xo0, zo0), (xo1, zo1) = ring_out[i], ring_out[i + 1]
        # outer wall
        quad(tris, (xo0, y0, zo0), (xo1, y0, zo1), (xo1, y1, zo1), (xo0, y1, zo0), center)
        # inner wall
        quad(tris, (xi0, y0, zi0), (xi0, y1, zi0), (xi1, y1, zi1), (xi1, y0, zi1), center)
        # top and bottom
        quad(tris, (xi0, y1, zi0), (xo0, y1, zo0), (xo1, y1, zo1), (xi1, y1, zi1), center)
        quad(tris, (xi0, y0, zi0), (xi1, y0, zi1), (xo1, y0, zo1), (xo0, y0, zo0), center)
    # end caps
    for (xi, zi), (xo, zo) in ((ring_in[0], ring_out[0]), (ring_in[-1], ring_out[-1])):
        quad(tris, (xi, y0, zi), (xo, y0, zo), (xo, y1, zo), (xi, y1, zi),
             ((xi + xo) * 0.5, (y0 + y1) * 0.5, (zi + zo) * 0.5))
    return tris


def build_wall():
    a = Asset("wall")
    a.add("base", "stone_mid", (-0.86, 0.0, -0.125), (0.86, 0.10, 0.125))
    a.add("panel", "wood_mid", (-0.86, 0.10, -0.08), (0.86, 0.96, 0.08))
    a.add("band", "wood_dark", (-0.86, 0.42, -0.095), (0.86, 0.50, 0.095))
    a.add("cap", "stone_light", (-0.86, 0.96, -0.125), (0.86, 1.0, 0.125))
    a.add("pillar_L", "wood_dark", (-1.0, 0.0, -0.125), (-0.86, 1.0, 0.125))
    a.add("pillar_R", "wood_dark", (0.86, 0.0, -0.125), (1.0, 1.0, 0.125))
    return a


def build_wall_tall():
    a = Asset("wall_tall")
    a.add("base", "stone_mid", (-0.86, 0.0, -0.125), (0.86, 0.10, 0.125))
    a.add("panel_lower", "wood_mid", (-0.86, 0.10, -0.08), (0.86, 0.98, 0.08))
    a.add("band", "wood_dark", (-0.86, 0.98, -0.095), (0.86, 1.06, 0.095))
    a.add("panel_upper", "wood_light", (-0.86, 1.06, -0.08), (0.86, 1.90, 0.08))
    a.add("cap", "stone_light", (-0.86, 1.90, -0.125), (0.86, 2.0, 0.125))
    a.add("pillar_L", "wood_dark", (-1.0, 0.0, -0.125), (-0.86, 2.0, 0.125))
    a.add("pillar_R", "wood_dark", (0.86, 0.0, -0.125), (1.0, 2.0, 0.125))
    return a


def build_bridge():
    a = Asset("bridge")
    a.add("deck", "wood_mid", (-1.5, 0.0, -0.40), (1.5, 0.15, 0.40))
    a.add("rail_left", "wood_dark", (-1.42, 0.24, -0.40), (1.42, 0.30, -0.34))
    a.add("rail_right", "wood_dark", (-1.42, 0.24, 0.34), (1.42, 0.30, 0.40))
    for i, (x0, x1, zn) in enumerate(
            [(-1.50, -1.42, -0.40), (1.42, 1.50, -0.40),
             (-1.50, -1.42, 0.34), (1.42, 1.50, 0.34)], 1):
        a.add("post_%d" % i, "wood_light", (x0, 0.15, zn), (x1, 0.30, zn + 0.06))
    return a


def build_elevator_platform():
    a = Asset("elevator_platform")
    a.add("underside", "frame_dark", (-0.60, 0.0, -0.60), (0.60, 0.06, 0.60))
    a.add("deck", "wood_light", (-0.54, 0.06, -0.54), (0.54, 0.12, 0.54))
    a.add("edge_xpos", "accent_yellow", (0.54, 0.06, -0.60), (0.60, 0.14, 0.60))
    a.add("edge_xneg", "accent_yellow", (-0.60, 0.06, -0.60), (-0.54, 0.14, 0.60))
    a.add("edge_zpos", "accent_yellow", (-0.54, 0.06, 0.54), (0.54, 0.14, 0.60))
    a.add("edge_zneg", "accent_yellow", (-0.54, 0.06, -0.60), (0.54, 0.14, -0.54))
    for nm, sx, sz in (("post_xpos_zpos", 1, 1), ("post_xneg_zpos", -1, 1),
                       ("post_xpos_zneg", 1, -1), ("post_xneg_zneg", -1, -1)):
        x0, x1 = sorted((sx * 0.60, sx * 0.50))
        z0, z1 = sorted((sz * 0.60, sz * 0.50))
        a.add(nm, "frame_dark", (x0, 0.14, z0), (x1, 1.15, z1))
    return a


def build_button():
    a = Asset("button")
    a.add("base", "frame_dark", (-0.20, 0.0, -0.20), (0.20, 0.06, 0.20))
    a.add("cap", "accent_yellow", (-0.12, 0.06, -0.12), (0.12, 0.11, 0.12))
    return a


def build_door():
    a = Asset("door")
    a.add("panel", "wood_light", (-0.42, 0.08, -0.04), (0.42, 1.52, 0.04))
    a.add("trim_left", "wood_dark", (-0.50, 0.0, -0.06), (-0.42, 1.60, 0.06))
    a.add("trim_right", "wood_dark", (0.42, 0.0, -0.06), (0.50, 1.60, 0.06))
    a.add("trim_top", "wood_dark", (-0.42, 1.52, -0.06), (0.42, 1.60, 0.06))
    a.add("trim_bottom", "wood_dark", (-0.42, 0.0, -0.06), (0.42, 0.08, 0.06))
    a.add("handle_front", "accent_orange", (0.31, 0.66, 0.04), (0.37, 0.94, 0.06))
    a.add("handle_back", "accent_orange", (0.31, 0.66, -0.06), (0.37, 0.94, -0.04))
    return a


def build_wall_curved():
    a = Asset("wall_curved")
    piv = (0.0, 0.0, 0.0)
    a.add_tris("base_trim", "wood_dark", piv, arc_shell(1.0, 1.25, 0.0, 0.12, 0.0, 90.0, 8))
    a.add_tris("arc_body", "wood_mid", piv, arc_shell(1.0, 1.21, 0.12, 0.88, 0.0, 90.0, 8))
    a.add_tris("cap_trim", "stone_light", piv, arc_shell(1.0, 1.25, 0.88, 1.0, 0.0, 90.0, 8))
    return a


def arrow_prism(x_half, z_tip, z_base, y0, y1):
    """Flat triangular prism in XZ plane pointing +Z (3 verts extruded in Y)."""
    tris = []
    p = [(-x_half, z_base), (x_half, z_base), (0.0, z_tip)]
    c = (0.0, (y0 + y1) * 0.5, (z_tip + 2 * z_base) / 3.0)
    top = [(p[i][0], y1, p[i][1]) for i in range(3)]
    bot = [(p[i][0], y0, p[i][1]) for i in range(3)]
    emit(tris, top[0], top[1], top[2], c)
    emit(tris, bot[0], bot[2], bot[1], c)
    for i in range(3):
        j = (i + 1) % 3
        quad(tris, bot[i], bot[j], top[j], top[i], c)
    return tris


def build_conveyor():
    a = Asset("conveyor")
    a.add("frame", "frame_dark", (-0.45, 0.0, -0.96), (0.45, 0.12, 0.96))
    a.add("side_frame_L", "wood_mid", (-0.45, 0.12, -1.0), (-0.37, 0.26, 1.0))
    a.add("side_frame_R", "wood_mid", (0.37, 0.12, -1.0), (0.45, 0.26, 1.0))
    a.add("belt", "belt_dark", (-0.37, 0.12, -0.96), (0.37, 0.27, 0.96))
    a.add("roller_back", "wood_dark", (-0.36, 0.12, -1.0), (0.36, 0.27, -0.92))
    a.add("roller_front", "wood_dark", (-0.36, 0.12, 0.92), (0.36, 0.27, 1.0))
    arrows = []
    for zc in (-0.72, -0.36, 0.0, 0.36, 0.72):
        arrows += arrow_prism(0.20, zc + 0.13, zc - 0.08, 0.27, 0.28)
    a.add_tris("arrows", "accent_orange", (0.0, 0.275, 0.0), arrows)
    return a


POSTS = ["post_xpos_zpos", "post_xneg_zpos", "post_xpos_zneg", "post_xneg_zneg"]
SPECS = {
    "wall": dict(build=build_wall, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; spans X (length 2.0 along X); thickness 0.25 along Z; faces +Z",
        note="aabb covers whole wall panel (2.0 x 1.0 x 0.25)",
        metadata={"length": 2.0, "height": 1.0, "thickness": 0.25}),
    "wall_tall": dict(build=build_wall_tall, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; spans X (length 2.0 along X); thickness 0.25 along Z; height 2.0; faces +Z",
        note="aabb covers whole wall panel (2.0 x 2.0 x 0.25)",
        metadata={"length": 2.0, "height": 2.0, "thickness": 0.25}),
    "bridge": dict(build=build_bridge, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; spans X (length 3.0, walk direction along X); width 0.8 along Z; low rails on both Z sides; pivot at mid-span ground",
        note="collider hint: aabb slab covers deck only (3.0 x 0.15 x 0.8, walk surface y=0.15); rails and posts are visual-only",
        metadata={"deck_thickness": 0.15, "walk_surface_y": 0.15,
                  "deck_size": [3.0, 0.15, 0.8], "rail_height": 0.15, "spans": "X",
                  "visual_only_parts": ["rail_left", "rail_right", "post_1", "post_2", "post_3", "post_4"]}),
    "elevator_platform": dict(build=build_elevator_platform, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square platform 1.2 x 1.2, recessed deck top y=0.12, yellow edge trim top y=0.14, four corner posts rise to y=1.15 (visual only); faces +Z",
        note="aabb covers whole platform incl. corner posts (1.2 x 1.15 x 1.2); corner posts are visual only, deck/trim is collision surface",
        metadata={"kind": "elevator", "corner_posts_visual_only": True, "deck_top_y": 0.12,
                  "edge_trim_top_y": 0.14, "underside_y": 0.0, "post_count": 4, "post_parts": POSTS}),
    "button": dict(build=build_button, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square base 0.4 x 0.4, cap centered on top (0.24 x 0.05 x 0.24); press direction -Y (down)",
        note="aabb covers base+cap (0.4 x 0.11 x 0.4); cap part moves along press_axis by press_travel (0.04); base static",
        metadata={"cap_part": "cap", "press_axis": "y", "press_dir": "-Y", "press_travel": 0.04}),
    "door": dict(build=build_door, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; panel 1.0 wide (X) x 1.6 high (Y) x 0.12 thick (Z); hinge edge at left (-X); swing door: pivot at hinge [-0.5, 0, 0], rotate about +Y",
        note="aabb covers closed door (1.0 x 1.6 x 0.12); open_mode swing: rotate whole asset about hinge_pivot [-0.5, 0, 0] around hinge_axis y by open_angle_deg 90 -> panel swings toward -Z (away from the +Z front face)",
        metadata={"open_mode": "swing", "hinge_axis": "y", "hinge_pivot": [-0.5, 0.0, 0.0],
                  "open_angle_deg": 90, "open_dir": "-Z", "hinge_edge": "left (-X)",
                  "handle_parts": ["handle_front", "handle_back"]}),
    "wall_curved": dict(build=build_wall_curved, pivot=[0.0, 0.0, 0.0],
        desc="pivot [0,0,0] is the ARC CENTER on the ground, not on the wall; 90-degree arc sweeps from +X toward +Z with inner radius 1.0, thickness 0.25, height 1.0; wall occupies x 0..1.25, z 0..1.25",
        note="collider hint: aabb covers arc bounds (1.25 x 1.0 x 1.25); ideal collider is an arc/segmented hull following the 8 facets (see metadata); chaining: 4 copies rotated 90 deg about Y around the shared pivot form a full ring, or place the next copy rotated +90 deg at this arc's +Z end",
        metadata={"collider": "arc", "segments_for_collider": 8, "radius": 1.0,
                  "inner_radius": 1.0, "outer_radius": 1.25, "thickness": 0.25, "height": 1.0,
                  "arc_deg": 90, "arc_start_deg": 0, "arc_end_deg": 90, "sweep": "+X to +Z",
                  "facets": 8, "segments_for_full_circle": 4, "rotation_step_deg": 90}),
    "conveyor": dict(build=build_conveyor, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; length 2.0 along Z, width 0.9 along X, height 0.28; belt moves toward +Z (orange chevrons/arrows point +Z)",
        note="aabb covers whole conveyor (0.9 x 0.28 x 2.0); belt top surface y=0.27, arrows proud to y=0.28",
        metadata={"belt_dir": "+Z", "belt_speed": 1.5, "belt_top_y": 0.27,
                  "belt_part": "belt", "arrow_part": "arrows"}),
}
ORDER = list(SPECS.keys())


def e2b(v):
    return (v[0], -v[2], v[1])


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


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


def add_asset_objects(asset, mats, coll, offset=(0.0, 0.0, 0.0)):
    for part in asset.parts:
        me = bpy.data.meshes.new("mesh_" + asset.name + "_" + part["name"])
        verts = [e2b(v) for v in part["vertices"]]
        idx = part["indices"]
        faces = [(idx[i], idx[i + 1], idx[i + 2]) for i in range(0, len(idx), 3)]
        me.from_pydata(verts, [], faces)
        me.update()
        ob = bpy.data.objects.new(asset.name + "_" + part["name"], me)
        coll.objects.link(ob)
        me.materials.append(mats[part["material"]])
        p = e2b(part["pivot"])
        ob.location = (p[0] + offset[0], p[1] + offset[1], p[2] + offset[2])


def build_asset_json(name, spec, asset):
    bounds = asset.bounds()
    mats = {m: PALETTE[m] for m in sorted(asset.mats)}
    doc = {
        "schema": "sim-asset-v1", "name": name, "kind": "prop",
        "units": "meters", "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
        "pivot": list(spec["pivot"]), "pivot_description": spec["desc"],
        "bounds": bounds,
        "dimensions": [bounds["size"][0], bounds["size"][1], bounds["size"][2]],
        "collider": "aabb", "collider_note": spec["note"],
        "metadata": spec["metadata"],
        "materials": mats, "parts": asset.parts,
    }
    return doc, bounds


def export_asset(name, spec):
    out_dir = os.path.join(PROPS_DIR, name)
    os.makedirs(out_dir, exist_ok=True)
    asset = spec["build"]()
    doc, bounds = build_asset_json(name, spec, asset)
    json_path = os.path.join(out_dir, name + ".json")
    glb_path = os.path.join(out_dir, name + ".glb")
    blend_path = os.path.join(out_dir, name + ".blend")
    with open(json_path, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1)
        f.write("\n")
    reset_scene()
    mats = {m: make_material(m, PALETTE[m]) for m in sorted(asset.mats)}
    coll = bpy.context.scene.collection
    add_asset_objects(asset, mats, coll)
    bpy.ops.export_scene.gltf(filepath=glb_path, export_format="GLB", export_apply=True)
    bpy.ops.wm.save_as_mainfile(filepath=blend_path, check_existing=False)
    tris = sum(p["triangles"] for p in asset.parts)
    verts = sum(p["vertex_count"] for p in asset.parts)
    print("%s: parts=%d tris=%d verts=%d size=%s" % (name, len(asset.parts), tris, verts, bounds["size"]))
    return doc, asset, json_path, glb_path, blend_path


def update_manifest(records):
    with open(MANIFEST, "r", encoding="utf-8") as f:
        man = json.load(f)
    kept = [e for e in man["assets"] if e.get("name") not in records]
    for name in ORDER:
        doc, asset, json_path, glb_path, blend_path = records[name]
        bounds = doc["bounds"]
        tris = sum(p["triangles"] for p in asset.parts)
        verts = sum(p["vertex_count"] for p in asset.parts)
        entry = {
            "name": name, "kind": "prop", "tris": tris, "verts": verts,
            "parts": len(asset.parts), "bounds": bounds,
            "dimensions": doc["dimensions"], "collider": "aabb",
            "collider_note": doc["collider_note"], "metadata": doc["metadata"],
            "files": {
                "json": {"path": "assets/props/%s/%s.json" % (name, name),
                         "bytes": os.path.getsize(json_path), "sha256": sha256_file(json_path)},
                "blend": {"path": "assets/props/%s/%s.blend" % (name, name),
                          "bytes": "unstable (reference only)"},
                "glb": {"path": "assets/props/%s/%s.glb" % (name, name),
                        "bytes": os.path.getsize(glb_path), "sha256": sha256_file(glb_path)},
            },
        }
        kept.append(entry)
    man["assets"] = kept
    with open(MANIFEST, "w", encoding="utf-8") as f:
        json.dump(man, f, indent=2)
        f.write("\n")


def render_sheet(path, placements, cam_engine, target_engine, ortho_scale):
    from mathutils import Vector
    reset_scene()
    scene = bpy.context.scene
    mats = {m: make_material(m, PALETTE[m]) for m in sorted(PALETTE)}
    coll = scene.collection
    for name, offset in placements:
        asset = SPECS[name]["build"]()
        add_asset_objects(asset, mats, coll, e2b(offset))
    cam_data = bpy.data.cameras.new("preview_cam")
    cam_data.type = "ORTHO"
    cam_data.ortho_scale = ortho_scale
    cam = bpy.data.objects.new("preview_cam", cam_data)
    coll.objects.link(cam)
    loc = e2b(cam_engine)
    target = e2b(target_engine)
    cam.location = loc
    cam.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam
    pm = bpy.data.meshes.new("ground")
    s = 20.0
    pm.from_pydata([(-s, -s, 0), (s, -s, 0), (s, s, 0), (-s, s, 0)], [], [(0, 1, 2, 3)])
    pm.update()
    g = bpy.data.objects.new("ground", pm)
    coll.objects.link(g)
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
    scene.render.resolution_x = 1280
    scene.render.resolution_y = 900
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("preview:", path)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--preview", default=None)
    ap.add_argument("--preview2", default=None)
    ap.add_argument("--no-export", action="store_true")
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    args = ap.parse_args(argv)
    if not args.no_export:
        records = {}
        for name in ORDER:
            records[name] = export_asset(name, SPECS[name])
        update_manifest(records)
        print("manifest updated; assets=%d" % len(records))
    if args.preview:
        render_sheet(args.preview,
            [("wall", (-3.3, 0.0, -0.9)), ("wall_tall", (0.0, 0.0, -0.9)),
             ("wall_curved", (2.2, 0.0, -1.0)), ("bridge", (0.0, 0.0, 1.2))],
            (-4.5, 5.5, 11.0), (-0.4, 0.5, 0.2), 8.4)
    if args.preview2:
        render_sheet(args.preview2,
            [("elevator_platform", (-2.6, 0.0, 0.4)), ("door", (-0.6, 0.0, -0.9)),
             ("button", (0.9, 0.0, -0.7)), ("conveyor", (0.9, 0.0, 1.2))],
            (4.0, 5.5, 10.5), (0.0, 0.5, 0.0), 8.4)


if __name__ == "__main__":
    main()
