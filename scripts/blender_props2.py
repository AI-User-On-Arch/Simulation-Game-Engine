#!/usr/bin/env python3
"""Extra prop asset batch (sim-asset-v1), 27 standalone low-poly props (static).
Run: blender -b -P scripts/blender_props2.py [-- --preview <png> --preview2 <png> --no-export]
Reuses helpers from scripts/blender_props.py; outputs
assets/props/<name>/<name>.{json,glb,blend} and updates only the new entries
in assets/manifest.json (existing entries untouched). Pivot: base center on
ground y=0, +Y up, faces +Z. Deterministic (JSON/GLB byte-stable; .blend is
reference only). Palette: natural/semantic colors (wood, stone, steel, foliage greens,
mud, ice, gold, red/white target, etc.; UI Look B palette does not apply).
"""
import argparse, json, math, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import blender_props as bp

bp.PALETTE.update({
    "ball_red":      {"color": [0.745, 0.180, 0.129, 1.0], "hex": "#C93E32", "roughness": 0.55},
    "cream":         {"color": [0.875, 0.827, 0.686, 1.0], "hex": "#E9DBBF", "roughness": 0.65},
    "white":         {"color": [0.890, 0.875, 0.840, 1.0], "hex": "#ECEAE0", "roughness": 0.60},
    "steel_dark":    {"color": [0.145, 0.155, 0.176, 1.0], "hex": "#3C3F44", "roughness": 0.55},
    "steel_mid":     {"color": [0.360, 0.390, 0.430, 1.0], "hex": "#70757C", "roughness": 0.45},
    "steel_light":   {"color": [0.600, 0.635, 0.680, 1.0], "hex": "#A7ACB4", "roughness": 0.40},
    "gunmetal":      {"color": [0.220, 0.240, 0.270, 1.0], "hex": "#4D5158", "roughness": 0.50},
    "gold":          {"color": [0.790, 0.580, 0.130, 1.0], "hex": "#D9A62E", "roughness": 0.35},
    "gold_dark":     {"color": [0.540, 0.360, 0.080, 1.0], "hex": "#B07F1E", "roughness": 0.40},
    "target_red":    {"color": [0.640, 0.110, 0.085, 1.0], "hex": "#CC2E27", "roughness": 0.55},
    "rock_gray":     {"color": [0.330, 0.340, 0.355, 1.0], "hex": "#8A8C8F", "roughness": 0.85},
    "rock_light":    {"color": [0.560, 0.575, 0.590, 1.0], "hex": "#B5B7B8", "roughness": 0.80},
    "leaf_dark":     {"color": [0.075, 0.190, 0.075, 1.0], "hex": "#2E532D", "roughness": 0.80},
    "leaf_mid":      {"color": [0.130, 0.310, 0.115, 1.0], "hex": "#3F7A3A", "roughness": 0.78},
    "leaf_light":    {"color": [0.220, 0.420, 0.150, 1.0], "hex": "#5E9B4A", "roughness": 0.75},
    "leaf_pale":     {"color": [0.360, 0.540, 0.220, 1.0], "hex": "#7DB05C", "roughness": 0.72},
    "mud_brown":     {"color": [0.240, 0.150, 0.075, 1.0], "hex": "#4F341D", "roughness": 0.92},
    "mud_dark":      {"color": [0.135, 0.085, 0.045, 1.0], "hex": "#372415", "roughness": 0.94},
    "frost_pale":    {"color": [0.810, 0.880, 0.930, 1.0], "hex": "#D9E3EE", "roughness": 0.22},
    "frost_mid":     {"color": [0.620, 0.730, 0.820, 1.0], "hex": "#B2C6D8", "roughness": 0.28},
    "ice_blue":      {"color": [0.480, 0.640, 0.760, 1.0], "hex": "#9DBCD4", "roughness": 0.25},
})

MISSING = object()


def _ring_pts(r, cx, cz, segs, phase=0.0):
    return [(cx + r * math.cos(phase + 2 * math.pi * i / segs),
             cz + r * math.sin(phase + 2 * math.pi * i / segs)) for i in range(segs)]


def cyl_tris(r, y0, y1, segs, cx=0.0, cz=0.0, r_top=None, phase=0.0):
    """Closed polygon prism/frustum along +Y (radius r at y0, r_top at y1)."""
    if r_top is None:
        r_top = r
    lo = _ring_pts(r, cx, cz, segs, phase)
    hi = _ring_pts(r_top, cx, cz, segs, phase)
    c = (cx, (y0 + y1) * 0.5, cz)
    tris = []
    top_c = (cx, y1, cz)
    bot_c = (cx, y0, cz)
    for i in range(segs):
        j = (i + 1) % segs
        quad(tris, (lo[i][0], y0, lo[i][1]), (lo[j][0], y0, lo[j][1]),
             (hi[j][0], y1, hi[j][1]), (hi[i][0], y1, hi[i][1]), c)
        if r_top > 1e-9:
            emit(tris, top_c, (hi[i][0], y1, hi[i][1]), (hi[j][0], y1, hi[j][1]), c)
        if r > 1e-9:
            emit(tris, bot_c, (lo[j][0], y0, lo[j][1]), (lo[i][0], y0, lo[i][1]), c)
    return tris


def annulus_tris(r_in, r_out, y0, y1, segs, cx=0.0, cz=0.0, phase=0.0):
    """Closed ring/frustum ring along +Y between r_in and r_out."""
    inner_lo = _ring_pts(r_in, cx, cz, segs, phase)
    inner_hi = inner_lo
    outer_lo = _ring_pts(r_out, cx, cz, segs, phase)
    outer_hi = outer_lo
    tris = []
    c = (cx, (y0 + y1) * 0.5, cz)
    for i in range(segs):
        j = (i + 1) % segs
        for (ra, rb) in ((inner_lo[i], inner_lo[j]), (outer_lo[i], outer_lo[j])):
            pass
        # outer wall
        quad(tris, (outer_lo[i][0], y0, outer_lo[i][1]), (outer_lo[j][0], y0, outer_lo[j][1]),
             (outer_lo[j][0], y1, outer_lo[j][1]), (outer_lo[i][0], y1, outer_lo[i][1]), c)
        # inner wall
        quad(tris, (inner_lo[i][0], y0, inner_lo[i][1]), (inner_lo[i][0], y1, inner_lo[i][1]),
             (inner_lo[j][0], y1, inner_lo[j][1]), (inner_lo[j][0], y0, inner_lo[j][1]), c)
        # top
        quad(tris, (inner_hi[i][0], y1, inner_hi[i][1]), (outer_hi[i][0], y1, outer_hi[i][1]),
             (outer_hi[j][0], y1, outer_hi[j][1]), (inner_hi[j][0], y1, inner_hi[j][1]), c)
        # bottom
        quad(tris, (inner_lo[i][0], y0, inner_lo[i][1]), (inner_lo[j][0], y0, inner_lo[j][1]),
             (outer_lo[j][0], y0, outer_lo[j][1]), (outer_lo[i][0], y0, outer_lo[i][1]), c)
    return tris


def sphere_tris(r, segs, bands, cy=0.0, cx=0.0, cz=0.0):
    """Lat-long sphere around Y axis. bands = number of latitude bands (>=2)."""
    c = (cx, cy, cz)
    tris = []
    lat = [(-0.5 + i / bands) * math.pi for i in range(bands + 1)]
    rings = []
    for i in range(1, bands):
        rr = r * math.cos(lat[i])
        y = cy + r * math.sin(lat[i])
        rings.append(_ring_pts(rr, cx, cz, segs))
    y_bot = cy + r * math.sin(lat[0])
    y_top = cy + r * math.sin(lat[-1])
    bot = (cx, y_bot, cz)
    top = (cx, y_top, cz)
    # bottom fan
    r0 = rings[0]
    for i in range(segs):
        j = (i + 1) % segs
        emit(tris, bot, (r0[i][0], cy + r * math.sin(lat[1]), r0[i][1]),
             (r0[j][0], cy + r * math.sin(lat[1]), r0[j][1]), c)
    # middle quads
    for k in range(len(rings) - 1):
        ya = cy + r * math.sin(lat[k + 1])
        yb = cy + r * math.sin(lat[k + 2])
        ra, rb = rings[k], rings[k + 1]
        for i in range(segs):
            j = (i + 1) % segs
            quad(tris, (ra[i][0], ya, ra[i][1]), (rb[i][0], yb, rb[i][1]),
                 (rb[j][0], yb, rb[j][1]), (ra[j][0], ya, ra[j][1]), c)
    # top fan
    rl = rings[-1]
    yl = cy + r * math.sin(lat[-2])
    for i in range(segs):
        j = (i + 1) % segs
        emit(tris, top, (rl[j][0], yl, rl[j][1]), (rl[i][0], yl, rl[i][1]), c)
    return tris


def rot_about(axis, deg, p):
    a = math.radians(deg)
    c, s = math.cos(a), math.sin(a)
    x, y, z = p
    if axis == "z":
        return (x * c - y * s, x * s + y * c, z)
    if axis == "x":
        return (x, y * c - z * s, y * s + z * c)
    if axis == "y":
        return (x * c + z * s, y, -x * s + z * c)
    return p


def box_tris_at(cx, cy, cz, sx, sy, sz, axis=None, deg=0.0, about=None):
    x0, x1 = cx - sx * 0.5, cx + sx * 0.5
    y0, y1 = cy - sy * 0.5, cy + sy * 0.5
    z0, z1 = cz - sz * 0.5, cz + sz * 0.5
    tris = bp.box_tris((x0, y0, z0), (x1, y1, z1))
    if axis is None or not deg:
        return tris
    ax = about if about is not None else (cx, cy, cz)
    out = []
    for tri, n in tris:
        tp = []
        for p in tri:
            d = (p[0] - ax[0], p[1] - ax[1], p[2] - ax[2])
            d = rot_about(axis, deg, d)
            tp.append((d[0] + ax[0], d[1] + ax[1], d[2] + ax[2]))
        nn = rot_about(axis, deg, n)
        out.append((tuple(tp), nn))
    return out


def arrow_x_tris(z_half_w, x_tip, x_base, zc, y0, y1):
    """Flat triangular prism in XZ plane pointing +X."""
    p = [(x_base, zc - z_half_w), (x_base, zc + z_half_w), (x_tip, zc)]
    top = [(p[i][0], y1, p[i][1]) for i in range(3)]
    bot = [(p[i][0], y0, p[i][1]) for i in range(3)]
    c = ((x_tip + 2 * x_base) / 3.0, (y0 + y1) * 0.5, zc)
    tris = []
    bp.emit(tris, top[0], top[1], top[2], c)
    bp.emit(tris, bot[0], bot[2], bot[1], c)
    for i in range(3):
        j = (i + 1) % 3
        bp.quad(tris, bot[i], bot[j], top[j], top[i], c)
    return tris


def box_tris(minv, maxv):
    return bp.box_tris(minv, maxv)


def emit(tris, a, b, c, center):
    bp.emit(tris, a, b, c, center)


def quad(tris, a, b, c, d, center):
    bp.quad(tris, a, b, c, d, center)


class Asset(bp.Asset):
    def add_tris_pivot(self, name, mat, pivot, tris):
        return self.add_tris(name, mat, pivot, tris)


def ring_xy_tris(r_in, r_out, z0, z1, segs, cx, cy):
    """Closed annulus in the XY plane extruded along Z."""
    ang = [2 * math.pi * i / segs for i in range(segs)]
    inn = [(cx + r_in * math.cos(a), cy + r_in * math.sin(a)) for a in ang]
    out = [(cx + r_out * math.cos(a), cy + r_out * math.sin(a)) for a in ang]
    c = (cx, cy, (z0 + z1) * 0.5)
    tris = []
    for i in range(segs):
        j = (i + 1) % segs
        quad(tris, (out[i][0], out[i][1], z0), (out[j][0], out[j][1], z0),
             (out[j][0], out[j][1], z1), (out[i][0], out[i][1], z1), c)
        quad(tris, (inn[i][0], inn[i][1], z0), (inn[i][0], inn[i][1], z1),
             (inn[j][0], inn[j][1], z1), (inn[j][0], inn[j][1], z0), c)
        quad(tris, (inn[i][0], inn[i][1], z1), (out[i][0], out[i][1], z1),
             (out[j][0], out[j][1], z1), (inn[j][0], inn[j][1], z1), c)
        quad(tris, (inn[i][0], inn[i][1], z0), (inn[j][0], inn[j][1], z0),
             (out[j][0], out[j][1], z0), (out[i][0], out[i][1], z0), c)
    return tris


def build_ball():
    a = Asset("ball")
    a.add_tris("body", "ball_red", (0.0, 0.0, 0.0), sphere_tris(0.185, 12, 6))
    a.add_tris("band", "cream", (0.0, 0.0, 0.0), cyl_tris(0.20, -0.045, 0.045, 12))
    a.add_tris("cap_top", "cream", (0.0, 0.185, 0.0), cyl_tris(0.06, 0.17, 0.20, 6))
    a.add_tris("cap_bottom", "cream", (0.0, -0.185, 0.0), cyl_tris(0.06, -0.20, -0.17, 6))
    return a


def build_ball_heavy():
    a = Asset("ball_heavy")
    a.add_tris("body", "steel_dark", (0.0, 0.0, 0.0), sphere_tris(0.28, 12, 5))
    a.add_tris("band", "steel_light", (0.0, 0.0, 0.0), cyl_tris(0.30, -0.06, 0.06, 12))
    a.add_tris("cap_top", "steel_mid", (0.0, 0.28, 0.0), cyl_tris(0.075, 0.26, 0.30, 6))
    a.add_tris("cap_bottom", "steel_mid", (0.0, -0.28, 0.0), cyl_tris(0.075, -0.30, -0.26, 6))
    return a


def build_bridge_high():
    a = Asset("bridge_high")
    a.add("deck", "wood_mid", (-1.5, 1.05, -0.4), (1.5, 1.2, 0.4))
    legs = [("leg_xpos_zpos", 1, 1), ("leg_xneg_zpos", -1, 1),
            ("leg_xpos_zneg", 1, -1), ("leg_xneg_zneg", -1, -1)]
    for nm, sx, sz in legs:
        x0, x1 = sorted((sx * 1.26, sx * 1.38))
        z0, z1 = sorted((sz * 0.24, sz * 0.36))
        a.add(nm, "wood_dark", (x0, 0.0, z0), (x1, 1.05, z1))
    for nm, sx, sz in legs:
        x0, x1 = sorted((sx * 1.38, sx * 1.45))
        z0, z1 = sorted((sz * 0.34, sz * 0.40))
        a.add("post_" + nm, "steel_mid", (x0, 1.2, z0), (x1, 1.46, z1))
    a.add("rail_left", "accent_orange", (-1.46, 1.46, -0.40), (1.46, 1.60, -0.34))
    a.add("rail_right", "accent_orange", (-1.46, 1.46, 0.34), (1.46, 1.60, 0.40))
    return a


def build_moving_platform():
    a = Asset("moving_platform")
    a.add("base", "steel_dark", (-0.60, 0.0, -0.60), (0.60, 0.04, 0.60))
    a.add("deck", "wood_light", (-0.54, 0.04, -0.54), (0.54, 0.15, 0.54))
    a.add("trim_xpos", "accent_yellow", (0.54, 0.04, -0.54), (0.60, 0.16, 0.54))
    a.add("trim_xneg", "accent_yellow", (-0.60, 0.04, -0.54), (-0.54, 0.16, 0.54))
    a.add("trim_zpos", "accent_yellow", (-0.54, 0.04, 0.54), (0.54, 0.16, 0.60))
    a.add("trim_zneg", "accent_yellow", (-0.54, 0.04, -0.60), (0.54, 0.16, -0.54))
    arrows = []
    for zc in (-0.24, 0.24):
        arrows += arrow_x_tris(0.11, 0.34, 0.02, zc, 0.15, 0.16)
    a.add_tris("arrows", "accent_orange", (0.0, 0.155, 0.0), arrows)
    return a


def build_rotating_platform():
    a = Asset("rotating_platform")
    a.add_tris("base", "steel_dark", (0.0, 0.0, 0.0), cyl_tris(0.70, 0.0, 0.04, 8))
    a.add_tris("rim", "accent_yellow", (0.0, 0.10, 0.0),
               annulus_tris(0.64, 0.70, 0.04, 0.16, 8))
    a.add_tris("deck", "steel_light", (0.0, 0.095, 0.0), cyl_tris(0.64, 0.04, 0.15, 8))
    a.add_tris("hub", "accent_orange", (0.0, 0.10, 0.0), cyl_tris(0.12, 0.04, 0.16, 8))
    marks = []
    for sx, sz in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        if sx:
            x0, x1 = sorted((sx * 0.20, sx * 0.55))
            marks += box_tris((x0, 0.15, -0.035), (x1, 0.16, 0.035))
        else:
            z0, z1 = sorted((sz * 0.20, sz * 0.55))
            marks += box_tris((-0.035, 0.15, z0), (0.035, 0.16, z1))
    a.add_tris("radial_marks", "frame_dark", (0.0, 0.155, 0.0), marks)
    return a


def build_door_slide():
    a = Asset("door_slide")
    a.add("panel", "wood_mid", (-0.46, 0.04, -0.03), (0.46, 1.56, 0.03))
    a.add("frame_left", "wood_dark", (-0.50, 0.0, -0.06), (-0.46, 1.60, 0.06))
    a.add("frame_right", "wood_dark", (0.46, 0.0, -0.06), (0.50, 1.60, 0.06))
    a.add("frame_top", "wood_dark", (-0.46, 1.56, -0.06), (0.46, 1.60, 0.06))
    a.add("frame_bottom", "wood_dark", (-0.46, 0.0, -0.06), (0.46, 0.04, 0.06))
    a.add("handle_front", "steel_light", (0.32, 0.68, 0.03), (0.38, 0.92, 0.06))
    a.add("handle_back", "steel_light", (0.32, 0.68, -0.06), (0.38, 0.92, -0.03))
    return a


def build_lever():
    a = Asset("lever")
    a.add("base", "steel_dark", (-0.175, 0.0, -0.175), (0.175, 0.06, 0.175))
    a.add_tris("collar", "steel_mid", (0.0, 0.08, 0.0), cyl_tris(0.085, 0.06, 0.10, 8))
    ang, L, r_knob, piv_y = 13.0, 0.44 / math.cos(math.radians(13.0)), 0.06, 0.10
    d = (math.sin(math.radians(ang)), math.cos(math.radians(ang)), 0.0)
    hc = (0.5 * L * d[0], piv_y + 0.5 * L * d[1], 0.0)
    a.add_tris("handle", "accent_red", hc,
               box_tris_at(0.0, piv_y + 0.5 * L, 0.0, 0.045, L, 0.05, "z", -ang, (0.0, piv_y, 0.0)))
    kc = (L * d[0], 0.60 - r_knob, 0.0)
    a.add_tris("knob", "accent_yellow", kc, sphere_tris(r_knob, 8, 3, kc[1], kc[0], 0.0))
    return a


def build_spring_pad():
    a = Asset("spring_pad")
    a.add("base", "steel_dark", (-0.40, 0.0, -0.40), (0.40, 0.05, 0.40))
    a.add_tris("spring_low", "steel_mid", (0.0, 0.085, 0.0), cyl_tris(0.25, 0.05, 0.12, 8))
    a.add_tris("spring_mid", "steel_mid", (0.0, 0.15, 0.0), cyl_tris(0.20, 0.12, 0.18, 8))
    a.add_tris("spring_high", "steel_mid", (0.0, 0.21, 0.0), cyl_tris(0.25, 0.18, 0.24, 8))
    a.add_tris("guide", "steel_dark", (0.0, 0.145, 0.0), cyl_tris(0.05, 0.05, 0.24, 6))
    a.add("pad", "accent_yellow", (-0.36, 0.24, -0.36), (0.36, 0.30, 0.36))
    return a


def build_key():
    a = Asset("key")
    a.add_tris("bow", "gold", (0.0, 0.06, 0.0),
               ring_xy_tris(0.03, 0.06, -0.04, 0.04, 8, -0.115, 0.06))
    a.add("shaft", "gold", (-0.075, 0.045, -0.025), (0.175, 0.085, 0.025))
    a.add("tooth_1", "gold_dark", (0.07, 0.0, -0.03), (0.10, 0.045, 0.03))
    a.add("tooth_2", "gold_dark", (0.12, 0.0, -0.03), (0.15, 0.045, 0.03))
    return a


def build_target():
    a = Asset("target")
    a.add("base", "wood_dark", (-0.40, 0.0, -0.40), (0.40, 0.02, 0.40))
    a.add_tris("disc_outer", "white", (0.0, 0.03, 0.0), cyl_tris(0.36, 0.02, 0.04, 12))
    a.add_tris("ring_red", "target_red", (0.0, 0.05, 0.0),
               annulus_tris(0.17, 0.29, 0.04, 0.06, 12))
    a.add_tris("bullseye", "target_red", (0.0, 0.05, 0.0), cyl_tris(0.10, 0.04, 0.06, 12))
    return a


def build_checkpoint():
    a = Asset("checkpoint")
    a.add("foot", "steel_dark", (-0.075, 0.0, -0.20), (0.075, 0.04, -0.08))
    a.add_tris("pole", "steel_light", (0.0, 0.605, -0.16), cyl_tris(0.04, 0.04, 1.17, 8, 0.0, -0.16))
    a.add_tris("finial", "accent_orange", (0.0, 1.185, -0.16),
               cyl_tris(0.045, 1.17, 1.20, 6, 0.0, -0.16))
    zs = [-0.12, 0.0, 0.10, 0.20]
    xs = [0.0, 0.045, 0.0, 0.035]
    yb, yt, t = 0.80, 1.12, 0.015
    c = (0.0, 0.96, 0.04)
    ft = []
    for k in range(3):
        i, j = k, k + 1
        xf_i, xf_j = xs[i] + t, xs[j] + t
        xb_i, xb_j = xs[i] - t, xs[j] - t
        quad(ft, (xf_i, yb, zs[i]), (xf_j, yb, zs[j]), (xf_j, yt, zs[j]), (xf_i, yt, zs[i]), c)
        quad(ft, (xb_i, yb, zs[i]), (xb_j, yb, zs[j]), (xb_j, yt, zs[j]), (xb_i, yt, zs[i]), c)
        quad(ft, (xb_i, yt, zs[i]), (xb_j, yt, zs[j]), (xf_j, yt, zs[j]), (xf_i, yt, zs[i]), c)
        quad(ft, (xb_i, yb, zs[i]), (xf_i, yb, zs[i]), (xf_j, yb, zs[j]), (xb_j, yb, zs[j]), c)
    for i in (0, 3):
        quad(ft, (xs[i] - t, yb, zs[i]), (xs[i] + t, yb, zs[i]),
             (xs[i] + t, yt, zs[i]), (xs[i] - t, yt, zs[i]), c)
    a.add_tris("flag", "accent_red", (0.0, 0.96, 0.04), ft)
    return a


def rot_tris(tris, axis, deg, about=(0.0, 0.0, 0.0)):
    out = []
    for tri, n in tris:
        tp = []
        for p in tri:
            d = (p[0] - about[0], p[1] - about[1], p[2] - about[2])
            d = rot_about(axis, deg, d)
            tp.append((d[0] + about[0], d[1] + about[1], d[2] + about[2]))
        out.append((tuple(tp), rot_about(axis, deg, n)))
    return out


def zcyl(r, z0, z1, segs, cx=0.0, cy=0.0, r_top=None, phase=0.0):
    """Closed prism/frustum along +Z (ring in XY, offsets cx/cy)."""
    tris = cyl_tris(r, z0, z1, segs, cx, -cy, r_top, phase)
    return rot_tris(tris, "x", 90.0)


def pyramid_tris(r, y0, y1, segs, cx=0.0, cz=0.0, phase=0.0):
    """Closed pyramid with base ring at y0 (radius r) and apex at (cx, y1, cz)."""
    ring = _ring_pts(r, cx, cz, segs, phase)
    apex = (cx, y1, cz)
    c = (cx, (y0 + y1) * 0.5, cz)
    base_c = (cx, y0, cz)
    tris = []
    for i in range(segs):
        j = (i + 1) % segs
        emit(tris, apex, (ring[i][0], y0, ring[i][1]), (ring[j][0], y0, ring[j][1]), c)
        emit(tris, base_c, (ring[i][0], y0, ring[i][1]), (ring[j][0], y0, ring[j][1]), c)
    return tris


def build_spikes():
    a = Asset("spikes")
    a.add("plate", "steel_dark", (-0.50, 0.0, -0.50), (0.50, 0.05, 0.50))
    idx = 0
    for x in (-0.32, 0.0, 0.32):
        for z in (-0.32, 0.0, 0.32):
            idx += 1
            tris = pyramid_tris(0.105, 0.05, 0.25, 4, x, z, math.pi / 4)
            a.add_tris("spike_%d" % idx, "steel_light" if idx % 2 else "steel_mid",
                       (x, 0.15, z), tris)
    return a


SEESAW_T = 0.08


def _seesaw_solve(X=2.0, Y=0.45, t=SEESAW_T):
    lo, hi = 0.0, math.radians(45.0)
    for _ in range(80):
        th = 0.5 * (lo + hi)
        c, s = math.cos(th), math.sin(th)
        tt = (Y * c - X * s) / (c * c - s * s)
        if tt > t:
            lo = th
        else:
            hi = th
    th = 0.5 * (lo + hi)
    c, s = math.cos(th), math.sin(th)
    return th, (X * c - Y * s) / (c * c - s * s)


SEESAW_RAD, SEESAW_LEN = _seesaw_solve()
SEESAW_ANG = math.degrees(SEESAW_RAD)
SEESAW_PIVOT_Y = 0.225


def build_seesaw():
    a = Asset("seesaw")
    py = SEESAW_PIVOT_Y
    a.add("base", "steel_dark", (-0.16, 0.0, -0.22), (0.16, py - 0.041, 0.22))
    a.add_tris("axle", "steel_light", (0.0, py, 0.0), zcyl(0.05, -0.20, 0.20, 8, 0.0, py))
    a.add_tris("plank", "wood_light", (0.0, py, 0.0),
               box_tris_at(0.0, py, 0.0, SEESAW_LEN, SEESAW_T, 0.50,
                           "z", SEESAW_ANG, (0.0, py, 0.0)))
    for nm, sx in (("grip_l", -0.88), ("grip_r", 0.88)):
        a.add_tris(nm, "steel_mid", (0.0, py, 0.0),
                   box_tris_at(sx, py, 0.0, 0.14, 0.085, 0.48,
                               "z", SEESAW_ANG, (0.0, py, 0.0)))
    return a


def build_crate_breakable():
    a = Asset("crate_breakable")
    a.add("body", "wood_mid", (-0.27, 0.0, -0.27), (0.27, 0.54, 0.27))
    a.add("lid", "wood_dark", (-0.25, 0.54, -0.25), (0.25, 0.60, 0.25))
    a.add("band_lo", "frame_dark", (-0.30, 0.04, -0.30), (0.30, 0.16, 0.30))
    a.add("band_hi", "frame_dark", (-0.30, 0.36, -0.30), (0.30, 0.48, 0.30))
    a.add("crack_1", "belt_dark", (-0.18, 0.20, 0.27), (-0.02, 0.25, 0.295))
    a.add("crack_2", "belt_dark", (-0.02, 0.25, 0.27), (0.16, 0.30, 0.295))
    return a


def build_launcher():
    a = Asset("launcher")
    a.add("base", "steel_dark", (-0.40, 0.0, -0.40), (0.40, 0.18, 0.40))
    a.add("housing", "steel_mid", (-0.26, 0.18, -0.30), (0.26, 0.42, 0.30))
    a.add_tris("barrel", "gunmetal", (0.0, 0.35, 0.22), zcyl(0.11, 0.10, 0.34, 8, 0.0, 0.35))
    a.add_tris("muzzle_ring", "accent_orange", (0.0, 0.35, 0.33),
               zcyl(0.15, 0.26, 0.40, 8, 0.0, 0.35))
    a.add_tris("bore", "belt_dark", (0.0, 0.35, 0.39), zcyl(0.07, 0.38, 0.40, 8, 0.0, 0.35))
    return a


def build_wind_fan():
    a = Asset("wind_fan")
    a.add("base", "steel_dark", (-0.30, 0.0, -0.15), (0.30, 0.10, 0.15))
    a.add("post", "steel_mid", (-0.10, 0.10, -0.13), (0.10, 0.50, 0.0))
    a.add_tris("housing", "steel_light", (0.0, 0.50, 0.05),
               ring_xy_tris(0.36, 0.50, 0.0, 0.10, 12, 0.0, 0.50))
    a.add_tris("hub", "steel_mid", (0.0, 0.50, 0.08), zcyl(0.10, 0.02, 0.13, 8, 0.0, 0.50))
    blades = []
    for k in range(4):
        b = box_tris_at(0.22, 0.50, 0.055, 0.28, 0.10, 0.03)
        blades += rot_tris(b, "z", 90.0 * k, (0.0, 0.50, 0.0))
    a.add_tris("blades", "accent_orange", (0.0, 0.50, 0.055), blades)
    return a


def build_vent():
    a = Asset("vent")
    a.add("frame", "steel_dark", (-0.30, 0.0, -0.30), (0.30, 0.06, 0.30))
    for i, z in enumerate((-0.20, -0.10, 0.0, 0.10, 0.20)):
        a.add("slat_%d" % (i + 1), "steel_mid",
              (-0.24, 0.06, z - 0.025), (0.24, 0.08, z + 0.025))
    return a


def build_pad_ice():
    a = Asset("pad_ice")
    a.add("base", "frost_mid", (-0.60, 0.0, -0.60), (0.60, 0.04, 0.60))
    a.add("tile", "frost_pale", (-0.57, 0.04, -0.57), (0.57, 0.055, 0.57))
    a.add("streak_1", "ice_blue", (-0.44, 0.04, -0.16), (-0.20, 0.06, -0.08))
    a.add("streak_2", "ice_blue", (0.20, 0.04, 0.08), (0.44, 0.06, 0.16))
    a.add("streak_3", "ice_blue", (-0.06, 0.04, 0.31), (0.24, 0.06, 0.36))
    return a


def build_pad_mud():
    a = Asset("pad_mud")
    a.add("base", "mud_dark", (-0.60, 0.0, -0.60), (0.60, 0.04, 0.60))
    a.add("puddle", "mud_brown", (-0.50, 0.04, -0.48), (0.48, 0.06, 0.50))
    a.add("arm_1", "mud_brown", (-0.36, 0.04, 0.50), (0.24, 0.06, 0.56))
    a.add("arm_2", "mud_brown", (-0.56, 0.04, -0.30), (-0.50, 0.06, 0.22))
    a.add("arm_3", "mud_brown", (0.48, 0.04, 0.14), (0.56, 0.06, 0.44))
    a.add("clump_1", "stone_mid", (-0.18, 0.04, -0.26), (-0.04, 0.06, -0.12))
    return a


def build_tree():
    a = Asset("tree")
    a.add_tris("trunk", "wood_dark", (0.0, 0.0, 0.0), cyl_tris(0.18, 0.0, 1.7, 8, 0.0, 0.0, 0.14))
    a.add_tris("canopy_main", "leaf_mid", (0.0, 2.4, 0.0), sphere_tris(0.80, 8, 5, 2.4, 0.0, 0.0))
    a.add_tris("canopy_right", "leaf_light", (0.25, 1.9, 0.2), sphere_tris(0.55, 8, 4, 1.9, 0.25, 0.25))
    a.add_tris("canopy_left", "leaf_pale", (-0.28, 2.0, -0.15), sphere_tris(0.52, 8, 4, 2.0, -0.28, -0.28))
    a.add_tris("canopy_top", "leaf_dark", (0.05, 2.62, 0.2), sphere_tris(0.50, 8, 4, 2.62, 0.05, 0.2))
    return a


def build_tree_pine():
    a = Asset("tree_pine")
    a.add_tris("trunk", "wood_dark", (0.0, 0.0, 0.0), cyl_tris(0.16, 0.0, 1.05, 8, 0.0, 0.0, 0.12))
    a.add_tris("tier_1", "leaf_dark", (0.0, 0.80, 0.0), pyramid_tris(0.70, 0.80, 2.0, 8, 0.0, 0.0))
    a.add_tris("tier_2", "leaf_mid", (0.0, 1.55, 0.0), pyramid_tris(0.52, 1.55, 2.9, 8, 0.0, 0.0))
    a.add_tris("tier_3", "leaf_light", (0.0, 2.35, 0.0), pyramid_tris(0.34, 2.35, 3.8, 8, 0.0, 0.0))
    return a


def _rock_ring(rx, rz, sx, sz, y, shift=(0.0, 0.0)):
    angs = [0.0, 42.0, 90.0, 138.0, 180.0, 222.0, 270.0, 318.0]
    rad = [1.0, 0.93, 1.0, 0.95, 1.0, 0.94, 1.0, 0.96]
    out = []
    for a, k in zip(angs, rad):
        t = math.radians(a)
        out.append((shift[0] + rx * sx * k * math.cos(t), y,
                    shift[1] + rz * sz * k * math.sin(t)))
    return out


def loft_tris(ring_a, ring_b, center):
    tris = []
    n = len(ring_a)
    for i in range(n):
        j = (i + 1) % n
        quad(tris, ring_a[i], ring_a[j], ring_b[j], ring_b[i], center)
    return tris


def fan_tris(ring, apex, center):
    tris = []
    n = len(ring)
    for i in range(n):
        j = (i + 1) % n
        emit(tris, apex, ring[i], ring[j], center)
    return tris


def build_rock():
    a = Asset("rock")
    c = (0.0, 0.35, 0.0)
    r0 = _rock_ring(0.60, 0.50, 0.86, 0.86, 0.0, (0.01, 0.0))
    r1 = _rock_ring(0.60, 0.50, 1.0, 1.0, 0.42, (0.0, 0.0))
    r2 = _rock_ring(0.60, 0.50, 0.55, 0.55, 0.70, (0.06, -0.03))
    apex = (0.10, 0.80, -0.04)
    low = fan_tris(r0, (0.0, 0.0, 0.0), c) + loft_tris(r0, r1, c)
    a.add_tris("boulder_low", "rock_gray", c, low)
    high = loft_tris(r1, r2, c) + fan_tris(r2, apex, c)
    a.add_tris("boulder_top", "rock_light", c, high)
    return a


def build_bush():
    a = Asset("bush")
    a.add_tris("clump_main", "leaf_mid", (0.0, 0.25, 0.0), sphere_tris(0.25, 8, 4, 0.25, 0.0, 0.0))
    d = 0.40 - 0.20 * math.cos(math.radians(30.0))
    a.add_tris("clump_xpos", "leaf_light", (d, 0.20, 0.0), sphere_tris(0.20, 8, 3, 0.20, d, 0.0))
    a.add_tris("clump_xneg", "leaf_pale", (-d, 0.20, 0.0), sphere_tris(0.20, 8, 3, 0.20, -d, 0.0))
    a.add_tris("clump_zpos", "leaf_dark", (0.0, 0.20, d), sphere_tris(0.20, 8, 3, 0.20, 0.0, d))
    a.add_tris("clump_zneg", "leaf_light", (0.0, 0.20, -d), sphere_tris(0.20, 8, 3, 0.20, 0.0, -d))
    return a


def build_fence():
    a = Asset("fence")
    for nm, x0 in (("post_l", -0.95), ("post_r", 0.85)):
        a.add(nm, "wood_mid", (x0, 0.0, -0.045), (x0 + 0.10, 0.76, 0.045))
        a.add(nm + "_cap", "wood_dark", (x0 - 0.01, 0.76, -0.05), (x0 + 0.11, 0.80, 0.05))
    for nm, y0 in (("rail_lo", 0.26), ("rail_hi", 0.54)):
        a.add(nm, "wood_light", (-1.0, y0, -0.025), (1.0, y0 + 0.14, 0.025))
    return a


def build_hedge():
    a = Asset("hedge")
    a.add("core", "leaf_dark", (-0.92, 0.0, -0.20), (0.92, 0.78, 0.20))
    a.add("block_left", "leaf_mid", (-1.00, 0.0, -0.18), (-0.86, 0.84, 0.18))
    a.add("block_right", "leaf_light", (0.86, 0.0, -0.18), (1.00, 0.86, 0.18))
    a.add("block_top_a", "leaf_mid", (-0.58, 0.74, -0.22), (0.02, 0.90, 0.22))
    a.add("block_top_b", "leaf_pale", (-0.10, 0.76, -0.20), (0.56, 0.88, 0.20))
    a.add("block_front", "leaf_light", (-0.30, 0.10, 0.18), (0.42, 0.66, 0.25))
    a.add("block_back", "leaf_dark", (-0.55, 0.20, -0.25), (-0.05, 0.70, -0.18))
    return a


def build_sign():
    a = Asset("sign")
    a.add("post", "wood_dark", (-0.06, 0.0, -0.06), (0.06, 0.72, 0.02))
    a.add("board", "cream", (-0.40, 0.70, -0.02), (0.40, 1.20, 0.04))
    a.add("panel", "white", (-0.34, 0.76, 0.04), (0.34, 1.14, 0.055))
    a.add("bar_1", "frame_dark", (-0.26, 0.86, 0.04), (0.26, 0.93, 0.06))
    a.add("bar_2", "frame_dark", (-0.26, 0.99, 0.04), (0.10, 1.06, 0.06))
    return a


def build_wall_tall_1m():
    a = bp.Asset("wall_tall_1m")
    a.add("base", "stone_mid", (-0.38, 0.0, -0.125), (0.38, 0.10, 0.125))
    a.add("panel_lower", "wood_mid", (-0.38, 0.10, -0.08), (0.38, 0.98, 0.08))
    a.add("band", "wood_dark", (-0.38, 0.98, -0.095), (0.38, 1.06, 0.095))
    a.add("panel_upper", "wood_light", (-0.38, 1.06, -0.08), (0.38, 1.90, 0.08))
    a.add("cap", "stone_light", (-0.38, 1.90, -0.125), (0.38, 2.0, 0.125))
    a.add("pillar_L", "wood_dark", (-0.50, 0.0, -0.125), (-0.38, 2.0, 0.125))
    a.add("pillar_R", "wood_dark", (0.38, 0.0, -0.125), (0.50, 2.0, 0.125))
    return a


SPECS = {
    "wall_tall_1m": dict(build=build_wall_tall_1m, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; spans X (length 1.0 along X); thickness 0.25 along Z; height 2.0; faces +Z; same family/style as wall_tall (base, lower/upper panels, band, cap, end pillars)",
        note="aabb covers whole wall panel (1.0 x 2.0 x 0.25)",
        metadata={"length": 1.0, "height": 2.0, "thickness": 0.25}),
    "ball": dict(build=build_ball, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; warm band sphere diameter 0.40, sphere center [0, 0.20, 0]; rolls freely in any direction",
        note="aabb covers sphere bounds (0.4 x 0.4 x 0.4); ideal collider is a sphere radius 0.20 centered at [0, 0.20, 0]",
        metadata={"ideal_collider": "sphere", "radius": 0.20, "center": [0.0, 0.20, 0.0],
                  "diameter": 0.40, "mass_class": "normal"}),
    "ball_heavy": dict(build=build_ball_heavy, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; dark metal sphere diameter 0.60, sphere center [0, 0.30, 0]; heavy rolling ball",
        note="aabb covers sphere bounds (0.6 x 0.6 x 0.6); ideal collider is a sphere radius 0.30 centered at [0, 0.30, 0]",
        metadata={"ideal_collider": "sphere", "radius": 0.30, "center": [0.0, 0.30, 0.0],
                  "diameter": 0.60, "mass_class": "heavy"}),
    "bridge_high": dict(build=build_bridge_high, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; spans X (length 3.0); deck 3.0 x 0.15 x 0.8 with walk surface top y=1.2 (underside y=1.05); four legs reach ground, corner posts rise to y=1.46, side rails top y=1.6 on both Z sides",
        note="collider hint: aabb slab covers deck only (3.0 x 0.15 x 0.8 at y 1.05..1.20, deck_top_y 1.2); a solid aabb 3.0 x 1.2 x 0.8 covers the space under the deck for blocking; side rails and posts above the deck are visual-only",
        metadata={"kind": "bridge", "deck_top_y": 1.2, "deck_size": [3.0, 0.15, 0.8],
                  "deck_bottom_y": 1.05, "spans": "X", "rail_top_y": 1.6, "rail_height": 0.4,
                  "leg_height": 1.05, "post_top_y": 1.46,
                  "deck_parts": ["deck"], "leg_parts": ["leg_xpos_zpos", "leg_xneg_zpos", "leg_xpos_zneg", "leg_xneg_zneg"],
                  "visual_only_parts": ["post_leg_xpos_zpos", "post_leg_xneg_zpos", "post_leg_xpos_zneg", "post_leg_xneg_zneg", "rail_left", "rail_right"]}),
    "moving_platform": dict(build=build_moving_platform, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square plate 1.2 x 1.2, deck top y=0.16; middle deck area (0.16 lower than yellow edge trim at y=0.16); orange arrows point +X (travel direction)",
        note="aabb covers whole platform (1.2 x 0.16 x 1.2); deck/trim top at deck_top_y 0.16 is the walk surface; whole asset translates along the travel axis",
        metadata={"kind": "moving_platform", "deck_top_y": 0.16, "deck_size": [1.2, 0.16, 1.2],
                  "deck_part": "deck", "trim_parts": ["trim_xpos", "trim_xneg", "trim_zpos", "trim_zneg"],
                  "arrow_part": "arrows", "arrow_dir": "+X"}),
    "rotating_platform": dict(build=build_rotating_platform, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; octagonal turntable radius 0.70, deck top y=0.16 with yellow rim, orange center hub and four cream radial marks; spins about Y axis",
        note="aabb covers turntable bounds (1.4 x 0.16 x 1.4); ideal collider is a cylinder radius 0.70 about the Y axis; rotate whole asset about Y around pivot [0,0,0]",
        metadata={"kind": "rotating_platform", "deck_top_y": 0.16, "radius": 0.70, "axis": "y",
                  "sides": 8, "base_part": "base", "rim_part": "rim", "deck_part": "deck",
                  "hub_part": "hub", "marks_part": "radial_marks"}),
    "door_slide": dict(build=build_door_slide, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; sliding panel 1.0 wide (X) x 1.6 high (Y) x 0.12 thick (Z) inside a thin frame; slides along +X; handles on both Z faces near +X edge",
        note="aabb covers closed door incl. frame (1.0 x 1.6 x 0.12); open_mode slide: translate panel + handles along +X by slide_distance 1.0; frame stays static",
        metadata={"open_mode": "slide", "slide_axis": "x", "slide_dir": "+X", "slide_distance": 1.0,
                  "panel_part": "panel", "handle_parts": ["handle_front", "handle_back"],
                  "static_frame_parts": ["frame_left", "frame_right", "frame_top", "frame_bottom"]}),
    "lever": dict(build=build_lever, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square base 0.35 x 0.35 (0.06 tall), pivot at [0, 0.10, 0]; handle tilted +13 deg toward +X, yellow knob top y=0.60",
        note="aabb covers whole lever incl. tilted handle and knob (0.35 x 0.6 x 0.35); handle+knob rotate about the Y=pivot_y axis along Z at [0, 0.10, 0]; base, collar static",
        metadata={"kind": "lever", "pivot_y": 0.10, "pivot": [0.0, 0.10, 0.0], "axis": "z",
                  "tilt_deg": 13.0, "tilt_dir": "+X", "swing_deg": 25.0,
                  "handle_part": "handle", "knob_part": "knob", "static_parts": ["base", "collar"]}),
    "spring_pad": dict(build=build_spring_pad, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square base 0.8 x 0.8 (0.05 tall), stacked coil rings + center guide up to y=0.24, orange pad 0.72 x 0.06 x 0.72 with top y=0.30",
        note="aabb covers resting spring pad (0.8 x 0.3 x 0.8); pad moves down along -Y when loaded and springs back up (+Y launch); pad_top_y 0.30, compressed_top_y 0.12",
        metadata={"kind": "spring_pad", "pad_part": "pad", "pad_top_y": 0.30,
                  "compressed_top_y": 0.12, "compression_axis": "y", "launch_dir": "+Y",
                  "spring_parts": ["spring_low", "spring_mid", "spring_high"], "guide_part": "guide"}),
    "key": dict(build=build_key, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; lying key 0.35 long along X (bow ring upright at -X, shaft+two teeth toward +X), 0.12 high, 0.08 thick",
        note="aabb covers whole key (0.35 x 0.12 x 0.08); pickup trigger (no solid collision needed), collects when player overlaps; optional idle spin about Y",
        metadata={"kind": "pickup", "pickup": True, "pickup_radius": 0.25, "spin_axis": "y",
                  "bow_part": "bow", "shaft_part": "shaft", "tooth_parts": ["tooth_1", "tooth_2"]}),
    "target": dict(build=build_target, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; flat square pad 0.8 x 0.8 (0.02 tall) with concentric bullseye disc radius 0.36: cream outer, red ring (r 0.17..0.29), yellow center (r 0.10), top surface y=0.06; bullseye faces +Y",
        note="aabb covers whole pad (0.8 x 0.06 x 0.8); flat floor target pad, hit when something touches its top disc (radius 0.36)",
        metadata={"kind": "target", "face_normal": "+Y", "top_y": 0.06, "radius": 0.36,
                  "ring_radii": [0.10, 0.17, 0.29, 0.36],
                  "parts_by_ring": {"center": "bullseye", "red_ring": "ring_red", "outer": "disc_outer"}}),
    "checkpoint": dict(build=build_checkpoint, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; flag pole at [0, y, -0.16] from ground to y=1.20 with yellow finial; red pennant waves from the pole toward +Z (z -0.12..0.20, x +-0.06, y 0.80..1.12); foot at z -0.20..-0.08",
        note="aabb covers whole checkpoint (0.15 x 1.2 x 0.4); trigger volume around the pole (radius ~0.5); flag and finial are visual only",
        metadata={"kind": "checkpoint", "pole_base": [0.0, 0.0, -0.16], "pole_top_y": 1.20,
                  "flag_part": "flag", "flag_dir": "+Z", "flag_span_y": [0.80, 1.12],
                  "trigger_radius": 0.5, "pole_part": "pole", "finial_part": "finial"}),
    "spikes": dict(build=build_spikes, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; 1.0 x 1.0 metal plate 0.05 thick with 3x3 grid of 9 pyramid spikes (spacing 0.32, tip y=0.25); hazard faces +Y",
        note="aabb covers whole plate + spikes (1.0 x 0.25 x 1.0); damage when player stands on/overlaps the plate; spikes are visual, no per-spike colliders",
        metadata={"kind": "hazard", "hazard": "spikes", "plate_part": "plate", "plate_top_y": 0.05,
                  "spike_count": 9, "spike_grid": [3, 3], "grid_spacing": 0.32,
                  "spike_tip_y": 0.25, "spike_height": 0.20,
                  "spike_parts": ["spike_1", "spike_2", "spike_3", "spike_4", "spike_5", "spike_6", "spike_7", "spike_8", "spike_9"]}),
    "seesaw": dict(build=build_seesaw, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; 2.0 long plank along X (0.5 wide Z, 0.08 thick) tilted %.2f deg about Z on central fulcrum at [0, %.3f, 0]; -X end rests on ground, +X end raised to y=0.45; orange grips near both ends" % (SEESAW_ANG, SEESAW_PIVOT_Y),
        note="aabb covers whole tilted seesaw (2.0 x 0.45 x 0.5); plank+grips rotate about Z at pivot [0, pivot_y, 0]; base+axle static; tilt angle +/-15 deg about pivot_y",
        metadata={"kind": "seesaw", "pivot_y": SEESAW_PIVOT_Y, "pivot": [0.0, SEESAW_PIVOT_Y, 0.0],
                  "axis": "z", "tilt_deg": round(SEESAW_ANG, 3), "plank_length": round(SEESAW_LEN, 4),
                  "plank_thickness": SEESAW_T, "high_end": "+X",
                  "rotating_parts": ["plank", "grip_l", "grip_r"], "static_parts": ["base", "axle"]}),
    "crate_breakable": dict(build=build_crate_breakable, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; cracked wooden crate 0.6 x 0.6 x 0.6 (warm wood body, dark lid, two dark metal bands at y 0.04..0.16 and 0.36..0.48, orange crack marks on +Z face)",
        note="aabb covers whole crate (0.6 x 0.6 x 0.6); breaks when hit hard or on impact beyond break speed; after breaking hide top-level asset and spawn 4-6 debris chunks",
        metadata={"kind": "breakable", "breakable": True, "size": [0.6, 0.6, 0.6],
                  "body_part": "body", "lid_part": "lid", "band_parts": ["band_lo", "band_hi"],
                  "crack_parts": ["crack_1", "crack_2"], "suggested_debris": 4}),
    "launcher": dict(build=build_launcher, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square base 0.8 x 0.8 (0.18 tall), box housing 0.52 wide x 0.60 deep up to y=0.42, octagonal metal barrel along +Z from z=0.10 to z=0.34, orange muzzle ring at z=0.33..0.39, dark bore at z=0.38..0.40; fires toward +Z",
        note="aabb covers base+housing+barrel (0.8 x 0.5 x 0.8); muzzle at [0, 0.35, 0.40]; fire direction +Z, eject player/ball from around [0, 0.35, 0.30]",
        metadata={"kind": "launcher", "fire_dir": "+Z", "muzzle": [0.0, 0.35, 0.40],
                  "muzzle_y": 0.35, "barrel_axis": "z", "barrel_radius": 0.11,
                  "base_part": "base", "housing_part": "housing", "barrel_parts": ["barrel", "muzzle_ring", "bore"]}),
    "wind_fan": dict(build=build_wind_fan, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; base 0.60 wide x 0.30 deep (0.10 tall), dark post up to y=0.50, round housing radius 0.50 centered [0, 0.50, 0] with orange 4-blade rotor facing +Z; blows wind toward +Z",
        note="aabb covers whole fan (1.0 x 1.0 x 0.3); wind zone is a box/cylinder in front of the housing from z=0.10 toward +Z (wind_dir +Z); rotor is visual, no collision needed beyond housing",
        metadata={"kind": "wind_fan", "wind_dir": "+Z", "wind_zone_dir": "+Z",
                  "housing_center": [0.0, 0.50, 0.0], "housing_radius": 0.50,
                  "rotor_part": "blades", "hub_part": "hub", "rotor_z": 0.10,
                  "base_part": "base", "post_part": "post"}),
    "vent": dict(build=build_vent, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square floor grate frame 0.6 x 0.6 (0.06 tall) with 7 parallel metal slats along X at top y=0.08; air or hazard comes out along +Y",
        note="aabb covers the floor grate (0.6 x 0.08 x 0.6); floor-level trigger zone (updraft or hazard) above the grate; slats are visual",
        metadata={"kind": "vent", "vent_dir": "+Y", "flow_dir": "+Y", "top_y": 0.08,
                  "slat_count": 7, "frame_part": "frame",
                  "slat_parts": ["slat_1", "slat_2", "slat_3", "slat_4", "slat_5", "slat_6", "slat_7"]}),
    "pad_ice": dict(build=build_pad_ice, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square frictionless ice pad 1.2 x 1.2 (0.06 tall): pale frost tile, mid frost border, three cream glint streaks; slippery surface top y=0.06",
        note="aabb covers the pad (1.2 x 0.06 x 1.2); surface modifier zone: when player stands on top (contact y~0.06) apply low friction/ice physics; no solid obstruction",
        metadata={"kind": "surface", "surface": "ice", "friction": 0.05, "tile_parts": ["base", "tile"],
                  "streak_parts": ["streak_1", "streak_2", "streak_3"], "top_y": 0.06}),
    "pad_mud": dict(build=build_pad_mud, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; square mud pad 1.2 x 1.2 (0.06 tall): dark mud base, lighter mud puddle with three arms, one stone clump; slow surface top y=0.06",
        note="aabb covers the pad (1.2 x 0.06 x 1.2); surface modifier zone: when player stands on top (contact y~0.06) apply high friction/slow movement; no solid obstruction",
        metadata={"kind": "surface", "surface": "mud", "friction": 0.9, "speed_scale": 0.55,
                  "base_part": "base", "puddle_part": "puddle", "arm_parts": ["arm_1", "arm_2", "arm_3"],
                  "clump_part": "clump_1", "top_y": 0.06}),
    "tree": dict(build=build_tree, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; broadleaf tree 1.6 x 3.2 x 1.6: dark brown trunk tapered 8-gon up to y=1.7, four overlapping canopy spheres (rust main radius 0.80 centered y=2.4, amber, ochre, dark top) reaching y=3.2",
        note="aabb covers canopy and trunk (1.6 x 3.2 x 1.6); solid collider is the trunk cylinder radius ~0.16..0.22 from y 0 to 1.7; canopy is visual only",
        metadata={"kind": "tree", "tree_style": "broadleaf", "trunk_radius": 0.18, "trunk_height": 1.7,
                  "canopy_radius": 0.80, "canopy_center_y": 2.4, "trunk_part": "trunk",
                  "canopy_parts": ["canopy_main", "canopy_right", "canopy_left", "canopy_top"]}),
    "tree_pine": dict(build=build_tree_pine, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; conifer 1.4 x 3.8 x 1.4: dark brown trunk tapered 8-gon up to y=1.05, three stacked 8-gon pyramid tiers (dark rust amber) with bases at y 0.80/1.55/2.35 and apex y=3.8",
        note="aabb covers canopy and trunk (1.4 x 3.8 x 1.4); solid collider is the trunk cylinder radius ~0.16 from y 0 to 1.05; tiers are visual only",
        metadata={"kind": "tree", "tree_style": "pine", "trunk_radius": 0.16, "trunk_height": 1.05,
                  "tier_count": 3, "tier_base_radii": [0.70, 0.52, 0.34], "apex_y": 3.8,
                  "trunk_part": "trunk", "tier_parts": ["tier_1", "tier_2", "tier_3"]}),
    "rock": dict(build=build_rock, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; irregular low-poly gray-brown boulder 1.2 x 0.8 x 1.0 built from 6-sided rings, mid stone lower body + lighter top cap, base at y=0",
        note="aabb covers boulder (1.2 x 0.8 x 1.0); solid full-body collider (terrain/obstacle); single part pair boulder_low+boulder_top",
        metadata={"kind": "rock", "radius_x": 0.60, "radius_z": 0.50, "height": 0.80,
                  "parts": ["boulder_low", "boulder_top"]}),
    "bush": dict(build=build_bush, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; round shrub 0.8 x 0.5 x 0.8: central rust clump radius 0.25 centered y=0.25 plus four offset clumps (at x/z +/-0.227, radius 0.20) in amber/ochre/dark leaf colors",
        note="aabb covers shrub (0.8 x 0.5 x 0.8); soft obstacle only, no solid collider needed (walk-through decor)",
        metadata={"kind": "bush", "radius": 0.40, "height": 0.50,
                  "clump_parts": ["clump_main", "clump_xpos", "clump_xneg", "clump_zpos", "clump_zneg"]}),
    "fence": dict(build=build_fence, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; fence panel spanning X 2.0 x 0.1 thick x 0.8 high: three posts (at x -0.95, 0, 0.85; 0.10 wide x 0.76 tall, orange caps to y=0.80) and two light rails along X (y 0.36..0.50 and 0.54..0.68)",
        note="aabb covers whole fence panel (2.0 x 0.8 x 0.1); solid collider = full aabb 2.0 x 0.8 x 0.05..0.1 slab",
        metadata={"kind": "fence", "spans": "X", "length": 2.0, "height": 0.8, "thickness": 0.1,
                  "post_count": 3, "post_parts": ["post_left", "post_mid", "post_right"],
                  "rail_parts": ["rail_low", "rail_high"]}),
    "hedge": dict(build=build_hedge, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; hedge block spanning X 2.0 x 0.9 high x 0.5 deep: dark core plus offset rust/amber/ochre leaf blocks, top blocks reach y=0.90 and front/back blocks reach z +/-0.25",
        note="aabb covers hedge (2.0 x 0.9 x 0.5); solid full-body collider (2.0 x 0.9 x 0.5 box)",
        metadata={"kind": "hedge", "spans": "X", "length": 2.0, "height": 0.9, "depth": 0.5,
                  "core_part": "core",
                  "block_parts": ["block_left", "block_right", "block_top_a", "block_top_b", "block_front", "block_back"]}),
    "sign": dict(build=build_sign, pivot=[0.0, 0.0, 0.0],
        desc="base center on ground y=0; wooden sign 0.8 wide (X) x 1.2 high (Y) x 0.12 thick (Z): post 0.12 x 0.12 from ground to y=0.72, board 0.80 x 0.50 x 0.06 at y 0.70..1.20, yellow panel with two dark text bars on +Z face",
        note="aabb covers whole sign (0.8 x 1.2 x 0.12); face direction +Z (panel faces +Z); solid collider can be post only (0.12 wide) or full board; panel is visual",
        metadata={"kind": "sign", "face_dir": "+Z", "board_size": [0.8, 0.5],
                  "board_center_y": 0.95, "post_part": "post", "board_part": "board",
                  "panel_part": "panel", "bar_parts": ["bar_1", "bar_2"]}),
}


ORDER2 = [
    "ball", "ball_heavy", "bridge_high", "moving_platform", "rotating_platform",
    "door_slide", "lever", "spring_pad", "key", "target", "checkpoint", "spikes",
    "seesaw", "crate_breakable", "launcher", "wind_fan", "vent", "pad_ice",
    "pad_mud", "tree", "tree_pine", "rock", "bush", "fence", "hedge", "sign",
    "wall_tall_1m",
]


def export_asset(name, spec):
    out_dir = os.path.join(bp.PROPS_DIR, name)
    os.makedirs(out_dir, exist_ok=True)
    asset = spec["build"]()
    doc, bounds = bp.build_asset_json(name, spec, asset)
    json_path = os.path.join(out_dir, name + ".json")
    glb_path = os.path.join(out_dir, name + ".glb")
    blend_path = os.path.join(out_dir, name + ".blend")
    with open(json_path, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1)
        f.write("\n")
    bp.reset_scene()
    mats = {m: bp.make_material(m, bp.PALETTE[m]) for m in sorted(asset.mats)}
    coll = bp.bpy.context.scene.collection
    bp.add_asset_objects(asset, mats, coll)
    bp.bpy.ops.export_scene.gltf(filepath=glb_path, export_format="GLB", export_apply=True)
    bp.bpy.ops.wm.save_as_mainfile(filepath=blend_path, check_existing=False)
    tris = sum(p["triangles"] for p in asset.parts)
    verts = sum(p["vertex_count"] for p in asset.parts)
    print("%s: parts=%d tris=%d verts=%d size=%s" % (name, len(asset.parts), tris, verts, bounds["size"]))
    return doc, asset, json_path, glb_path, blend_path


def update_manifest(records):
    with open(bp.MANIFEST, "r", encoding="utf-8") as f:
        man = json.load(f)
    kept = [e for e in man["assets"] if e.get("name") not in records]
    for name in ORDER2:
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
                         "bytes": os.path.getsize(json_path), "sha256": bp.sha256_file(json_path)},
                "blend": {"path": "assets/props/%s/%s.blend" % (name, name),
                          "bytes": "unstable (reference only)"},
                "glb": {"path": "assets/props/%s/%s.glb" % (name, name),
                        "bytes": os.path.getsize(glb_path), "sha256": bp.sha256_file(glb_path)},
            },
        }
        kept.append(entry)
    man["assets"] = kept
    with open(bp.MANIFEST, "w", encoding="utf-8") as f:
        json.dump(man, f, indent=2)
        f.write("\n")


def render_sheet(path, placements, cam_engine, target_engine, ortho_scale):
    from mathutils import Vector
    bp.reset_scene()
    scene = bp.bpy.context.scene
    mats = {m: bp.make_material(m, bp.PALETTE[m]) for m in sorted(bp.PALETTE)}
    coll = scene.collection
    for name, offset in placements:
        asset = SPECS[name]["build"]()
        bp.add_asset_objects(asset, mats, coll, bp.e2b(offset))
    cam_data = bp.bpy.data.cameras.new("preview_cam")
    cam_data.type = "ORTHO"
    cam_data.ortho_scale = ortho_scale
    cam = bp.bpy.data.objects.new("preview_cam", cam_data)
    coll.objects.link(cam)
    loc = bp.e2b(cam_engine)
    target = bp.e2b(target_engine)
    cam.location = loc
    cam.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam
    pm = bp.bpy.data.meshes.new("ground")
    s = 20.0
    pm.from_pydata([(-s, -s, 0), (s, -s, 0), (s, s, 0), (-s, s, 0)], [], [(0, 1, 2, 3)])
    pm.update()
    g = bp.bpy.data.objects.new("ground", pm)
    coll.objects.link(g)
    gm = bp.bpy.data.materials.new("ground_mat")
    gm.diffuse_color = (0.16, 0.135, 0.11, 1.0)
    pm.materials.append(gm)
    world = bp.bpy.data.worlds.new("preview_world")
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
    bp.bpy.ops.render.render(write_still=True)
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
        for name in ORDER2:
            records[name] = export_asset(name, SPECS[name])
        update_manifest(records)
        print("manifest updated; assets=%d" % len(records))
    if args.preview:
        row1 = [(n, (-5.4 + 1.8 * i, 0.0, -1.0)) for i, n in enumerate(ORDER2[:13])]
        row2 = [(n, (-5.4 + 1.8 * i, 0.0, 1.2)) for i, n in enumerate(ORDER2[13:])]
        render_sheet(args.preview, row1 + row2, (-9.0, 12.0, 14.0), (0.0, 0.9, 0.0), 15.5)
    if args.preview2:
        row1 = [(n, (-5.4 + 1.8 * i, 0.0, -1.0)) for i, n in enumerate(ORDER2[:13])]
        render_sheet(args.preview2, row1, (-9.0, 9.0, 14.0), (0.0, 0.8, 0.0), 15.5)


if __name__ == "__main__":
    main()
