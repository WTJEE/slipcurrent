"""Scatters points over the scan of the head of David (binary STL, z up), and notes which way
the plaster faces at each and how sharply it bends there. `thin.py` picks from them.
Usage: points.py SCAN.stl OUT (writes OUT.npz)"""
import numpy as np, sys
from scipy.spatial import cKDTree
b = open(sys.argv[1], "rb").read(); n = int.from_bytes(b[80:84], "little")
t = np.frombuffer(b, np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")]), n, 84)["v"].astype(float)
key = np.round(t.reshape(-1, 3) * 2000).astype(np.int64); key = (key[:, 0] << 42) | (key[:, 1] << 21) | key[:, 2]
_, first, f = np.unique(key, return_index=True, return_inverse=True); V = t.reshape(-1, 3)[first]; F = f.reshape(-1, 3)
face = np.cross(V[F[:, 1]] - V[F[:, 0]], V[F[:, 2]] - V[F[:, 0]]); area = np.linalg.norm(face, axis=1)
N = np.stack([np.bincount(F.ravel(), np.repeat(face[:, k], 3), len(V)) for k in range(3)], 1); N /= np.linalg.norm(N, axis=1)[:, None] + 1e-12
rng = np.random.default_rng(5); M = 1_200_000
i = rng.choice(len(F), M, p=area / area.sum()); u, v = rng.random(M), rng.random(M); s = u + v > 1; u[s], v[s] = 1 - u[s], 1 - v[s]; w = 1 - u - v
mix = lambda A: A[F[i, 0]] * w[:, None] + A[F[i, 1]] * u[:, None] + A[F[i, 2]] * v[:, None]
p, q = mix(V), mix(N); q /= np.linalg.norm(q, axis=1)[:, None] + 1e-12
_, j = cKDTree(p).query(p, k=24, workers=-1)
bend = 1 - np.linalg.norm(q[j].mean(1), axis=1); sink = ((p[j].mean(1) - p) * q).sum(1)
np.savez(sys.argv[2] + ".npz", p=p.astype("f4"), n=q.astype("f4"), e=bend.astype("f4"), h=sink.astype("f4"))
print(len(V), p.min(0), p.max(0), "bend", np.percentile(bend, [10, 50, 80, 90, 97, 99]).round(4), "sink", np.percentile(sink, [1, 10, 50, 90, 99]).round(3))
