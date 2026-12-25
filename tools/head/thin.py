"""Turns the head to the viewer, keeps it and a piece of the neck, and picks the points.
Usage: thin.py POINTS.npz OUT.bin COUNT. Ten bytes a point: place (3 x i16 / 16000),
direction of the surface (3 x i8 / 127), weight (u8 / 255). The points lie evenly, closer
together where the plaster bends, and any first part of them is even as well."""
import numpy as np, sys
from scipy.spatial import cKDTree
z = np.load(sys.argv[1]); p, n, e, h = (z[k].astype(float) for k in "pneh"); rng = np.random.default_rng(2); count = int(sys.argv[3])
a = np.radians(-43.0); R = np.array([[np.cos(a), np.sin(a), 0], [0, 0, 1], [np.sin(a), -np.cos(a), 0]])   # right, up, towards the viewer
p, n = p @ R.T, n @ R.T
hair = p[p[:, 1] > 120]; mid = [(hair[:, k].min() + hair[:, k].max()) / 2 for k in (0, 2)]
q = (p - [mid[0], 128, mid[1]]) / 62
# Below the jaw only the neck stays: a column that ends in a slanted cut.
NX, NZ, RX, RZ, TOP, END = .10, -.28, .50, .80, -.86, -1.14
neck = ((q[:, 0] - NX) / RX) ** 2 + ((q[:, 2] - NZ) / RZ) ** 2 < 1
keep = (q[:, 1] > END - .10 * q[:, 2]) & ((q[:, 1] > TOP) | neck)
q, n, e, h = q[keep], n[keep], e[keep], h[keep]
ramp = lambda x, lo, hi: np.clip((x - lo) / (hi - lo), 0, 1)
near = lambda x, y, rx, ry: ramp(1.35 - np.hypot((q[:, 0] - x) / rx, (q[:, 1] - y) / ry), 0, .35) * (q[:, 2] > .25)
bend = ramp(e, .004, .10) ** .7
face = ramp(.42 - q[:, 1], 0, .10) * ramp(q[:, 2], .15, .40) * (q[:, 1] > -.95)
EYES, MOUTH = [(-.26, .005), (.25, .015)], (.04, -.55)
eyes = np.maximum(*[near(x, y, .185, .105) for x, y in EYES]); mouth = near(*MOUTH, .22, .10); brow = np.maximum(*[near(x, y + .17, .21, .07) for x, y in EYES])
fine = np.maximum.reduce([eyes, .7 * mouth, .5 * brow])
line = np.maximum(ramp(e, .010, .060), ramp(np.abs(h), .10, .30))
# The larger forms: ridges such as the brows and the nose, and the hollows beside them.
some = rng.choice(len(q), 60_000, replace=False); _, j = cKDTree(q[some]).query(q, k=40, workers=-1)
form = ((q[some][j].mean(1) - q) * n).sum(1); size = np.percentile(np.abs(form[face > .5]), 90)
ridge, hollow = np.clip(-form / size, 0, 1), np.clip(form / size, 0, 1)
# How far apart points lie, relative to plain skin.
gap = 1 / (1 + .9 * bend * (1 - face) + 1.1 * bend * face + 1.4 * fine * (.35 + .65 * line))
order, taken, r = [], np.zeros(len(q), bool), .11
tree = cKDTree(q); blocked = np.zeros(len(q), bool)
while sum(map(len, order)) < count:
    # Points of this size that keep their distance, found in a few rounds of drawing lots.
    if order:
        old = np.concatenate(order); d, j = cKDTree(q[old]).query(q, distance_upper_bound=r, workers=-1); blocked = d < r * gap
    left = np.flatnonzero(~blocked & ~taken); left = left[rng.random(len(left)) < min(1, 40 / (len(left) * r * r / 14 + 1e-9))] if len(left) else left
    lot = rng.random(len(q)); new = []
    for _ in range(4):
        if not len(left): break
        k = min(24, len(left)); d, j = cKDTree(q[left]).query(q[left], k=k, workers=-1); rival = (d < r * gap[left][:, None])
        best = np.where(rival, lot[left][j], -1).max(1) <= lot[left]; win = left[best]; new.append(win)
        rest = left[~best]
        if not len(rest) or not len(win): break
        d, _ = cKDTree(q[win]).query(q[rest], workers=-1); left = rest[d >= r * gap[rest]]
    if new:
        new = rng.permutation(np.concatenate(new)); taken[new] = True; order.append(new)
    r *= .86
i = np.concatenate(order)[:count]
# Light from above and the left models the skin; edges and creases shine on their own.
sun = np.clip(n @ (np.array([-.55, .55, .63])), 0, 1)
w = .55 + .40 * bend
skin = (.26 + .46 * sun ** 1.5) * (1 - .55 * hollow) + .34 * ridge * (1 - eyes) + .40 * brow * ridge
w = w * (1 - face) + face * np.maximum(skin, .72 * line)
# The upper lid carries the look, the lower one is only hinted at.
lid = np.where(q[:, 0] < 0, q[:, 1] - EYES[0][1], q[:, 1] - EYES[1][1]); lid = .40 + .32 * ramp(lid, -.03, .04)
w = w * (1 - eyes) + eyes * np.maximum(.7 * np.minimum(w, .5), lid * line)
# What lies behind the face, and the ears beside it, must not disturb it.
# The neck fades out towards its cut.
w *= 1 - .85 * ramp(-.80 - q[:, 1], 0, .32)
w *= 1 - .60 * ramp(-q[:, 2], .0, .35) * ramp(.40 - q[:, 1], 0, .2) * (q[:, 1] > -.80)
w *= 1 - .72 * ramp(.45 - q[:, 2], 0, .15) * ramp(np.abs(q[:, 0]), .38, .50) * ramp(.34 - q[:, 1], 0, .15) * (q[:, 1] > -.75) * (q[:, 0] < 0)
o = np.zeros(len(i), dtype=[("p", "<i2", 3), ("n", "i1", 3), ("w", "u1")])
o["p"] = np.round((q[i] + [0, .02, 0]) * 16000).clip(-32767, 32767); o["n"] = np.round(n[i] * 127); o["w"] = np.round(np.clip(w[i], 0, 1) * 255); o.tofile(sys.argv[2])
print(len(i), q.min(0).round(2), q.max(0).round(2), "steps", [len(x) for x in order])
