#!/usr/bin/env python3
"""Runner v2: single improved low-poly humanoid (sim-asset-v1), standalone.
Run: blender -b -P scripts/blender_object.py [-- --preview /tmp/opencode/runner_v2.png]
Outputs assets/characters/runner_v2/runner_v2.{json,glb,blend}. 20 parts, 1100 tris,
20-frame/24fps run cycle with 11 uniform keyframes + idle + 16-frame/24fps non-looping
jump clip (17 keys every frame: coil crouch, launch, rise tuck, apex, reach down,
landing crouch, recover to idle), carry_run (20-frame/24fps loop, 11 uniform keys every
2 frames: same run legs/hips/bob with arms held in the bent carry pose), 8-frame/24fps
non-looping grab clip (9 keyframes: reach, grasp, close to box hold), 12-frame/24fps
looping carry clip (7 keys every 2 frames: bent-arm hold of an imagined 0.5 m cube,
slight heft), and two 16-frame/24fps stair loops (9 uniform keys every 2 frames, f16 ==
f0): stairs_up (alternating high-knee step-up, forward lean, bent arm swing) and
stairs_down (controlled step-down, legs reaching down, slight back lean, braced arms);
top-level "jump"/"carry_run"/"grab"/"carry"/"stairs_up"/"stairs_down" objects, same
keyframe shape as "animation"; standing height 1.0, feet y=0, faces +Z (dark visor +
warm eyes, chest emblem, bright toe caps, dark back plate).
Does not modify scripts/blender_assets.py or existing assets; the runner_v2 entry in
assets/manifest.json is maintained by scripts/blender_assets.py (7 core assets before the
8 generated props; manifest now holds 15 assets / 90 part slots / 3028 tris).
"""
import argparse, json, math, os, sys
import bpy

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_DIR = os.path.join(ROOT, "assets", "characters", "runner_v2")
BASE = "runner_v2"
MATERIALS = {
    "runner_metal":  {"color": [0.72, 0.67, 0.61, 1.0], "hex": "#B8ABA0", "roughness": 0.55},
    "runner_dark":   {"color": [0.18, 0.16, 0.14, 1.0], "hex": "#2E2924", "roughness": 0.65},
    "runner_orange": {"color": [1.00, 0.54, 0.24, 1.0], "hex": "#FF8A3D", "roughness": 0.45},
    "runner_yellow": {"color": [1.00, 0.76, 0.20, 1.0], "hex": "#FFC233", "roughness": 0.35},
}

def r6(x):
    v = round(float(x), 6)
    return 0.0 if v == 0.0 else v

def vec(v):
    return [r6(v[0]), r6(v[1]), r6(v[2])]

def emit(tris, a, b, c, center):
    ux, uy, uz = b[0]-a[0], b[1]-a[1], b[2]-a[2]
    vx, vy, vz = c[0]-a[0], c[1]-a[1], c[2]-a[2]
    n = (uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx)
    cx, cy, cz = (a[0]+b[0]+c[0])/3-center[0], (a[1]+b[1]+c[1])/3-center[1], (a[2]+b[2]+c[2])/3-center[2]
    if n[0]*cx + n[1]*cy + n[2]*cz < 0:
        b, c = c, b
        n = (-n[0], -n[1], -n[2])
    ln = math.sqrt(n[0]*n[0]+n[1]*n[1]+n[2]*n[2]) or 1.0
    tris.append(((a, b, c), (n[0]/ln, n[1]/ln, n[2]/ln)))

def tube(rings, segs):
    """Elliptical cross-sections along local Y: rings [(y, rx, rz)]; returns flat tris."""
    tris = []
    pts = []
    for y, rx, rz in rings:
        ring = []
        for i in range(segs):
            th = 2.0 * math.pi * i / segs
            ring.append((rx*math.cos(th), y, rz*math.sin(th)))
        pts.append(ring)
    for j in range(len(rings)-1):
        yc = (rings[j][0] + rings[j+1][0]) * 0.5
        for i in range(segs):
            k = (i + 1) % segs
            a, b = pts[j][i], pts[j][k]
            c, d = pts[j+1][k], pts[j+1][i]
            emit(tris, a, b, c, (0, yc, 0))
            emit(tris, a, c, d, (0, yc, 0))
    for end, ring in ((0, pts[0]), (len(rings)-1, pts[-1])):
        y = rings[end][0]
        for i in range(segs):
            k = (i + 1) % segs
            emit(tris, (0, y, 0), ring[i], ring[k], (0, y + (0.01 if end else -0.01), 0))
    return tris

def foot_mesh():
    """Tapered wedge foot around ankle pivot: local y -0.07..0, z -0.07..0.15."""
    hw, tw = 0.055, 0.048
    x0, x1 = -hw, hw
    b, t = -0.07, 0.0
    z0, z1 = -0.07, 0.15
    v = [(x0,b,z0), (x1,b,z0), (x1,b,z1), (x0,b,z1),
         (x0-tw/0.055*hw if False else -0.055,t,z0), (0.055,t,z0), (tw,t,z1), (-tw,t,z1)]
    c = (0, -0.035, 0.04)
    tris = []
    for quad in [(0,1,2,3), (4,7,6,5), (0,4,5,1), (3,2,6,7), (0,3,7,4), (1,5,6,2)]:
        a, bb, cc, dd = [v[i] for i in quad]
        emit(tris, a, bb, cc, c); emit(tris, a, cc, dd, c)
    return tris

def prism_mesh(pts, z0, z1):
    """Convex planar polygon in XY extruded along Z (fixed z0..z1)."""
    n = len(pts); tris = []
    c = (sum(p[0] for p in pts)/n, sum(p[1] for p in pts)/n, (z0+z1)*0.5)
    lo = [(x, y, z0) for x, y in pts]; hi = [(x, y, z1) for x, y in pts]
    for i in range(n):
        j = (i+1) % n
        emit(tris, lo[i], lo[j], hi[j], c)
        emit(tris, lo[i], hi[j], hi[i], c)
    for i in range(1, n-1):
        emit(tris, lo[0], lo[i], lo[i+1], c)
        emit(tris, hi[0], hi[i], hi[i+1], c)
    return tris

def box_mesh(x0, x1, y0, y1, z0, z1):
    return prism_mesh([(x0, y0), (x1, y0), (x1, y1), (x0, y1)], z0, z1)

# ---------------------------------------------------------------- runner v2 parts (20)
PARTS = [
    ("head",  [0.0, 0.84, 0.0], "runner_metal", lambda: tube(
        [(0.0,0.045,0.055),(0.025,0.075,0.085),(0.065,0.098,0.105),
         (0.110,0.098,0.105),(0.145,0.075,0.085),(0.160,0.045,0.055)], 12)),
    ("neck",  [0.0, 0.80, 0.0], "runner_dark", lambda: tube(
        [(0.0,0.045,0.050),(0.04,0.045,0.050)], 10)),
    ("torso", [0.0, 0.55, 0.0], "runner_orange", lambda: tube(
        [(0.0,0.105,0.070),(0.06,0.110,0.075),(0.14,0.130,0.085),
         (0.21,0.160,0.095),(0.25,0.130,0.075)], 12)),
    ("pelvis",[0.0, 0.49, 0.0], "runner_yellow", lambda: tube(
        [(-0.06,0.090,0.070),(0.0,0.115,0.080),(0.06,0.115,0.080)], 12)),
    ("upper_arm_L",[0.165,0.78,0.0],"runner_metal", lambda: tube(
        [(-0.16,0.035,0.040),(-0.08,0.050,0.055),(0.0,0.055,0.060)], 10)),
    ("upper_arm_R",[-0.165,0.78,0.0],"runner_metal", lambda: tube(
        [(-0.16,0.035,0.040),(-0.08,0.050,0.055),(0.0,0.055,0.060)], 10)),
    ("lower_arm_L",[0.165,0.62,0.0],"runner_dark", lambda: tube(
        [(-0.18,0.030,0.035),(-0.13,0.045,0.050),(-0.06,0.050,0.055),(0.0,0.055,0.060)], 10)),
    ("lower_arm_R",[-0.165,0.62,0.0],"runner_dark", lambda: tube(
        [(-0.18,0.030,0.035),(-0.13,0.045,0.050),(-0.06,0.050,0.055),(0.0,0.055,0.060)], 10)),
    ("upper_leg_L",[0.075,0.47,0.0],"runner_dark", lambda: tube(
        [(-0.20,0.050,0.060),(-0.10,0.068,0.078),(0.0,0.075,0.085)], 12)),
    ("upper_leg_R",[-0.075,0.47,0.0],"runner_dark", lambda: tube(
        [(-0.20,0.050,0.060),(-0.10,0.068,0.078),(0.0,0.075,0.085)], 12)),
    ("lower_leg_L",[0.075,0.27,0.0],"runner_metal", lambda: tube(
        [(-0.20,0.035,0.040),(-0.13,0.050,0.060),(-0.05,0.058,0.070),(0.0,0.062,0.075)], 12)),
    ("lower_leg_R",[-0.075,0.27,0.0],"runner_metal", lambda: tube(
        [(-0.20,0.035,0.040),(-0.13,0.050,0.060),(-0.05,0.058,0.070),(0.0,0.062,0.075)], 12)),
    ("foot_L",[0.075,0.07,0.0],"runner_dark", foot_mesh),
    ("foot_R",[-0.075,0.07,0.0],"runner_dark", foot_mesh),
    # facing cues (+Z front; local coords relative to parent pivot)
    ("visor",[0.0,0.84,0.0],"runner_dark", lambda: box_mesh(-0.066, 0.066, 0.074, 0.104, 0.068, 0.112)),
    ("eyes",[0.0,0.84,0.0],"runner_yellow", lambda: (
        box_mesh(-0.046, -0.018, 0.082, 0.098, 0.108, 0.124)
        + box_mesh(0.018, 0.046, 0.082, 0.098, 0.108, 0.124))),
    ("chest_emblem",[0.0,0.55,0.0],"runner_yellow", lambda: prism_mesh(
        [(0.0,0.130),(0.042,0.185),(0.0,0.240),(-0.042,0.185)], 0.076, 0.104)),
    ("back_plate",[0.0,0.55,0.0],"runner_dark", lambda: prism_mesh(
        [(-0.080,0.035),(0.080,0.035),(0.108,0.235),(-0.108,0.235)], -0.104, -0.068)),
    ("toe_L",[0.075,0.07,0.0],"runner_yellow", lambda: box_mesh(-0.054, 0.054, -0.07, -0.004, 0.104, 0.158)),
    ("toe_R",[-0.075,0.07,0.0],"runner_yellow", lambda: box_mesh(-0.054, 0.054, -0.07, -0.004, 0.104, 0.158)),
]

def build_part(name, pivot, mat, fn):
    tris = fn()
    verts, norms, idx = [], [], []
    for (tri, n) in tris:
        for p in tri:
            idx.append(len(verts))
            verts.append(vec(p)); norms.append(vec(n))
    return {"name": name, "pivot": vec(pivot), "material": mat,
            "vertices": verts, "normals": norms, "indices": idx,
            "triangles": len(tris), "vertex_count": len(verts)}

part_defs = {p[0]: p for p in PARTS}
parts_json = [build_part(*p) for p in PARTS]
mins = [1e9, 1e9, 1e9]; maxs = [-1e9, -1e9, -1e9]
for p in parts_json:
    pv = p["pivot"]
    for v in p["vertices"]:
        for i in range(3):
            w = pv[i] + v[i]
            mins[i] = min(mins[i], w); maxs[i] = max(maxs[i], w)
bounds = {"min": vec(mins), "max": vec(maxs), "size": vec([maxs[i]-mins[i] for i in range(3)])}

# ---------------------------------------------------------------- FK animation
PIV = {name: list(pivot) for name, pivot, _, _ in PARTS}
def vadd(a, b): return [a[i]+b[i] for i in range(3)]
def vsub(a, b): return [a[i]-b[i] for i in range(3)]
def rx_rot(v, deg):
    a = math.radians(deg); c, s = math.cos(a), math.sin(a)
    return [v[0], v[1]*c - v[2]*s, v[1]*s + v[2]*c]

def foot_low(phi):
    a = math.radians(phi); c, s = math.cos(a), math.sin(a)
    return min(y*c - z*s for y in (-0.07, 0.0) for z in (-0.07, 0.158))

def pose_at(phase, idle=False, carry=False):
    out = {n: {"translation": [0.0,0.0,0.0], "rotation_euler_deg": [0.0,0.0,0.0]} for n in PIV}
    if idle:
        out["lower_arm_L"]["rotation_euler_deg"] = [-8.0,0.0,0.0]
        out["lower_arm_R"]["rotation_euler_deg"] = [-8.0,0.0,0.0]
        return out
    t = 2.0*math.pi*phase
    s = math.sin(t); c = math.cos(t); s2 = math.sin(2.0*t)
    W = PIV["torso"]
    rx_t = 13.0 + 2.5*s2  # athletic forward lean ~10.5-15.5 deg
    A, K, k0 = 48.0, 116.0, 8.0  # thigh swing ±48, swing knee flexion up to 124
    def sw(u):
        u = max(0.0, min(1.0, u))
        return math.sin(math.pi * (u ** 1.5))
    # legs: thigh_L forward at phase 0 (-rx = forward), R opposite; knees flex backward only,
    # peaking mid-swing; stance knee soft-flexes under load; foot pitch targets heel-strike
    # toes-up / toe-off toes-down.
    leg_defs = [
        ("upper_leg_L", "lower_leg_L", "foot_L", "toe_L", -A*c,
         k0 + K*sw(2.0*(phase - 0.5)) + 16.0*max(0.0, s),
         -8.0*c + 24.0*math.sin(math.pi*max(0.0, min(1.0, 2.0*(phase - 0.5))))),
        ("upper_leg_R", "lower_leg_R", "foot_R", "toe_R", A*c,
         k0 + K*sw(2.0*phase) + 16.0*max(0.0, -s),
          8.0*c + 24.0*math.sin(math.pi*max(0.0, min(1.0, 2.0*phase)))),
    ]
    fk = []; lows = []
    for upn, lon, ftn, toen, thigh, knee, phi_tot in leg_defs:
        shank = thigh + knee
        foot_rx = max(-55.0, min(55.0, phi_tot - shank))
        knee_p = vadd(PIV[upn], rx_rot(vsub(PIV[lon], PIV[upn]), thigh))
        ankle = vadd(knee_p, rx_rot(vsub(PIV[ftn], PIV[lon]), shank))
        lows.append(ankle[1] + foot_low(shank + foot_rx))
        fk.append((upn, lon, ftn, toen, thigh, knee, foot_rx, knee_p, ankle))
    bob = -min(lows)  # plant lowest stance foot corner exactly on y=0
    def torso_pt(p):
        return vadd([W[0], W[1]+bob, W[2]], rx_rot(vsub(p, W), rx_t))
    out["torso"]["translation"] = [0.0, r6(bob), 0.0]
    out["torso"]["rotation_euler_deg"] = [rx_t, 0.0, 0.0]
    out["pelvis"]["translation"] = [0.0, r6(bob), 0.0]
    for n in ("chest_emblem", "back_plate"):
        out[n]["translation"] = [0.0, r6(bob), 0.0]
        out[n]["rotation_euler_deg"] = [rx_t, 0.0, 0.0]
    n_anim = torso_pt(PIV["neck"])
    out["neck"]["translation"] = vec(vsub(n_anim, PIV["neck"]))
    out["neck"]["rotation_euler_deg"] = vec([rx_t, 0.0, 0.0])
    h_anim = vadd(n_anim, rx_rot(vsub(PIV["head"], PIV["neck"]), rx_t))
    h_rot = rx_t - 4.0 - 1.5*s2
    out["head"]["translation"] = vec(vsub(h_anim, PIV["head"]))
    out["head"]["rotation_euler_deg"] = vec([h_rot, 0.0, 0.0])
    for n in ("visor", "eyes"):
        out[n]["translation"] = vec(vsub(h_anim, PIV["head"]))
        out[n]["rotation_euler_deg"] = vec([h_rot, 0.0, 0.0])
    for upn, lon, ftn, toen, thigh, knee, foot_rx, knee_p0, ankle0 in fk:
        hip = [PIV[upn][0], PIV[upn][1] + bob, PIV[upn][2]]
        knee_p = vadd(hip, rx_rot(vsub(PIV[lon], PIV[upn]), thigh))
        ankle = vadd(knee_p, rx_rot(vsub(PIV[ftn], PIV[lon]), thigh + knee))
        out[upn]["translation"] = vec(vsub(hip, PIV[upn]))
        out[upn]["rotation_euler_deg"] = vec([thigh, 0.0, 0.0])
        out[lon]["translation"] = vec(vsub(knee_p, PIV[lon]))
        out[lon]["rotation_euler_deg"] = vec([thigh + knee, 0.0, 0.0])
        out[ftn]["translation"] = vec(vsub(ankle, PIV[ftn]))
        out[ftn]["rotation_euler_deg"] = vec([thigh + knee + foot_rx, 0.0, 0.0])
        out[toen]["translation"] = vec(vsub(ankle, PIV[ftn]))
        out[toen]["rotation_euler_deg"] = vec([thigh + knee + foot_rx, 0.0, 0.0])
    # arms counter-swing legs (L leg forward at phase 0 => L arm back, +rx = backward);
    # elbows flex forward (-rx) more on the forward arm. carry=True replaces the swing
    # with the bent carry hold (hands ~0.58 m high at +0.29 m forward, slight heft).
    if carry:
        arms = [("upper_arm_L", "lower_arm_L", -28.0 - 2.0*s2, -45.0 + 2.5*s2),
                ("upper_arm_R", "lower_arm_R", -28.0 - 2.0*s2, -45.0 + 2.5*s2)]
    else:
        arms = [("upper_arm_L", "lower_arm_L", rx_t + 44.0*c, -(70.0 - 20.0*c)),
                ("upper_arm_R", "lower_arm_R", rx_t - 44.0*c, -(70.0 + 20.0*c))]
    for upn, lon, up_rx, elbow in arms:
        sh = torso_pt(PIV[upn])
        out[upn]["translation"] = vec(vsub(sh, PIV[upn]))
        out[upn]["rotation_euler_deg"] = vec([up_rx, 0.0, 0.0])
        el = vadd(sh, rx_rot(vsub(PIV[lon], PIV[upn]), up_rx))
        out[lon]["translation"] = vec(vsub(el, PIV[lon]))
        out[lon]["rotation_euler_deg"] = vec([up_rx + elbow, 0.0, 0.0])
    return out

FPS, FRAMES = 24, 20
KF_FRAMES = list(range(0, FRAMES + 1, 2))  # 11 uniform keys, every 2 frames
keyframes = []
for f in KF_FRAMES:
    ph = 0.0 if f == FRAMES else f / float(FRAMES)
    keyframes.append({"frame": f, "time": r6(f / FPS), "parts": pose_at(ph)})

# ---- jump clip: 16 frames @ 24 fps (frames 0..16, non-looping; f0 == f16 == idle)
# 17 keys, one per frame. params: (lift of lowest foot corner, torso lean,
# head world rx, legL, legR, armL, armR); leg = (thigh, knee, foot_world_rx),
# arm = (upper_world_rx, elbow_rel_rx). Negative thigh/arm rx = forward/up.
JUMP_FRAMES = 16
JUMP_KF_FRAMES = list(range(0, JUMP_FRAMES + 1))  # 17 keys, every frame
JUMP_KEYS = [
    (0.00,  0.0,  0.0, (  0.0,   0.0,  0.0), (  0.0,   0.0,  0.0), (   0.0,  -8.0), (   0.0,  -8.0)),  # 0 idle
    (0.00,  8.0,  4.0, (-20.0,  36.0,  0.0), (-18.0,  32.0,  0.0), (  18.0, -16.0), (  22.0, -14.0)),  # 1 anticipation
    (0.00, 20.0,  9.0, (-48.0,  88.0,  0.0), (-46.0,  84.0,  0.0), (  48.0, -20.0), (  52.0, -18.0)),  # 2 crouch load
    (0.00, 28.0, 13.0, (-62.0, 116.0,  0.0), (-60.0, 112.0,  0.0), (  72.0, -24.0), (  76.0, -22.0)),  # 3 deep coil, arms back
    (0.02, 18.0,  6.0, (-34.0,  62.0, 18.0), (-32.0,  58.0, 18.0), ( -22.0, -24.0), ( -16.0, -26.0)),  # 4 launch drive
    (0.10,  6.0, -2.0, ( -8.0,  12.0, 34.0), ( -8.0,  12.0, 34.0), ( -90.0, -20.0), ( -84.0, -24.0)),  # 5 takeoff extend
    (0.22,  3.0, -4.0, (-32.0,  50.0, 26.0), (-24.0,  40.0, 24.0), (-128.0, -22.0), (-120.0, -26.0)),  # 6 rise
    (0.31,  8.0,  0.0, (-60.0,  94.0, 16.0), (-48.0,  78.0, 14.0), (-148.0, -20.0), (-138.0, -26.0)),  # 7 tuck start
    (0.36, 12.0,  4.0, (-76.0, 114.0, 10.0), (-64.0, 100.0, 10.0), (-160.0, -18.0), (-150.0, -24.0)),  # 8 apex tuck
    (0.33,  9.0,  2.0, (-56.0,  88.0,  6.0), (-48.0,  76.0,  6.0), (-122.0, -24.0), (-114.0, -30.0)),  # 9 start descend
    (0.22,  4.0, -2.0, (-28.0,  40.0, -8.0), (-24.0,  34.0, -8.0), ( -76.0, -30.0), ( -70.0, -34.0)),  # 10 reach down
    (0.10,  8.0,  2.0, (-20.0,  32.0, -6.0), (-18.0,  30.0, -6.0), ( -32.0, -34.0), ( -28.0, -38.0)),  # 11 pre-land
    (0.00, 16.0,  6.0, (-36.0,  68.0,  0.0), (-34.0,  64.0,  0.0), (  12.0, -30.0), (  12.0, -30.0)),  # 12 touchdown
    (0.00, 26.0, 11.0, (-56.0, 104.0,  0.0), (-52.0,  98.0,  0.0), ( -26.0, -34.0), ( -22.0, -36.0)),  # 13 landing crouch
    (0.00, 16.0,  6.0, (-32.0,  58.0,  0.0), (-30.0,  54.0,  0.0), (  -8.0, -22.0), (  -8.0, -22.0)),  # 14 absorb
    (0.00,  6.0,  2.0, (-10.0,  18.0,  0.0), (-10.0,  18.0,  0.0), (   4.0, -12.0), (   4.0, -12.0)),  # 15 recover
    (0.00,  0.0,  0.0, (  0.0,   0.0,  0.0), (  0.0,   0.0,  0.0), (   0.0,  -8.0), (   0.0,  -8.0)),  # 16 idle (start pose)
]

def jump_pose(lift, lean, head_rx, leg_l, leg_r, arm_l, arm_r):
    out = {n: {"translation": [0.0,0.0,0.0], "rotation_euler_deg": [0.0,0.0,0.0]} for n in PIV}
    W = PIV["torso"]
    fk = []; lows = []
    for side, (thigh, knee, foot_world) in (("L", leg_l), ("R", leg_r)):
        upn, lon, ftn, toen = "upper_leg_"+side, "lower_leg_"+side, "foot_"+side, "toe_"+side
        knee_p = vadd(PIV[upn], rx_rot(vsub(PIV[lon], PIV[upn]), thigh))
        ankle = vadd(knee_p, rx_rot(vsub(PIV[ftn], PIV[lon]), thigh + knee))
        lows.append(ankle[1] + foot_low(foot_world))
        fk.append((upn, lon, ftn, toen, thigh, knee, foot_world))
    root = lift - min(lows)  # lowest foot corner sits at y=lift (0 = planted)
    def torso_pt(p):
        return vadd([W[0], W[1]+root, W[2]], rx_rot(vsub(p, W), lean))
    out["torso"]["translation"] = [0.0, r6(root), 0.0]
    out["torso"]["rotation_euler_deg"] = [lean, 0.0, 0.0]
    out["pelvis"]["translation"] = [0.0, r6(root), 0.0]
    for n in ("chest_emblem", "back_plate"):
        out[n]["translation"] = [0.0, r6(root), 0.0]
        out[n]["rotation_euler_deg"] = [lean, 0.0, 0.0]
    n_anim = torso_pt(PIV["neck"])
    out["neck"]["translation"] = vec(vsub(n_anim, PIV["neck"]))
    out["neck"]["rotation_euler_deg"] = vec([lean, 0.0, 0.0])
    h_anim = vadd(n_anim, rx_rot(vsub(PIV["head"], PIV["neck"]), lean))
    out["head"]["translation"] = vec(vsub(h_anim, PIV["head"]))
    out["head"]["rotation_euler_deg"] = vec([head_rx, 0.0, 0.0])
    for n in ("visor", "eyes"):
        out[n]["translation"] = vec(vsub(h_anim, PIV["head"]))
        out[n]["rotation_euler_deg"] = vec([head_rx, 0.0, 0.0])
    for upn, lon, ftn, toen, thigh, knee, foot_world in fk:
        hip = [PIV[upn][0], PIV[upn][1] + root, PIV[upn][2]]
        knee_p = vadd(hip, rx_rot(vsub(PIV[lon], PIV[upn]), thigh))
        ankle = vadd(knee_p, rx_rot(vsub(PIV[ftn], PIV[lon]), thigh + knee))
        out[upn]["translation"] = vec(vsub(hip, PIV[upn]))
        out[upn]["rotation_euler_deg"] = vec([thigh, 0.0, 0.0])
        out[lon]["translation"] = vec(vsub(knee_p, PIV[lon]))
        out[lon]["rotation_euler_deg"] = vec([thigh + knee, 0.0, 0.0])
        out[ftn]["translation"] = vec(vsub(ankle, PIV[ftn]))
        out[ftn]["rotation_euler_deg"] = vec([foot_world, 0.0, 0.0])
        out[toen]["translation"] = vec(vsub(ankle, PIV[ftn]))
        out[toen]["rotation_euler_deg"] = vec([foot_world, 0.0, 0.0])
    for side, (arm_rx, elbow) in (("L", arm_l), ("R", arm_r)):
        upn, lon = "upper_arm_"+side, "lower_arm_"+side
        sh = torso_pt(PIV[upn])
        out[upn]["translation"] = vec(vsub(sh, PIV[upn]))
        out[upn]["rotation_euler_deg"] = vec([arm_rx, 0.0, 0.0])
        el = vadd(sh, rx_rot(vsub(PIV[lon], PIV[upn]), arm_rx))
        out[lon]["translation"] = vec(vsub(el, PIV[lon]))
        out[lon]["rotation_euler_deg"] = vec([arm_rx + elbow, 0.0, 0.0])
    return out

jump_keyframes = [
    {"frame": f, "time": r6(f / FPS), "parts": jump_pose(*k)} for f, k in zip(JUMP_KF_FRAMES, JUMP_KEYS)
]

# ---- grab clip: 8 frames @ 24 fps (frames 0..8, non-looping; f0 == f8 == idle)
# params same as jump (lift=0, feet planted): (lift, lean, head_rx, legL, legR, armL, armR)
# reach forward (-arm rx => +Z), hands close, pull an imagined 0.5 m cube to carry hold.
GRAB_FRAMES = 8
GRAB_KEYS = [
    (0.0,  0.0,  0.0, (  0.0,   0.0, 0.0), (  0.0,   0.0, 0.0), (   0.0,  -8.0), (   0.0,  -8.0)),  # 0 idle
    (0.0, -3.0, -2.0, ( -6.0,  12.0, 0.0), ( -6.0,  12.0, 0.0), (  22.0, -18.0), (  22.0, -18.0)),  # 1 wind-up back
    (0.0, 12.0,  3.0, ( -8.0,  16.0, 0.0), ( -8.0,  16.0, 0.0), ( -60.0, -16.0), ( -60.0, -16.0)),  # 2 reach start
    (0.0, 16.0,  2.0, (-10.0,  20.0, 0.0), (-10.0,  20.0, 0.0), ( -84.0, -10.0), ( -84.0, -10.0)),  # 3 full reach (+Z)
    (0.0, 15.0,  6.0, (-10.0,  20.0, 0.0), (-10.0,  20.0, 0.0), ( -78.0, -28.0), ( -78.0, -28.0)),  # 4 grasp (hands close)
    (0.0, 12.0,  6.0, (-10.0,  20.0, 0.0), (-10.0,  20.0, 0.0), ( -48.0, -70.0), ( -48.0, -70.0)),  # 5 pull in (elbows flex)
    (0.0, 10.0,  5.0, (-10.0,  20.0, 0.0), (-10.0,  20.0, 0.0), ( -30.0, -48.0), ( -30.0, -48.0)),  # 6 box hold
    (0.0,  4.0,  2.0, ( -4.0,   8.0, 0.0), ( -4.0,   8.0, 0.0), ( -12.0, -22.0), ( -12.0, -22.0)),  # 7 settle
    (0.0,  0.0,  0.0, (  0.0,   0.0, 0.0), (  0.0,   0.0, 0.0), (   0.0,  -8.0), (   0.0,  -8.0)),  # 8 idle
]
grab_keyframes = [
    {"frame": f, "time": r6(f / FPS), "parts": jump_pose(*k)} for f, k in enumerate(GRAB_KEYS)
]

# ---- carry clip: 12-frame loop @ 24 fps (7 uniform keys every 2 frames; frame 12 == 0)
# bent-arm hold: hands ~y 0.58 at z ~+0.29 (back face of imagined 0.5 m cube spans
# z 0.29..0.79), slight forward lean 8..12 deg, subtle knee heft; feet stay flat y=0.
CARRY_FRAMES = 12
CARRY_KF_FRAMES = list(range(0, CARRY_FRAMES + 1, 2))  # 7 uniform keys
CARRY_KEYS = []
for i, f in enumerate(CARRY_KF_FRAMES):
    if i == len(CARRY_KF_FRAMES) - 1:
        # closing key duplicates the first (exact loop seam; avoids sin(2*pi) drift)
        CARRY_KEYS.append((0.0, 10.0, 5.0, (-10.0, 20.0, 0.0), (-10.0, 20.0, 0.0), (-28.0, -45.0), (-28.0, -45.0)))
        continue
    s = math.sin(2.0 * math.pi * i / 6.0)
    thigh = -10.0 - 2.0 * s
    CARRY_KEYS.append((
        0.0, 10.0 + 2.0 * s, 5.0 + 1.2 * s,
        (thigh, -2.0 * thigh, 0.0), (thigh, -2.0 * thigh, 0.0),
        (-28.0 - 3.0 * s, -45.0 + 2.5 * s), (-28.0 - 3.0 * s, -45.0 + 2.5 * s)))
carry_keyframes = [
    {"frame": f, "time": r6(f / FPS), "parts": jump_pose(*k)} for f, k in zip(CARRY_KF_FRAMES, CARRY_KEYS)
]

# ---- carry_run clip: 20-frame loop @ 24 fps (11 uniform keys every 2 frames; f20 == f0)
# same run legs/hips/bob/lean/head as "animation", arms held in the bent carry pose
# (hands ~0.58 m high at +0.29 m forward, slight heft) around an imagined 0.5 m cube.
carry_run_keyframes = [
    {"frame": f, "time": r6(f / FPS),
     "parts": pose_at(0.0 if f == FRAMES else f / float(FRAMES), carry=True)} for f in KF_FRAMES
]

# ---- stairs clips: 16-frame loops @ 24 fps (9 uniform keys every 2 frames; f16 == f0)
# stairs_up: alternating high-knee step-up onto an imagined next step (lead thigh ~-72,
# knee ~98 -> lifted foot ~0.13 m; stance leg near vertical grounded; torso leans forward
# 15..18 deg, head 5..7; bent counter-swing arms, elbows -56..-64). stairs_down:
# controlled step-down (lead leg extends forward/down, knee ~10..14, toes up, reach foot
# hovers 0.03..0.05 m; torso slight back lean -7..-9 deg, head -2..-1; arms bent/braced
# back, upper +10..+26, elbows -42..-50). Second half mirrors L/R; closing key == frame 0.
STAIRS_FRAMES = 16
STAIRS_KF_FRAMES = list(range(0, STAIRS_FRAMES + 1, 2))  # 9 uniform keys
STAIRS_UP_HALF = [  # (lift, lean, head_rx, legL, legR, armL, armR), frames 0,2,4,6
    (0.0, 15.0, 5.0, (-72.0, 98.0,  8.0), ( -6.0, 16.0,  0.0), ( 22.0, -56.0), (-34.0, -64.0)),  # 0 L knee high
    (0.0, 18.0, 7.0, (-56.0, 64.0, -8.0), ( -8.0, 20.0,  0.0), ( 12.0, -56.0), (-28.0, -62.0)),  # 2 L reach fwd/down
    (0.0, 17.0, 6.0, (-24.0, 34.0,  0.0), (-30.0, 54.0,  8.0), ( -2.0, -58.0), (-12.0, -60.0)),  # 4 L loads, R heel lifts
    (0.0, 16.0, 6.0, (-10.0, 24.0,  0.0), (-56.0, 84.0, 12.0), (-18.0, -60.0), (  2.0, -58.0)),  # 6 R lifting behind
]
STAIRS_DOWN_HALF = [
    (0.0, -8.0, -2.0, (-46.0, 10.0, -14.0), (-28.0, 62.0,  0.0), ( 26.0, -50.0), ( 12.0, -44.0)),  # 0 L reaches down-fwd
    (0.0, -7.0, -1.0, (-32.0, 10.0,  -2.0), (-32.0, 66.0,  0.0), ( 20.0, -46.0), (  8.0, -42.0)),  # 2 L contacts lower
    (0.0, -9.0, -2.0, (-24.0, 46.0,   0.0), (-40.0, 48.0, 10.0), ( 10.0, -42.0), ( 22.0, -48.0)),  # 4 weight on L, R heel lifts
    (0.0, -8.0, -1.0, (-22.0, 42.0,   0.0), (-44.0, 12.0, -12.0), ( 16.0, -46.0), ( 16.0, -44.0)),  # 6 R reaches down-fwd
]

def _mirror_pose(k):
    lift, lean, head, leg_l, leg_r, arm_l, arm_r = k
    return (lift, lean, head, leg_r, leg_l, arm_r, arm_l)

STAIRS_UP_KEYS = STAIRS_UP_HALF + [_mirror_pose(k) for k in STAIRS_UP_HALF] + [STAIRS_UP_HALF[0]]
STAIRS_DOWN_KEYS = STAIRS_DOWN_HALF + [_mirror_pose(k) for k in STAIRS_DOWN_HALF] + [STAIRS_DOWN_HALF[0]]
stairs_up_keyframes = [
    {"frame": f, "time": r6(f / FPS), "parts": jump_pose(*k)}
    for f, k in zip(STAIRS_KF_FRAMES, STAIRS_UP_KEYS)
]
stairs_down_keyframes = [
    {"frame": f, "time": r6(f / FPS), "parts": jump_pose(*k)}
    for f, k in zip(STAIRS_KF_FRAMES, STAIRS_DOWN_KEYS)
]

sim_json = {
    "schema": "sim-asset-v1", "name": "runner_v2", "kind": "character",
    "units": "meters", "axes": {"up": "+Y", "forward": "+Z", "right": "-X"},
    "pivot": [0.0,0.0,0.0], "pivot_description": "feet center on ground y=0; height 1.0; faces +Z",
    "bounds": bounds,
    "materials": MATERIALS,
    "parts": parts_json,
    "animation": {"name": "run", "fps": FPS, "frames": FRAMES, "loop": True,
                  "duration_seconds": r6(FRAMES / FPS), "keyframes": keyframes},
    "idle": {"name": "idle", "parts": pose_at(0.0, idle=True)},
    "jump": {"name": "jump", "fps": FPS, "frames": JUMP_FRAMES, "loop": False,
             "duration_seconds": r6(JUMP_FRAMES / FPS), "keyframes": jump_keyframes},
    "carry_run": {"name": "carry_run", "fps": FPS, "frames": FRAMES, "loop": True,
                  "duration_seconds": r6(FRAMES / FPS), "keyframes": carry_run_keyframes},
    "grab": {"name": "grab", "fps": FPS, "frames": GRAB_FRAMES, "loop": False,
             "duration_seconds": r6(GRAB_FRAMES / FPS), "keyframes": grab_keyframes},
    "carry": {"name": "carry", "fps": FPS, "frames": CARRY_FRAMES, "loop": True,
              "duration_seconds": r6(CARRY_FRAMES / FPS), "keyframes": carry_keyframes},
    "stairs_up": {"name": "stairs_up", "fps": FPS, "frames": STAIRS_FRAMES, "loop": True,
                  "duration_seconds": r6(STAIRS_FRAMES / FPS), "keyframes": stairs_up_keyframes},
    "stairs_down": {"name": "stairs_down", "fps": FPS, "frames": STAIRS_FRAMES, "loop": True,
                    "duration_seconds": r6(STAIRS_FRAMES / FPS), "keyframes": stairs_down_keyframes},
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

def make_part_object(part, mats, coll, x_off=0.0, y_off=0.0, pose=None):
    me = bpy.data.meshes.new("mesh_" + part["name"])
    verts = [e2b(v) for v in part["vertices"]]
    idx = part["indices"]
    faces = [(idx[i], idx[i+1], idx[i+2]) for i in range(0, len(idx), 3)]
    me.from_pydata(verts, [], faces)
    me.update()
    ob = bpy.data.objects.new(part["name"], me)
    coll.objects.link(ob)
    me.materials.append(mats[part["material"]])
    pv = part["pivot"]
    tr = [0.0, 0.0, 0.0]; rot = [0.0, 0.0, 0.0]
    if pose and part["name"] in pose:
        tr = pose[part["name"]]["translation"]
        rot = pose[part["name"]]["rotation_euler_deg"]
    ob.location = e2b([pv[0] + tr[0] + x_off, pv[1] + tr[1] + y_off, pv[2] + tr[2]])
    ob.rotation_mode = "XYZ"
    ob.rotation_euler = (math.radians(rot[0]), 0.0, 0.0)
    return ob

def add_wire_box(coll, mat, x_off, y_engine, z_engine, size=0.5, thick=0.016):
    """Preview-only wireframe cube (imagined carried box) at engine coords."""
    h = size * 0.5
    cx, cy, cz = x_off, -z_engine, y_engine  # e2b: (x, -z, y)
    v = [(cx-h,cy-h,cz-h),(cx+h,cy-h,cz-h),(cx+h,cy+h,cz-h),(cx-h,cy+h,cz-h),
         (cx-h,cy-h,cz+h),(cx+h,cy-h,cz+h),(cx+h,cy+h,cz+h),(cx-h,cy+h,cz+h)]
    faces = [(0,3,2,1),(4,5,6,7),(0,1,5,4),(1,2,6,5),(2,3,7,6),(3,0,4,7)]
    me = bpy.data.meshes.new("preview_box_mesh")
    me.from_pydata(v, [], faces)
    me.update()
    ob = bpy.data.objects.new("preview_box", me)
    coll.objects.link(ob)
    me.materials.append(mat)
    mod = ob.modifiers.new("wire", "WIREFRAME")
    mod.thickness = thick
    mod.use_replace = True
    return ob

def hand_tip(parts, side):
    tr = parts["lower_arm_" + side]["translation"]
    rot = parts["lower_arm_" + side]["rotation_euler_deg"][0]
    pv = PIV["lower_arm_" + side]
    return vadd(vadd(pv, tr), rx_rot([0.0, -0.18, 0.0], rot))

def _preview_scene():
    scene = bpy.context.scene
    for ob in scene.objects:
        ob.hide_render = True
    mats = {name: bpy.data.materials[name] for name in MATERIALS}
    box_mat = bpy.data.materials.get("preview_box_mat")
    if box_mat is None:
        box_mat = bpy.data.materials.new("preview_box_mat")
        box_mat.diffuse_color = (1.0, 0.76, 0.20, 1.0)
    coll = bpy.data.collections.new("preview")
    scene.collection.children.link(coll)
    return scene, mats, coll, box_mat

def _place_cell(mats, coll, box_mat, x_off, y_off, pose, show_box):
    for part in parts_json:
        make_part_object(part, mats, coll, x_off=x_off, y_off=y_off, pose=pose)
    if show_box:
        hand = hand_tip(pose, "L")
        add_wire_box(coll, box_mat, x_off, y_off + hand[1] + 0.08, hand[2] + 0.25)

def _render_cam(scene, path, ortho, res_x, res_y, cam_z, back=False):
    cam_data = bpy.data.cameras.new("preview_cam")
    cam_data.type = "ORTHO"; cam_data.ortho_scale = ortho
    cam = bpy.data.objects.new("preview_cam", cam_data)
    scene.collection.objects.link(cam)
    cam.location = (0.0, 4.8 if back else -4.8, cam_z)
    cam.rotation_euler = (math.radians(90.0), 0.0, math.radians(180.0) if back else 0.0)
    scene.camera = cam
    world = bpy.data.worlds.new("preview_world")
    world.color = (0.09, 0.075, 0.06)
    scene.world = world
    try:
        scene.render.engine = "BLENDER_WORKBENCH"
    except Exception:
        pass
    try:
        sh = scene.display.shading
        sh.light = "STUDIO"; sh.color_type = "MATERIAL"
        sh.show_shadows = True; sh.show_cavity = True
    except Exception:
        pass
    scene.render.resolution_x = res_x
    scene.render.resolution_y = res_y
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("preview:", path)

def render_preview(path, back=False):
    # 4-row contact sheet, 11 columns: run (11 keys, frames 0..20), carry_run
    # (11 keys, bent carry arms over the same run cycle, wire 0.5 m cube), grab
    # (9 keys, 0..8) and carry (7 keys, 0..12 every 2; wire cube marks the box).
    scene, mats, coll, box_mat = _preview_scene()
    cols = max(len(keyframes), len(carry_run_keyframes))
    col_x = [-3.6 + 0.72 * i for i in range(cols)]
    rows = ((0.0, keyframes, False), (1.32, carry_run_keyframes, True),
            (2.64, grab_keyframes, False), (3.96, carry_keyframes, True))
    for row_y, kfs, show_box in rows:
        first_col = (cols - len(kfs)) // 2
        for k, kf in enumerate(kfs):
            _place_cell(mats, coll, box_mat, col_x[first_col + k], row_y, kf["parts"], show_box)
    _render_cam(scene, path, 8.6, 1800, 1300, 2.43, back)

def render_jump_preview(path, back=False):
    # jump strip: 17 keys every frame (frames 0..16) across 17 columns, one row.
    scene, mats, coll, box_mat = _preview_scene()
    for k, kf in enumerate(jump_keyframes):
        _place_cell(mats, coll, box_mat, -5.76 + 0.72 * k, 0.0, kf["parts"], False)
    _render_cam(scene, path, 12.6, 2520, 420, 0.70, back)

def render_stairs_preview(path, kfs, back=False):
    # 9 keys (frames 0,2,..,16; frame 16 == frame 0) across 9 columns, one row, front view.
    scene, mats, coll, box_mat = _preview_scene()
    for k, kf in enumerate(kfs):
        _place_cell(mats, coll, box_mat, -2.88 + 0.72 * k, 0.0, kf["parts"], False)
    _render_cam(scene, path, 7.2, 1440, 460, 0.72, back)

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--preview", default=None)
    ap.add_argument("--preview-back", dest="preview_back", default=None)
    ap.add_argument("--jump-preview", dest="jump_preview", default=None)
    ap.add_argument("--stairs-preview", dest="stairs_preview", default=None)
    ap.add_argument("--stairs-preview-down", dest="stairs_preview_down", default=None)
    argv = sys.argv[sys.argv.index("--")+1:] if "--" in sys.argv else []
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
        make_part_object(part, mats, coll, pose=sim_json["idle"]["parts"])
    bpy.ops.export_scene.gltf(filepath=glb_path, export_format="GLB", export_apply=True)
    bpy.ops.wm.save_as_mainfile(filepath=blend_path)
    if args.preview:
        render_preview(args.preview)
    if args.preview_back:
        render_preview(args.preview_back, back=True)
    if args.jump_preview:
        render_jump_preview(args.jump_preview)
    if args.stairs_preview:
        render_stairs_preview(args.stairs_preview, stairs_up_keyframes)
    if args.stairs_preview_down:
        render_stairs_preview(args.stairs_preview_down, stairs_down_keyframes)
    tris = sum(p["triangles"] for p in parts_json)
    print("runner_v2: parts=%d tris=%d verts=%d run_keyframes=%d run_frames=%d carry_run_keyframes=%d jump_keyframes=%d jump_frames=%d grab_keyframes=%d grab_frames=%d carry_keyframes=%d carry_frames=%d stairs_up_keyframes=%d stairs_down_keyframes=%d stairs_frames=%d bounds_size=%s" % (
        len(parts_json), tris, sum(p["vertex_count"] for p in parts_json),
        len(keyframes), FRAMES, len(carry_run_keyframes), len(jump_keyframes), JUMP_FRAMES,
        len(grab_keyframes), GRAB_FRAMES, len(carry_keyframes), CARRY_FRAMES,
        len(stairs_up_keyframes), len(stairs_down_keyframes), STAIRS_FRAMES, bounds["size"]))
    print("wrote:", json_path, glb_path, blend_path)

if __name__ == "__main__":
    main()
