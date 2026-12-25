"""Keeps the head and the neck, centres them and picks the points that say most.
Usage: thin.py POINTS.npz OUT.bin COUNT. Ten bytes a point: place (3 x i16 / 16000),
direction of the surface (3 x i8 / 127), weight (u8 / 255), in random order."""
import numpy as np, sys
z = np.load(sys.argv[1]); p, n, e = (z[k].astype(float) for k in "pne"); rng = np.random.default_rng(2)
top = p[p[:, 1] > .32]
q = (p - [(top[:, 0].min() + top[:, 0].max()) / 2, .31, (top[:, 2].min() + top[:, 2].max()) / 2]) * 7
# The neck ends in a slanted cut; the shoulders go.
axis = np.stack([.10 + 0 * q[:, 0], -.10 + .12 * q[:, 1]], 1)
wide = np.hypot(q[:, 0] - axis[:, 0], q[:, 2] - axis[:, 1])
keep = (q[:, 1] > -.99 - .12 * q[:, 2]) & ((q[:, 1] > -.55) | (wide < .56))
q, n, e = q[keep], n[keep], e[keep]
detail = np.clip((e - .0015) / .03, 0, 1) ** .7
face = (q[:, 2] > .25) & (q[:, 1] > -.72) & (q[:, 1] < .45)
chance = .42 + detail * np.where(face, 3.0, 1.5)
i = np.argsort(-(rng.random(len(q)) ** (1 / chance)))[:int(sys.argv[3])]; i = rng.permutation(i)
o = np.zeros(len(i), dtype=[("p", "<i2", 3), ("n", "i1", 3), ("w", "u1")])
o["p"] = np.round((q[i] + [0, -.12, 0]) * 16000).clip(-32767, 32767); o["n"] = np.round(n[i] * 127)
o["w"] = np.round(np.clip(.55 + detail[i] * np.where(face[i], .45, .30), 0, 1) * 255); o.tofile(sys.argv[2])
print(len(i), q.min(0).round(2), q.max(0).round(2))
