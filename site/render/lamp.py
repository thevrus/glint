"""Litra Beam LX light bar head, studio product shot, rendered off and on.

Run:      blender -b -P render/lamp.py -- --out src/assets/hero --res 2400 --samples 256
Final:    --res 5120 --samples 1024 (the noise threshold tightens with the
          sample count, so the extra samples are really taken)
Preview:  blender -b -P render/lamp.py -- --out /tmp/lamp --res 1200 --samples 64
Close-up: add --closeup (writes closeup-*.png instead of the hero pair)
Orbit:    --yaw DEG --pitch DEG move the camera around the bar's centre and
          write lamp-{state}_y{yaw:+d}_p{pitch:+d}.png; --grid renders the
          whole parallax set (yaw -8..8, pitch -4..4) in one process.

Writes <out>/lamp-off.png and <out>/lamp-on.png (same camera, same frame) so the
page can fade one into the other. Units are metres. The head is built from
lofted rounded-rectangle sections along its depth: a pill-fronted diffuser, the
graphite body, the back light pipe and the rear cover.
"""

import argparse
import math
import os
import sys

import bmesh
import bpy
import numpy as np
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Matrix, Vector

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
ap = argparse.ArgumentParser()
ap.add_argument("--out", default="/tmp/lamp")
ap.add_argument("--res", type=int, default=960)        # width; height is half
ap.add_argument("--samples", type=int, default=96)
ap.add_argument("--only", choices=["off", "on"], default=None)
ap.add_argument("--closeup", action="store_true")
ap.add_argument("--yaw", type=float, default=0.0)
ap.add_argument("--pitch", type=float, default=0.0)
ap.add_argument("--grid", action="store_true")
ap.add_argument("--no-room", action="store_true", help="old studio look: no wall, pure black background")
ap.add_argument("--mask", action="store_true", help="write lamp-mask.png (alpha = the lamp's silhouette) for the hero view")
ap.add_argument("--depth", action="store_true", help="write lamp-depth.png (near = white) for the hero view")
ap.add_argument("--step", type=int, default=2, help="grid spacing in degrees")
ap.add_argument("--yaw-range", type=int, default=8, help="grid reaches +/- this yaw")
ap.add_argument("--back-power", type=float, default=16.0, help="RGB back band emission")
ap.add_argument("--pitch-range", type=int, default=4, help="grid reaches +/- this pitch")
args = ap.parse_args(argv)
os.makedirs(args.out, exist_ok=True)

# Views every --step degrees over yaw +-8 and pitch +-4. 2 degrees keeps the
# page's crossfade between neighbouring views free of visible doubling.
GRID_YAW = list(range(-args.yaw_range, args.yaw_range + 1, args.step))
GRID_PITCH = list(range(-args.pitch_range, args.pitch_range + 1, args.step))

# ---------------------------------------------------------------- scene reset
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
mm = 0.001
rad = math.radians

L, H, D = 404 * mm, 41 * mm, 56 * mm        # length (x), height (z), depth (y)
A, C = L / 2, H / 2
Y0, Y1 = -D / 2, D / 2                      # front faces -y (towards camera)
RHO = 19.5 * mm                              # corner radius seen from the front

# Diffuser: gently crowned face rolling into the top, bottom and ends.
F_RY, F_RX, F_RZ, F_RHO = 10 * mm, 13 * mm, 20.3 * mm, 0.15 * mm
F_EXP = 3.2                                 # section: slight crown, medium roll
F_EXP_X = 2.4                               # plan: the roll round the ends
DIFF_DEPTH = 19 * mm                        # diffuser depth behind its crowned face
SEAM = 0.15 * mm
CH = 0.5 * mm                               # chamfer either side of the seam
# Rear: rounded back edges; the light pipe is a slice through that rounding.
B_RY, B_RX, B_RZ, B_RHO = 18 * mm, 23 * mm, 18 * mm, 13 * mm
# The band sits where the rounding turns up towards the camera, so it reads
# from the front; the cover behind it is the dark rear cap.
BAND_T0, BAND_T1 = 9.5 * mm, 16.0 * mm      # distance from the back plane
TOP_Y0, TOP_Y1 = Y0 + DIFF_DEPTH + SEAM + 0.7 * mm, Y1 - B_RY     # flat top strip
TOP_YC = (TOP_Y0 + TOP_Y1) / 2


# ---------------------------------------------------------------- mesh tools
def rrect(a, c, rho, n=24, spans=True):
    """Rounded rectangle outline, CCW, constant vertex count."""
    rho = max(min(rho, a - 1e-6, c - 1e-6), 1e-6)
    corners = []
    for cx, cy, a0 in ((a - rho, c - rho, 0), (-(a - rho), c - rho, 90),
                       (-(a - rho), -(c - rho), 180), (a - rho, -(c - rho), 270)):
        corners.append([(cx + rho * math.cos(rad(a0 + 90 * i / n)),
                         cy + rho * math.sin(rad(a0 + 90 * i / n))) for i in range(n + 1)])
    pts = []
    for k in range(4):
        pts += corners[k]
        if spans:
            p, q = corners[k][-1], corners[(k + 1) % 4][0]
            for f in (0.03, 0.5, 0.97):
                pts.append((p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f))
    return pts


def new_object(name, bm, sharp=35):
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    finish_mesh(me, sharp)
    ob = bpy.data.objects.new(name, me)
    scene.collection.objects.link(ob)
    return ob


def finish_mesh(me, sharp=35):
    me.polygons.foreach_set("use_smooth", [True] * len(me.polygons))
    me.set_sharp_from_angle(angle=rad(sharp))
    me.update()


def weighted(ob):
    m = ob.modifiers.new("wn", "WEIGHTED_NORMAL")
    m.keep_sharp = True
    m.weight = 100


def loft(name, slices, frame, n=24, spans=True, edge_rings=()):
    """slices: (w, a, c, rho) sections along the loft axis, capped both ends."""
    bm = bmesh.new()
    rings = []
    for w, a, c, rho in slices:
        rings.append([bm.verts.new(frame(u, v, w)) for u, v in rrect(a, c, rho, n, spans)])
    cnt = len(rings[0])
    edge_rings = [k % (len(rings) - 1) for k in edge_rings]
    for k, (r0, r1) in enumerate(zip(rings, rings[1:])):
        for i in range(cnt):
            j = (i + 1) % cnt
            f = bm.faces.new((r0[i], r0[j], r1[j], r1[i]))
            f.material_index = 1 if k in edge_rings else 0     # slot 1: worn edge
    bm.faces.new(rings[0])
    bm.faces.new(rings[-1])
    ob = new_object(name, bm)
    weighted(ob)
    return ob


def bar_frame(u, v, w):                     # section in xz, lofted along y
    return (u, w, v)


def front_slices(steps=56):
    """Front wrap: a circular roll in plan (the ends), a superellipse in section
    (top and bottom), both leaving the narrow front strip tangentially."""
    out = []
    for k in range(steps + 1):
        psi = rad(90 * k / steps)
        tau = math.cos(psi)
        sx = 1 - (1 - tau ** F_EXP_X) ** (1 / F_EXP_X)
        sz = 1 - (1 - tau ** F_EXP) ** (1 / F_EXP)
        out.append((Y0 + F_RY * (1 - tau), A - F_RX * sx, C - F_RZ * sz,
                    F_RHO + (RHO - F_RHO) * (1 - sz)))
    return out


def back_slices(t_from, t_to, steps):
    """Sections through the rear rounding between two distances from the back."""
    p0 = math.acos(max(-1, min(1, 1 - t_from / B_RY)))
    p1 = math.acos(max(-1, min(1, 1 - t_to / B_RY)))
    out = []
    for k in range(steps + 1):
        psi = p0 + (p1 - p0) * k / steps
        s = 1 - math.sin(psi)
        out.append((Y1 - B_RY * (1 - math.cos(psi)), A - B_RX * s, C - B_RZ * s,
                    B_RHO + (RHO - B_RHO) * math.sin(psi)))
    return out


def inset(sl, d, dy=0.0):
    y, a, c, rho = sl
    return (y + dy, a - d, c - d, max(rho - d, 0.5 * mm))


# ---------------------------------------------------------------- bar parts
# Diffuser: flat face, elliptical wrap, short straight, chamfer into the seam.
fs = front_slices()
full = (Y0 + DIFF_DEPTH - CH, A, C, RHO)
diffuser = loft("diffuser", fs + [full, inset(full, CH, CH)], bar_frame)
BCH = 0.7 * mm                              # wider on the body: it catches the glow

# Body: chamfer out of the seam, flat top, into the rear rounding up to the band.
b0 = (Y0 + DIFF_DEPTH + SEAM, A, C, RHO)
g = 0.12 * mm
body = loft("body", [inset(b0, BCH), (b0[0] + BCH, A, C, RHO)]
            + back_slices(B_RY, BAND_T1 + g, 12), bar_frame, edge_rings=(0, -1))

# The pipe stands 0.4 mm proud so its glow grazes the housing next to it.
PROUD = 0.5 * mm
bs = back_slices(BAND_T1, BAND_T0, 10)
band = loft("band", [bs[0]] + [inset(sl, -PROUD * math.sin(math.pi * (0.12 + 0.76 * i / 10)) ** 0.5)
                               for i, sl in enumerate(bs)] + [bs[-1]], bar_frame)
cover = loft("cover", back_slices(BAND_T0 - g, 0.0, 28), bar_frame, edge_rings=(0,))

# 1/4" mount holes: a cut through the flat end faces, then a threaded insert.
HOLE_R, HOLE_DEPTH = 4.0 * mm, 9 * mm
hole_y = TOP_YC - 1 * mm
# The ends are a full round, so each hole gets a shallow flat spot-face.
SPOT_R = 5.6 * mm
SPOT = RHO - math.sqrt(RHO ** 2 - SPOT_R ** 2) + 0.15 * mm
cutters = []
for sx in (-1, 1):
    bpy.ops.mesh.primitive_cylinder_add(vertices=96, radius=SPOT_R, depth=10 * mm,
                                        rotation=(0, math.pi / 2, 0),
                                        location=(sx * (A - SPOT + 5 * mm), hole_y, 0))
    cu = bpy.context.active_object
    cutters.append(cu)
    m = body.modifiers.new("spot", "BOOLEAN")
    m.operation = "DIFFERENCE"
    m.solver = "EXACT"
    m.object = cu
    bpy.ops.mesh.primitive_cylinder_add(vertices=64, radius=HOLE_R, depth=2 * HOLE_DEPTH,
                                        rotation=(0, math.pi / 2, 0),
                                        location=(sx * A, hole_y, 0))
    cu = bpy.context.active_object
    cutters.append(cu)
    m = body.modifiers.new("hole", "BOOLEAN")
    m.operation = "DIFFERENCE"
    m.solver = "EXACT"
    m.object = cu
body.modifiers.remove(body.modifiers["wn"])
bpy.context.view_layer.update()
cut_mesh = bpy.data.meshes.new_from_object(body.evaluated_get(bpy.context.evaluated_depsgraph_get()))
for m in list(body.modifiers):
    body.modifiers.remove(m)
old = body.data
body.data = cut_mesh
body.data.materials.clear()
bpy.data.meshes.remove(old)
finish_mesh(body.data, 35)
weighted(body)
for cu in cutters:
    bpy.data.objects.remove(cu)


def revolve_x(name, profile, x0, sx, y, z, seg=64):
    """Revolve (depth, radius) profile around an axis parallel to x."""
    bm = bmesh.new()
    rings = []
    for d, r in profile:
        rings.append([bm.verts.new((x0 - sx * d, y + r * math.cos(2 * math.pi * i / seg),
                                    z + r * math.sin(2 * math.pi * i / seg))) for i in range(seg)])
    for r0, r1 in zip(rings, rings[1:]):
        for i in range(seg):
            j = (i + 1) % seg
            bm.faces.new((r0[i], r0[j], r1[j], r1[i]))
    return new_object(name, bm, 40)


inserts, hole_floors = [], []
for sx in (-1, 1):
    r_o, r_i = HOLE_R - 0.03 * mm, 3.05 * mm
    prof = [(0.5 * mm, r_o), (0.35 * mm, r_o), (0.35 * mm, r_i + 0.3 * mm), (0.65 * mm, r_i)]
    # thread: saw-tooth ridges down the bore
    d = 0.65 * mm
    while d < 7 * mm:
        prof += [(d + 0.32 * mm, r_i - 0.38 * mm), (d + 0.64 * mm, r_i)]
        d += 0.64 * mm
    prof += [(d, 0.001 * mm)]
    inserts.append(revolve_x(f"insert{sx}", prof, sx * (A - SPOT), sx, hole_y, 0))


# ---------------------------------------------------------------- top controls
def top_frame(cx, cy, z0):
    return lambda u, v, w: (cx + u, cy + v, z0 + w)


def button(name, cx, cy, a, c, rho, rise, soft=2.5 * mm, spans=True, n=16):
    """Raised control whose whole rim is one soft roll, `soft` wide, `rise` high."""
    n = max(n, 12)
    soft = min(soft, rho - 0.15 * mm)
    sl = [(-0.3 * mm, a, c, rho)]
    for k in range(13):
        psi = rad(90 * k / 12)
        d = soft * (1 - math.cos(psi))
        sl.append((rise * math.sin(psi), a - d, c - d, rho - d))
    return loft(name, sl, top_frame(cx, cy, C), n=n, spans=spans)


def decal(name, quads, z):
    bm = bmesh.new()
    for q in quads:
        bm.faces.new([bm.verts.new((x, y, z)) for x, y in q])
    return new_object(name, bm)


def arc_quads(cx, cy, r, w, a0, a1, seg=48):
    out = []
    for i in range(seg):
        t0, t1 = rad(a0 + (a1 - a0) * i / seg), rad(a0 + (a1 - a0) * (i + 1) / seg)
        out.append([(cx + (r - w) * math.cos(t0), cy + (r - w) * math.sin(t0)),
                    (cx + r * math.cos(t0), cy + r * math.sin(t0)),
                    (cx + r * math.cos(t1), cy + r * math.sin(t1)),
                    (cx + (r - w) * math.cos(t1), cy + (r - w) * math.sin(t1))])
    return out


def rect_quad(x0, y0, x1, y1):
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]


def line_quad(x0, y0, x1, y1, w):
    dx, dy = x1 - x0, y1 - y0
    ln = math.hypot(dx, dy)
    nx, ny = -dy / ln * w / 2, dx / ln * w / 2
    return [(x0 - nx, y0 - ny), (x1 - nx, y1 - ny), (x1 + nx, y1 + ny), (x0 + nx, y0 + ny)]


BTN_RISE = 0.6 * mm
PX, SLX, R1X, R2X = 38 * mm, 61.5 * mm, 88 * mm, 121.5 * mm
# (name, x, half length, half width, rise, roll width); every one a full pill.
CONTROLS = [("power", PX, 8.2, 8.2, BTN_RISE, 3.0), ("slider", SLX, 4.2, 2.3, 0.9 * mm, 1.5),
            ("rocker1", R1X, 15.2, 8.2, BTN_RISE, 2.6), ("rocker2", R2X, 15.2, 8.2, BTN_RISE, 2.6)]
buttons, icons, grooves = [], [], []
for nm, bx, ba, bc, rise, soft in CONTROLS:
    rnd = ba == bc
    buttons.append(button(nm, bx, TOP_YC, ba * mm, bc * mm, (bc - 0.01) * mm, rise, soft * mm,
                          spans=not rnd, n=24))
    # the recess each control sits in: a dark gap all round it
    grooves.append(button(nm + "_groove", bx, TOP_YC, (ba + 0.65) * mm, (bc + 0.65) * mm,
                          (bc + 0.64) * mm, 0.03 * mm, 0.02 * mm, spans=not rnd, n=24))
dots = [button(f"dot{i}", x * mm, TOP_YC, 0.9 * mm, 0.9 * mm, 0.89 * mm, 0.12 * mm,
               0.5 * mm, spans=False, n=12) for i, x in enumerate((158, 164))]

zi = C + BTN_RISE + 0.015 * mm
q = arc_quads(PX, TOP_YC, 2.7 * mm, 0.45 * mm, 120, 420)                    # power
q.append(rect_quad(PX - 0.22 * mm, TOP_YC + 0.3 * mm, PX + 0.22 * mm, TOP_YC + 3.1 * mm))
for cx, r in ((R1X - 7.5 * mm, 1.3 * mm), (R1X + 7.5 * mm, 2.1 * mm)):      # brightness
    q += arc_quads(cx, TOP_YC, r, 0.4 * mm, 0, 360, 32)
    for k in range(8):
        t = rad(45 * k)
        q.append(line_quad(cx + (r + 0.6 * mm) * math.cos(t), TOP_YC + (r + 0.6 * mm) * math.sin(t),
                           cx + (r + 1.5 * mm) * math.cos(t), TOP_YC + (r + 1.5 * mm) * math.sin(t),
                           0.4 * mm))
for cx, r in ((R2X - 7.5 * mm, 1.5 * mm), (R2X + 7.5 * mm, 1.5 * mm)):      # temperature
    q += arc_quads(cx, TOP_YC, r, 0.4 * mm, 0, 360, 32)
    q += arc_quads(cx, TOP_YC, r + 1.6 * mm, 0.4 * mm, 20, 160, 16)
icons.append(decal("icons", q, zi))
# marker line beside the slider, printed on the body
icons.append(decal("slider_mark", [rect_quad(53.4 * mm, TOP_YC - 3 * mm, 54.0 * mm, TOP_YC + 3 * mm)],
                   C + 0.015 * mm))

# "G" mark near the left end, reading from the front.
GX, GY, GR, GW = -134 * mm, TOP_YC - 0.5 * mm, 6.4 * mm, 2.3 * mm
gq = arc_quads(GX, GY, GR, GW, 48, 268, 56)
gq.append(rect_quad(GX + 0.4 * mm, GY - GW / 2, GX + GR, GY + GW / 2))
gq.append(rect_quad(GX + GR - GW, GY - GR * 0.78, GX + GR, GY - GW / 2))
logo = decal("logo", gq, C + 0.015 * mm)

# ---------------------------------------------------------------- materials


def principled(name):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = nt.nodes.get("Principled BSDF")
    if bsdf is None:
        bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
        out = nt.nodes.get("Material Output") or nt.nodes.new("ShaderNodeOutputMaterial")
        nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])
    return mat, nt, bsdf


def math_node(nt, op, a=None, b=None):
    n = nt.nodes.new("ShaderNodeMath")
    n.operation = op
    for i, v in enumerate((a, b)):
        if v is None:
            continue
        if isinstance(v, (int, float)):
            n.inputs[i].default_value = v
        else:
            nt.links.new(v, n.inputs[i])
    return n.outputs[0]


def graphite(name, base, rough, bump_strength=0.5, brush=None, wear=0.0, micro=1.0):
    """Bead-blast graphite with handling marks: grain bump plus a roughness map
    (slow drift, a few smudges, faint scratches along the length).

    On top of that sits the finish a macro lens resolves on the real part: a
    0.4 mm anodised grain in roughness, tone and bump, and, when `brush` names
    an object axis ("x" or "z"), a faint brushed lay along it. `wear` adds the
    soft polish of a surface that gets touched (button caps); `micro` scales
    the grain (the handled-smooth edges carry less of it)."""
    mat, nt, bsdf = principled(name)
    bsdf.inputs["Base Color"].default_value = (*base, 1)
    tc = nt.nodes.new("ShaderNodeTexCoord")

    def noise(scale, detail=2.0, stretch=(1, 1, 1), distortion=0.0):
        mp = nt.nodes.new("ShaderNodeMapping")
        mp.inputs["Scale"].default_value = stretch
        nt.links.new(tc.outputs["Object"], mp.inputs["Vector"])
        n = nt.nodes.new("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value = scale
        n.inputs["Detail"].default_value = detail
        n.inputs["Distortion"].default_value = distortion
        nt.links.new(mp.outputs["Vector"], n.inputs["Vector"])
        return n.outputs["Fac"]

    def window(sock, lo, hi):
        m = nt.nodes.new("ShaderNodeMapRange")
        m.interpolation_type = "SMOOTHSTEP"
        m.inputs["From Min"].default_value = lo
        m.inputs["From Max"].default_value = hi
        nt.links.new(sock, m.inputs["Value"])
        return m.outputs["Result"]

    def centred(sock, amount):
        return math_node(nt, "MULTIPLY", math_node(nt, "SUBTRACT", sock, 0.5), amount)

    # Anodised grain, about 0.4 mm: three to four pixels of the 5120 px frame.
    grain = noise(MICRO_SCALE, 1.0)
    height = math_node(nt, "ADD", noise(1400.0), math_node(nt, "MULTIPLY", grain, MICRO_BUMP * micro))
    micro_r = centred(grain, MICRO_ROUGH * micro)
    if brush:
        # Brushed lay: hairlines a third of a millimetre wide, centimetres long.
        stretch = [2600.0, 2600.0, 2600.0]
        stretch["xyz".index(brush)] = 45.0
        lay = noise(1.0, 2.0, tuple(stretch))
        height = math_node(nt, "ADD", height, math_node(nt, "MULTIPLY", lay, BRUSH_BUMP))
        micro_r = math_node(nt, "ADD", micro_r, centred(lay, BRUSH_ROUGH))
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = bump_strength
    bump.inputs["Distance"].default_value = 0.00006
    nt.links.new(height, bump.inputs["Height"])
    nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
    # The grain shifts the tone a few percent too, as the dye in the pores does.
    tone = nt.nodes.new("ShaderNodeMix")
    tone.data_type = "RGBA"
    tone.blend_type = "MULTIPLY"
    tone.inputs["Factor"].default_value = 1.0
    tone.inputs["A"].default_value = (*base, 1)
    gain = math_node(nt, "ADD", centred(grain, MICRO_TONE * micro), 1.0)
    grey = nt.nodes.new("ShaderNodeCombineColor")
    for ch in ("Red", "Green", "Blue"):
        nt.links.new(gain, grey.inputs[ch])
    nt.links.new(grey.outputs[0], tone.inputs["B"])
    nt.links.new(tone.outputs["Result"], bsdf.inputs["Base Color"])

    drift = math_node(nt, "MULTIPLY", math_node(nt, "SUBTRACT", noise(35.0, 3.0), 0.5), 0.10)
    smudge = math_node(nt, "MULTIPLY", window(noise(14.0, 4.0, distortion=1.2), 0.56, 0.74), -0.085)
    scratch = math_node(nt, "MULTIPLY", window(noise(1.0, 1.0, (18, 2600, 2600)), 0.66, 0.78), -0.07)
    r = math_node(nt, "ADD", math_node(nt, "ADD", math_node(nt, "ADD", drift, rough), smudge), scratch)
    r = math_node(nt, "ADD", r, micro_r)
    if wear:
        # Touched surfaces: soft patches a few millimetres across, a little glossier.
        r = math_node(nt, "ADD", r, math_node(nt, "MULTIPLY", window(noise(160.0, 2.0, distortion=0.6), 0.35, 0.75), -wear))
    nt.links.new(r, bsdf.inputs["Roughness"])
    return mat


# Surface finish, all of it below what reads at page size: it shows up close.
MICRO_SCALE = 2400.0      # noise cells per metre: 0.4 mm grain
MICRO_ROUGH = 0.16        # roughness swing of the grain, peak to peak
MICRO_TONE = 0.35         # base colour swing of the grain, peak to peak
MICRO_BUMP = 2.0          # grain height relative to the bead-blast bump
BRUSH_ROUGH = 0.12        # roughness swing of the brushed lay
BRUSH_BUMP = 1.0


# Housing: matte, bead-blast graphite.
body_mat = graphite("graphite", (0.024, 0.024, 0.026), 0.55, brush="x")
# Chamfers and part edges: handled smooth, a shade lighter, so they catch light.
edge_mat = graphite("graphite_edge", (0.060, 0.060, 0.064), 0.30, 0.1, micro=0.4)
for ob in (body, cover):
    ob.data.materials.append(body_mat)
    ob.data.materials.append(edge_mat)
# The body's chamfer into the diffuser seam is lighter still: it is what the
# front light spills onto.
seam_mat = graphite("graphite_seam", (0.15, 0.15, 0.155), 0.32, 0.1, micro=0.4)
body.data.materials.append(seam_mat)
front_y = Y0 + DIFF_DEPTH + SEAM + BCH + 1e-5
for poly in body.data.polygons:
    if poly.material_index == 1 and poly.center.y < front_y:
        poly.material_index = 2
# Buttons: same colour, a touch smoother so they read against the top.
btn_mat = graphite("button", (0.030, 0.030, 0.033), 0.44, 0.15, wear=0.05)
for ob in buttons:
    ob.data.materials.append(btn_mat)
groove_mat, _gnt, _gb = principled("groove")
_gb.inputs["Base Color"].default_value = (0.004, 0.004, 0.004, 1)
_gb.inputs["Roughness"].default_value = 0.8
for ob in grooves:
    ob.data.materials.append(groove_mat)

mat, nt, bsdf = principled("icon")
bsdf.inputs["Base Color"].default_value = (0.11, 0.11, 0.115, 1)
bsdf.inputs["Roughness"].default_value = 0.5
for ob in icons:
    ob.data.materials.append(mat)

mat, nt, bsdf = principled("logo")
bsdf.inputs["Base Color"].default_value = (0.30, 0.30, 0.31, 1)
bsdf.inputs["Roughness"].default_value = 0.45
logo.data.materials.append(mat)

mat, nt, bsdf = principled("dot")
bsdf.inputs["Base Color"].default_value = (0.16, 0.16, 0.17, 1)
bsdf.inputs["Roughness"].default_value = 0.25
for ob in dots:
    ob.data.materials.append(mat)

mat, nt, bsdf = principled("insert")
bsdf.inputs["Base Color"].default_value = (0.42, 0.42, 0.44, 1)
bsdf.inputs["Metallic"].default_value = 1.0
bsdf.inputs["Roughness"].default_value = 0.38
for ob in inserts:
    ob.data.materials.append(mat)

# Diffuser: thick milky polycarbonate, lit from inside.
dmat, nt, bsdf = principled("diffuser")
bsdf.inputs["Base Color"].default_value = (0.74, 0.74, 0.72, 1)
bsdf.inputs["Roughness"].default_value = 0.26
bsdf.inputs["IOR"].default_value = 1.49
bsdf.inputs["Subsurface Weight"].default_value = 1.0
bsdf.inputs["Subsurface Radius"].default_value = (1.0, 0.95, 0.9)
bsdf.inputs["Subsurface Scale"].default_value = 0.006
bb = nt.nodes.new("ShaderNodeBlackbody")
bb.inputs["Temperature"].default_value = 4300.0
warm = nt.nodes.new("ShaderNodeMix")
warm.data_type = "RGBA"
warm.inputs["Factor"].default_value = 0.62
warm.inputs["A"].default_value = (1, 1, 1, 1)
nt.links.new(bb.outputs["Color"], warm.inputs["B"])
nt.links.new(warm.outputs["Result"], bsdf.inputs["Emission Color"])


# Brightest along the middle, softer towards the ends and the wrapped edges.
tc = nt.nodes.new("ShaderNodeTexCoord")
sep = nt.nodes.new("ShaderNodeSeparateXYZ")
nt.links.new(tc.outputs["Object"], sep.inputs["Vector"])
xn = math_node(nt, "DIVIDE", sep.outputs["X"], A)
zn = math_node(nt, "DIVIDE", sep.outputs["Z"], C)
fx = math_node(nt, "SUBTRACT", 1.0, math_node(nt, "MULTIPLY", math_node(nt, "POWER", math_node(nt, "ABSOLUTE", xn), 2.4), 0.42))
fz = math_node(nt, "SUBTRACT", 1.0, math_node(nt, "MULTIPLY", math_node(nt, "POWER", math_node(nt, "ABSOLUTE", zn), 2.2), 0.24))
prof = math_node(nt, "MULTIPLY", fx, fz)
# LED strip behind the plastic: faint soft banding in the base colour, which
# only shows when the lamp is off.
led = math_node(nt, "POWER", math_node(nt, "ADD", math_node(nt, "MULTIPLY", math_node(
    nt, "SINE", math_node(nt, "MULTIPLY", sep.outputs["X"], 2 * math.pi / (6.6 * mm))), 0.5), 0.5), 1.5)
mid = math_node(nt, "SUBTRACT", 1.0, math_node(nt, "POWER", math_node(nt, "ABSOLUTE", zn), 2.0))
shade = math_node(nt, "SUBTRACT", 1.0, math_node(nt, "MULTIPLY", math_node(nt, "MULTIPLY", led, mid), 0.028))
base_rgb = nt.nodes.new("ShaderNodeMix")
base_rgb.data_type = "RGBA"
base_rgb.blend_type = "MULTIPLY"
base_rgb.inputs["Factor"].default_value = 1.0
base_rgb.inputs["A"].default_value = (0.74, 0.74, 0.72, 1)
nt.links.new(nt.nodes.new("ShaderNodeCombineColor").outputs[0], base_rgb.inputs["B"])
cc = nt.nodes[-1]
for ch in ("Red", "Green", "Blue"):
    nt.links.new(shade, cc.inputs[ch])
nt.links.new(base_rgb.outputs["Result"], bsdf.inputs["Base Color"])
power = nt.nodes.new("ShaderNodeValue")
power.name = "power"


def diffuser_noise(scale, detail, distortion=0.0, offset=0.0):
    mp = nt.nodes.new("ShaderNodeMapping")
    mp.inputs["Location"].default_value = (offset, offset, offset)
    nt.links.new(tc.outputs["Object"], mp.inputs["Vector"])
    n = nt.nodes.new("ShaderNodeTexNoise")
    n.inputs["Scale"].default_value = scale
    n.inputs["Detail"].default_value = detail
    n.inputs["Distortion"].default_value = distortion
    nt.links.new(mp.outputs["Vector"], n.inputs["Vector"])
    return n.outputs["Fac"]


def smooth_window(sock, lo, hi):
    m = nt.nodes.new("ShaderNodeMapRange")
    m.interpolation_type = "SMOOTHSTEP"
    m.inputs["From Min"].default_value = lo
    m.inputs["From Max"].default_value = hi
    nt.links.new(sock, m.inputs["Value"])
    return m.outputs["Result"]


# No LED sheet is perfectly even: a slow drift over a hand's width, one octave
# only so it has no texture, held within DIFF_UNEVEN of the mean.
DIFF_UNEVEN = 0.015
uneven = math_node(nt, "ADD", 1.0, math_node(nt, "MULTIPLY", math_node(
    nt, "SUBTRACT", diffuser_noise(9.0, 0.0), 0.5), 2 * DIFF_UNEVEN))
uneven = math_node(nt, "MINIMUM", math_node(nt, "MAXIMUM", uneven, 1 - DIFF_UNEVEN), 1 + DIFF_UNEVEN)
nt.links.new(math_node(nt, "MULTIPLY", math_node(nt, "MULTIPLY", prof, uneven), power.outputs[0]),
             bsdf.inputs["Emission Strength"])
# Out of the box, wiped once: a thin film that leaves the gloss a little uneven
# (it only shows where the softbox reflects) and the finest dusting on top.
haze = smooth_window(diffuser_noise(22.0, 3.0, 1.0, 3.7), 0.42, 0.72)
dust = smooth_window(diffuser_noise(2400.0, 1.0, 0.0, 1.3), 0.68, 0.80)
d_rough = math_node(nt, "ADD", 0.245, math_node(nt, "MULTIPLY", math_node(
    nt, "SUBTRACT", diffuser_noise(30.0, 2.0, 0.0, 7.1), 0.5), 0.10))
d_rough = math_node(nt, "ADD", d_rough, math_node(nt, "MULTIPLY", haze, 0.08))
d_rough = math_node(nt, "ADD", d_rough, math_node(nt, "MULTIPLY", dust, 0.10))
nt.links.new(d_rough, bsdf.inputs["Roughness"])
# Each speck also takes a few percent of the light off the plastic under it.
dusted = math_node(nt, "MULTIPLY", shade, math_node(nt, "SUBTRACT", 1.0, math_node(nt, "MULTIPLY", dust, 0.03)))
for ch in ("Red", "Green", "Blue"):
    nt.links.new(dusted, cc.inputs[ch])
bsdf.inputs["Coat Roughness"].default_value = 0.5
bsdf.inputs["Coat IOR"].default_value = 1.4
nt.links.new(math_node(nt, "MULTIPLY", haze, 0.30), bsdf.inputs["Coat Weight"])
diffuser.data.materials.append(dmat)

# Back light pipe: frosted, unlit unless "back_power" is raised.
bmat, nt, bsdf = principled("backband")
bsdf.inputs["Base Color"].default_value = (0.42, 0.42, 0.43, 1)
bsdf.inputs["Roughness"].default_value = 0.4
bsdf.inputs["Subsurface Weight"].default_value = 1.0
bsdf.inputs["Subsurface Radius"].default_value = (1.0, 1.0, 1.0)
bsdf.inputs["Subsurface Scale"].default_value = 0.002
# Seven RGB zones along the length, blended softly (list name is historical).
BACK_ZONES = ["ff2d55", "ff9500", "ffd60a", "30d158", "64d2ff", "0a84ff", "bf5af2"]   # Glint "Rainbow"


def srgb_hex(h):
    return tuple(((int(h[i:i + 2], 16) / 255 + 0.055) / 1.055) ** 2.4 for i in (0, 2, 4)) + (1,)


btc = nt.nodes.new("ShaderNodeTexCoord")
bsep = nt.nodes.new("ShaderNodeSeparateXYZ")
nt.links.new(btc.outputs["Object"], bsep.inputs["Vector"])
back_color = nt.nodes.new("ShaderNodeValToRGB")
back_color.name = "back_color"
back_color.color_ramp.interpolation = "EASE"
els = back_color.color_ramp.elements
for i, h in enumerate(BACK_ZONES):
    el = els[i] if i < 2 else els.new(0.5)
    el.position = (i + 0.5) / len(BACK_ZONES)
    el.color = srgb_hex(h)
nt.links.new(math_node(nt, "ADD", math_node(nt, "DIVIDE", bsep.outputs["X"], L), 0.5),
             back_color.inputs["Fac"])
back_power = nt.nodes.new("ShaderNodeValue")
back_power.name = "back_power"
back_power.outputs[0].default_value = 0.0
nt.links.new(back_color.outputs[0], bsdf.inputs["Emission Color"])
nt.links.new(back_power.outputs[0], bsdf.inputs["Emission Strength"])
band.data.materials.append(bmat)

# ---------------------------------------------------------------- pose
bar = bpy.data.objects.new("bar", None)
scene.collection.objects.link(bar)
parts = [diffuser, body, band, cover, logo] + grooves + buttons + dots + icons + inserts
for ob in parts:
    ob.parent = bar
bar.rotation_euler = (0, 0, rad(27))        # left end nearer the camera

# ---------------------------------------------------------------- lights


def area(name, size, size_y, loc, target, power, shape="RECTANGLE", spread=180):
    ld = bpy.data.lights.new(name, "AREA")
    ld.shape = shape
    ld.size, ld.size_y = size, size_y
    ld.energy = power
    ld.spread = rad(spread)
    ob = bpy.data.objects.new(name, ld)
    scene.collection.objects.link(ob)
    ob.location = loc
    direction = Vector(target) - Vector(loc)
    ob.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    return ob


# Big overhead softbox, a little behind: the long gradient along the top.
area("key", 1.1, 0.4, (0.12, 0.45, 0.8), (0.02, 0, 0), 12)
# Strip from behind right: a thin rim on the back edge and the far end.
area("rim", 0.05, 1.0, (0.55, 0.75, 0.30), (0, 0, 0), 14)
# Soft card in front, weak: the reflection in the diffuser face.
area("card", 1.4, 0.5, (-0.1, -1.3, 0.25), (0, 0, 0), 8.0)
# Small card off the near end: shows the end cap and its mount hole.
area("end", 0.4, 0.4, (-0.95, -0.55, 0.15), (-0.18, -0.09, 0), 9)

studio = [(o, o.data.energy) for o in scene.objects if o.type == "LIGHT"]

# ---------------------------------------------------------------- room
# A painted wall a hand's width behind the bar, parallel to it, as on a desk.
# Only the lamp lights it: the studio lights are linked away from it, so with
# the lamp off the room is dark, and lit it shows the diffuser's spill and the
# RGB back light's wash, the way a Beam LX looks against a wall.
WALL_GAP = 0.12
wall = None
if not args.no_room:
    bpy.ops.mesh.primitive_plane_add(size=1)
    wall = bpy.context.active_object
    wall.name = "wall"
    wall.scale = (6, 4, 1)
    wall.rotation_euler = (rad(90), 0, 0)              # normal along -y, facing the lamp
    wall.location = (0, WALL_GAP, 0.4)
    wall.parent = bar
    wall.visible_shadow = True
    wmat, wnt, wb = principled("wall")
    wb.inputs["Base Color"].default_value = (0.34, 0.32, 0.29, 1)   # warm mid-grey paint, dark room
    wb.inputs["Roughness"].default_value = 0.92
    # Plaster: a fine, low bump so the light grazing it has something to catch.
    noise = wnt.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 900.0
    noise.inputs["Detail"].default_value = 6.0
    bump = wnt.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.06
    bump.inputs["Distance"].default_value = 0.0005
    wnt.links.new(noise.outputs["Fac"], bump.inputs["Height"])
    wnt.links.new(bump.outputs["Normal"], wb.inputs["Normal"])
    wall.data.materials.append(wmat)
    unlit = bpy.data.collections.new("unlit_by_studio")
    unlit.objects.link(wall)
    for lt, _w in studio:
        lt.light_linking.receiver_collection = unlit
    for co in unlit.collection_objects:
        co.light_linking.link_state = "EXCLUDE"

# World: black to camera, a dim grey studio for reflections.
world = bpy.data.worlds.new("studio")
scene.world = world
world.use_nodes = True
wt = world.node_tree
bg = wt.nodes.get("Background") or wt.nodes.new("ShaderNodeBackground")
wout = wt.nodes.get("World Output") or wt.nodes.new("ShaderNodeOutputWorld")
wt.links.new(bg.outputs[0], wout.inputs["Surface"])
lp = wt.nodes.new("ShaderNodeLightPath")
grad = wt.nodes.new("ShaderNodeTexGradient")
wtc = wt.nodes.new("ShaderNodeTexCoord")
mp = wt.nodes.new("ShaderNodeMapping")
mp.inputs["Rotation"].default_value = (0, rad(-90), 0)
wt.links.new(wtc.outputs["Generated"], mp.inputs["Vector"])
wt.links.new(mp.outputs["Vector"], grad.inputs["Vector"])
ramp = wt.nodes.new("ShaderNodeValToRGB")
ramp.color_ramp.elements[0].color = (0.002, 0.002, 0.002, 1)
ramp.color_ramp.elements[1].color = (0.03, 0.03, 0.03, 1)
wt.links.new(grad.outputs["Fac"], ramp.inputs["Fac"])
mix = wt.nodes.new("ShaderNodeMix")
mix.data_type = "RGBA"
wt.links.new(lp.outputs["Is Camera Ray"], mix.inputs["Factor"])
wt.links.new(ramp.outputs["Color"], mix.inputs["A"])
mix.inputs["B"].default_value = (0, 0, 0, 1)
wt.links.new(mix.outputs["Result"], bg.inputs["Color"])

# ---------------------------------------------------------------- camera
cd = bpy.data.cameras.new("cam")
cd.lens = 85
cd.sensor_width = 36
cd.clip_start = 0.01
cd.dof.use_dof = True
cd.dof.aperture_fstop = 8
cam = bpy.data.objects.new("cam", cd)
scene.collection.objects.link(cam)
scene.camera = cam

r = scene.render
r.engine = "CYCLES"
r.resolution_x = args.res
r.resolution_y = args.res // 2
r.resolution_percentage = 100

bpy.context.view_layer.update()
dg = bpy.context.evaluated_depsgraph_get()


def world_points(obs, pred=None):
    pts = []
    for ob in obs:
        mw = ob.matrix_world
        for v in ob.data.vertices:
            if pred is None or pred(v.co):
                pts.append(mw @ v.co)
    return pts


def place(pos, target):
    cam.location = pos
    cam.rotation_euler = (target - pos).to_track_quat("-Z", "Y").to_euler()
    bpy.context.view_layer.update()


def extents(pts):
    uv = [world_to_camera_view(scene, cam, p) for p in pts]
    xs, ys = [p.x for p in uv], [p.y for p in uv]
    return min(xs), max(xs), min(ys), max(ys)


def fit(pts, elev, fill, azim=0.0):
    """Camera position and target framing pts centred at `fill` of frame width."""
    d = Vector((math.sin(rad(azim)) * math.cos(rad(elev)), -math.cos(rad(azim)) * math.cos(rad(elev)),
                math.sin(rad(elev))))
    target = sum(pts, Vector()) / len(pts)
    dist = 1.5
    for _ in range(8):
        place(target + d * dist, target)
        x0, x1, y0, y1 = extents(pts)
        fw = dist * cd.sensor_width / cd.lens
        rot = cam.matrix_world.to_3x3()
        target = target + rot @ Vector((((x0 + x1) / 2 - 0.5) * fw, ((y0 + y1) / 2 - 0.5) * fw / 2, 0))
        dist *= max((x1 - x0) / fill, (y1 - y0) / 0.8)
    place(target + d * dist, target)
    return target + d * dist, target, dist


def orbit(pos, target, yaw, pitch):
    """Rotate the camera rig about the bar centre: yaw about Z, pitch in elevation."""
    right = (target - pos).cross(Vector((0, 0, 1))).normalized()
    m = Matrix.Rotation(rad(yaw), 3, "Z") @ Matrix.Rotation(rad(-pitch), 3, right)
    return m @ pos, m @ target


all_pts = world_points([diffuser, body, band, cover])
hero_pos, hero_target, hero_dist = fit(all_pts, 25, 0.69)
# The bar sits above centre: the stand's pole needs the room below it.
_up = cam.matrix_world.to_3x3() @ Vector((0, 1, 0))
_drop = _up * (0.115 * hero_dist * cd.sensor_width / cd.lens / 2)
hero_pos, hero_target = hero_pos - _drop, hero_target - _drop
focus_pt = bar.matrix_world @ Vector((-60 * mm, Y0 + 10 * mm, C))
hero_focus = (focus_pt - hero_pos).dot((hero_target - hero_pos).normalized())

# Nothing may touch the frame edge at any parallax viewpoint.
worst = [1, 0, 1, 0]
for yw in GRID_YAW:
    for pt in GRID_PITCH:
        place(*orbit(hero_pos, hero_target, yw, pt))
        e = extents(all_pts)
        worst = [min(worst[0], e[0]), max(worst[1], e[1]), min(worst[2], e[2]), max(worst[3], e[3])]
print("grid extents (x0 x1 y0 y1, frame is 0..1):", [round(v, 3) for v in worst])
assert worst[0] > 0.06 and worst[1] < 0.94 and worst[2] > 0.08 and worst[3] < 0.93, worst

# ---------------------------------------------------------------- stand
# Hinge knuckle under the bar's centre and a slim pole that leaves the bottom of
# the frame. The base is not modelled: the stand's material fades to an exact
# black before the frame edge, at every parallax viewpoint.
SY = TOP_YC
Z_FOOT = -C
Z_HEAD = Z_FOOT - 34 * mm                   # bottom of the knuckle block


def pole_z_at(frac):
    """Height on the pole axis that projects to `frac` of the frame height."""
    lo, hi = -1.2, Z_FOOT
    for _ in range(40):
        mid = (lo + hi) / 2
        y = world_to_camera_view(scene, cam, bar.matrix_world @ Vector((0, SY, mid))).y
        lo, hi = (mid, hi) if y < frac else (lo, mid)
    return (lo + hi) / 2


z_fade_top = Z_HEAD - 38 * mm
z_fade_end = -10.0
for yw in GRID_YAW:
    for pt in GRID_PITCH:
        place(*orbit(hero_pos, hero_target, yw, pt))
        z_fade_end = max(z_fade_end, pole_z_at(0.085))
print("stand: fade %.3f -> %.3f" % (z_fade_top, z_fade_end))
assert z_fade_top > z_fade_end + 20 * mm, (z_fade_top, z_fade_end)


def prism(name, cx, cy, z0, z1, a, c, rho, e=2.0 * mm, e_top=None):
    """Rounded-rectangle column with rolled bottom (e) and top (e_top) edges."""
    e0 = min(e, rho - 0.2 * mm, (z1 - z0) / 2)
    e1 = min(e if e_top is None else e_top, rho - 0.2 * mm, (z1 - z0) / 2)
    lo, hi = [], []
    for k in range(9):
        psi = rad(90 * k / 8)
        s_, c_ = 1 - math.sin(psi), 1 - math.cos(psi)
        lo.append((z0 + e0 * c_, a - e0 * s_, c - e0 * s_, rho - e0 * s_))
        hi.append((z1 - e1 * c_, a - e1 * s_, c - e1 * s_, rho - e1 * s_))
    return loft(name, lo + hi[::-1], top_frame(cx, cy, 0), n=16)


def disc_x(name, x0, x1, r, y, z, e=1.6 * mm):
    """Soft-edged disc on an axis parallel to x."""
    w = x1 - x0
    e = min(e, w)
    prof = [(w, r)]
    prof += [(e * (1 - math.sin(rad(90 * k / 8))), r - e * (1 - math.cos(rad(90 * k / 8)))) for k in range(9)]
    prof += [(0, 1e-5)]
    return revolve_x(name, prof, x1, 1, y, z, seg=96)


# A quiet support: one soft block split where its two halves meet, a flush
# pivot disc on each side, and a plain pole with a single collar.
KA, KC, KR = 12.5 * mm, 8.8 * mm, 8.2 * mm
Z_SPLIT = (Z_FOOT + Z_HEAD) / 2
SPLIT = 0.3 * mm
Z_COLLAR = Z_HEAD - 22 * mm
stand = [
    prism("knuckle_top", 0, SY, Z_SPLIT + SPLIT / 2, Z_FOOT + 0.4 * mm, KA, KC, KR, 0.5 * mm, 6.0 * mm),
    prism("knuckle_bottom", 0, SY, Z_HEAD, Z_SPLIT - SPLIT / 2, KA, KC, KR, 6.0 * mm, 0.5 * mm),
    prism("pole", 0, SY, -1.0, Z_HEAD + 5 * mm, 9.0 * mm, 7.4 * mm, 7.0 * mm, 1.0 * mm),
    prism("collar", 0, SY, Z_COLLAR - 9 * mm, Z_COLLAR, 10.1 * mm, 8.5 * mm, 8.1 * mm, 2.2 * mm),
]
for sx in (-1, 1):
    # flush pivot: stands 0.45 mm off the side, rolled all the way down to it
    xa, xb = (KA - 0.3 * mm, KA + 0.45 * mm)
    d = disc_x(f"pivot{sx}", xa, xb, 5.6 * mm, SY, Z_SPLIT, 0.7 * mm)
    if sx < 0:
        d.scale.x = -1
    stand.append(d)
screws = []


def fade_out(mat):
    """Multiply the whole surface by a height ramp that ends in exact black."""
    nt = mat.node_tree
    out = nt.nodes.get("Material Output")
    bsdf = nt.nodes.get("Principled BSDF")
    tc = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")
    nt.links.new(tc.outputs["Object"], sep.inputs["Vector"])
    ramp = nt.nodes.new("ShaderNodeMapRange")
    ramp.name = "fade"
    ramp.interpolation_type = "SMOOTHERSTEP"
    ramp.inputs["From Min"].default_value = z_fade_end
    ramp.inputs["From Max"].default_value = z_fade_top
    nt.links.new(sep.outputs["Z"], ramp.inputs["Value"])
    black = nt.nodes.new("ShaderNodeEmission")
    black.inputs["Strength"].default_value = 0.0
    mixs = nt.nodes.new("ShaderNodeMixShader")
    nt.links.new(ramp.outputs["Result"], mixs.inputs["Fac"])
    nt.links.new(black.outputs[0], mixs.inputs[1])
    nt.links.new(bsdf.outputs[0], mixs.inputs[2])
    nt.links.new(mixs.outputs[0], out.inputs["Surface"])


stand_mat = graphite("stand", (0.017, 0.017, 0.019), 0.57, 0.4, brush="z")
fade_out(stand_mat)
for ob in stand:
    ob.data.materials.append(stand_mat)
screw_mat, _nt, _b = principled("screw")
_b.inputs["Base Color"].default_value = (0.10, 0.10, 0.105, 1)
_b.inputs["Metallic"].default_value = 1.0
_b.inputs["Roughness"].default_value = 0.4
for ob in screws:
    ob.data.materials.append(screw_mat)
for ob in stand + screws:
    ob.parent = bar
bpy.context.view_layer.update()

# ---------------------------------------------------------------- render
r.film_transparent = False
r.image_settings.file_format = "PNG"
r.image_settings.color_depth = "16"
scene.view_settings.view_transform = "AgX"
scene.view_settings.look = "AgX - Medium High Contrast"
cy = scene.cycles
cy.samples = args.samples
cy.use_denoising = True
# OpenImageDenoise guided by albedo and normal, prefiltered so the guides are
# clean: that is what lets it keep the surface grain and smooth only the noise.
cy.denoiser = "OPENIMAGEDENOISE"
cy.denoising_input_passes = "RGB_ALBEDO_NORMAL"
cy.denoising_prefilter = "ACCURATE"
cy.denoising_quality = "HIGH"
# Adaptive sampling stops a pixel at this noise level; left at 0.01 a 1024
# sample final would stop where a 512 one does. Noise falls as 1/sqrt(samples).
cy.use_adaptive_sampling = True
cy.adaptive_threshold = min(0.01, 0.01 * math.sqrt(512 / max(args.samples, 1)))
cy.max_bounces = 12
cy.transmission_bounces = 12
cy.caustics_reflective = False
cy.caustics_refractive = False
prefs = bpy.context.preferences.addons["cycles"].preferences
try:
    prefs.compute_device_type = "METAL"
    prefs.get_devices()
    for d in prefs.devices:
        d.use = True
    cy.device = "GPU"
except Exception as e:  # CPU still works, just slower
    print("GPU unavailable:", e)

# Bloom on the lit frame only: the glare layer is added back at low strength,
# minus a small floor so the halo reaches exact black well inside the frame.
comp = bpy.data.node_groups.new("comp", "CompositorNodeTree")
comp.interface.new_socket(name="Image", in_out="OUTPUT", socket_type="NodeSocketColor")
scene.compositing_node_group = comp
c_rl = comp.nodes.new("CompositorNodeRLayers")
c_out = comp.nodes.new("NodeGroupOutput")
glare = comp.nodes.new("CompositorNodeGlare")
glare.inputs["Type"].default_value = "Bloom"
glare.inputs["Quality"].default_value = "High"
glare.inputs["Threshold"].default_value = 1.1
glare.inputs["Smoothness"].default_value = 0.4
glare.inputs["Strength"].default_value = 0.34
glare.inputs["Size"].default_value = 0.42
comp.links.new(c_rl.outputs["Image"], glare.inputs["Image"])
floor = comp.nodes.new("ShaderNodeMix")
floor.data_type = "RGBA"
floor.blend_type = "SUBTRACT"
floor.clamp_result = True
floor.inputs["Factor"].default_value = 1.0
floor.inputs["B"].default_value = (0.012, 0.012, 0.012, 1)
comp.links.new(glare.outputs["Glare"], floor.inputs["A"])
c_add = comp.nodes.new("ShaderNodeMix")
c_add.data_type = "RGBA"
c_add.blend_type = "ADD"
c_add.inputs["Factor"].default_value = 1.0
comp.links.new(c_rl.outputs["Image"], c_add.inputs["A"])
comp.links.new(floor.outputs["Result"], c_add.inputs["B"])
# The lens, the same for both frames so they still fade into one another.
# Lateral chromatic aberration: red drawn a touch larger and blue a touch
# smaller about the centre, green left exactly as rendered so the frame stays
# registered with the depth map and keeps its sharpness. The offset grows
# linearly from nothing on axis to LENS_CA of the half width at the side edge
# (0.7 px at the bar's ends in the 5120 px frame).
LENS_CA = 0.0004
coords = comp.nodes.new("CompositorNodeImageCoordinates")
comp.links.new(c_rl.outputs["Image"], coords.inputs["Image"])


def ca_channel(sign, channel):
    off = comp.nodes.new("ShaderNodeVectorMath")
    off.operation = "SCALE"
    off.inputs["Scale"].default_value = sign * LENS_CA * args.res / 2      # pixels at the side edge
    comp.links.new(coords.outputs["Uniform"], off.inputs[0])
    disp = comp.nodes.new("CompositorNodeDisplace")
    disp.inputs["Interpolation"].default_value = "Bilinear"
    # Past the frame there is nothing to sample: hold the edge pixel rather than
    # let a channel fall to zero along the border.
    disp.inputs["Extension X"].default_value = "Extend"
    disp.inputs["Extension Y"].default_value = "Extend"
    comp.links.new(c_add.outputs["Result"], disp.inputs["Image"])
    comp.links.new(off.outputs["Vector"], disp.inputs["Displacement"])
    sep = comp.nodes.new("CompositorNodeSeparateColor")
    comp.links.new(disp.outputs["Image"], sep.inputs["Image"])
    return sep.outputs[channel]


ca_g = comp.nodes.new("CompositorNodeSeparateColor")
comp.links.new(c_add.outputs["Result"], ca_g.inputs["Image"])
ca = comp.nodes.new("CompositorNodeCombineColor")
comp.links.new(ca_channel(1, "Red"), ca.inputs["Red"])
comp.links.new(ca_g.outputs["Green"], ca.inputs["Green"])
comp.links.new(ca_channel(-1, "Blue"), ca.inputs["Blue"])
comp.links.new(ca_g.outputs["Alpha"], ca.inputs["Alpha"])
# Vignette: the cos^4 falloff of the 85 mm lens, deepened by LENS_VIGNETTE as a
# real barrel does. It multiplies, so black stays black at the frame edge.
LENS_VIGNETTE = 1.4
c_len = comp.nodes.new("ShaderNodeVectorMath")
c_len.operation = "LENGTH"
comp.links.new(coords.outputs["Uniform"], c_len.inputs[0])


def c_math(op, a, b=None):
    n = comp.nodes.new("ShaderNodeMath")
    n.operation = op
    for i, v in enumerate((a, b)):
        if v is None:
            continue
        if isinstance(v, (int, float)):
            n.inputs[i].default_value = v
        else:
            comp.links.new(v, n.inputs[i])
    return n.outputs[0]


# Uniform coordinates run -1..1 across the width: 1 is half the sensor.
tan_off = c_math("MULTIPLY", c_len.outputs["Value"], LENS_VIGNETTE * cd.sensor_width / 2 / cd.lens)
falloff = c_math("DIVIDE", 1.0, c_math("POWER", c_math("ADD", c_math("MULTIPLY", tan_off, tan_off), 1.0), 2.0))
vig = comp.nodes.new("ShaderNodeMix")
vig.data_type = "RGBA"
vig.blend_type = "MULTIPLY"
vig.inputs["Factor"].default_value = 1.0
comp.links.new(ca.outputs["Image"], vig.inputs["A"])
comp.links.new(falloff, vig.inputs["B"])
comp.links.new(vig.outputs["Result"], c_out.inputs["Image"])
r.use_compositing = True

ON_POWER = 2.9
STUDIO_ON = 0.6         # the exposure a photographer would drop to for the lit lamp
BACK_POWER = args.back_power


def render(name, emission, check_border=True):
    dmat.node_tree.nodes["power"].outputs[0].default_value = emission
    bmat.node_tree.nodes["back_power"].outputs[0].default_value = BACK_POWER if emission > 0 else 0.0
    c_add.inputs["Factor"].default_value = 1.0 if emission > 0 else 0.0
    for lt, watts in studio:
        lt.data.energy = watts * (STUDIO_ON if emission > 0 else 1.0)
    path = os.path.join(args.out, name + ".png")
    r.filepath = path
    bpy.ops.render.render(write_still=True)
    img = bpy.data.images.load(path)
    px = np.array(img.pixels[:]).reshape(img.size[1], img.size[0], -1)[:, :, :3]
    corners = [px[0, 0], px[0, -1], px[-1, 0], px[-1, -1]]
    border = max(px[0].max(), px[-1].max(), px[:, 0].max(), px[:, -1].max())
    print("wrote", path, "corner max", float(np.max(corners)), "border max", float(border),
          "peak", float(px.max()))
    bpy.data.images.remove(img)
    if check_border:
        # The page shows 8-bit images on #000: anything under half a step rounds to 0.
        assert border < 0.5 / 255, f"{name}: frame border is not black ({border})"
    return path


states = [(s, e) for s, e in (("off", 0.0), ("on", ON_POWER)) if args.only in (None, s)]


def render_depth(name):
    """Distance from the camera as grey, near = white, for the page's 2.5D tilt.

    Every surface is swapped for an emission of its own camera distance, so the
    image is exact geometry: no lights, bloom, depth of field or tone mapping."""
    pts = world_points([diffuser, body, band, cover])
    dists = [(p - cam.location).length for p in pts]
    # Far reaches past the wall, so the wall gets its own depth and the page's
    # tilt slides the lamp against it.
    near, far = min(dists) - 5 * mm, max(dists) + (60 * mm if wall is None else 0.3)
    m = bpy.data.materials.new("depth")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    cdat = nt.nodes.new("ShaderNodeCameraData")
    mr = nt.nodes.new("ShaderNodeMapRange")
    mr.clamp = True
    mr.inputs["From Min"].default_value = near
    mr.inputs["From Max"].default_value = far
    mr.inputs["To Min"].default_value = 1.0
    mr.inputs["To Max"].default_value = 0.0
    em = nt.nodes.new("ShaderNodeEmission")
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(cdat.outputs["View Distance"], mr.inputs["Value"])
    nt.links.new(mr.outputs["Result"], em.inputs["Color"])
    nt.links.new(em.outputs["Emission"], out.inputs["Surface"])
    bpy.context.view_layer.material_override = m
    scene.world = None
    scene.view_settings.view_transform = "Standard"
    scene.view_settings.look = "None"
    r.use_compositing = False
    cd.dof.use_dof = False
    cy.samples = 32
    cy.use_denoising = False
    path = os.path.join(args.out, name + ".png")
    r.filepath = path
    bpy.ops.render.render(write_still=True)
    print("wrote", path, "near %.3f far %.3f" % (near, far))


if args.closeup:
    left = world_points([diffuser, body, band, cover], lambda co: co.x < -A + 75 * mm)
    ctrl = world_points(buttons + dots)
    cd.dof.aperture_fstop = 16
    knuckle = world_points(stand + screws, lambda co: co.z > Z_HEAD - 40 * mm) + \
        world_points([body], lambda co: abs(co.x) < 60 * mm)
    for name, pts, elev, azim, fill in (("closeup-left", left, 26, -22, 0.6),
                                        ("closeup-buttons", ctrl, 38, 0, 0.8),
                                        ("closeup-stand", knuckle, 4, -30, 0.55)):
        pos, target, dist = fit(pts, elev, fill, azim)
        cd.dof.focus_distance = dist
        for state, em in states:
            render(f"{name}-{state}", em, check_border=False)
else:
    if args.depth or args.mask:
        place(*orbit(hero_pos, hero_target, 0, 0))
        if args.mask:
            # Same override as the depth pass, on a transparent film: alpha is
            # exactly how much of each pixel the lamp covers.
            r.film_transparent = True
            r.image_settings.color_mode = "RGBA"
            render_depth("lamp-mask")
        else:
            render_depth("lamp-depth")
        raise SystemExit(0)
    views = [(y, p) for y in GRID_YAW for p in GRID_PITCH] if args.grid else [(args.yaw, args.pitch)]
    cd.dof.focus_distance = hero_focus
    for yw, pt in views:
        place(*orbit(hero_pos, hero_target, yw, pt))
        suffix = "" if (yw == 0 and pt == 0) else f"_y{int(round(yw)):+d}_p{int(round(pt)):+d}"
        for state, em in states:
            name = f"lamp-{state}{suffix}"
            # A grid run can be resumed: views already on disk are kept.
            if args.grid and os.path.exists(os.path.join(args.out, name + ".png")):
                continue
            render(name, em, check_border=args.no_room)
