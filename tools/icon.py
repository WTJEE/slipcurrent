"""Draws the app icon: a current of light on black. Writes assets/icon.png and assets/icon.ico.

    python tools/icon.py            needs numpy and Pillow
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

BLUE, PALE = np.array([0.16, 0.50, 1.0]), np.array([0.86, 0.95, 1.0])


def draw(size):
    n = max(512, size * 4) if size < 256 else size * 2
    y, x = np.mgrid[0:n, 0:n] / (n - 1) * 2 - 1
    # A square whose corners are round without a visible start of the curve.
    edge = (np.abs(x) ** 5 + np.abs(y) ** 5) ** 0.2
    mask = np.clip((0.94 - edge) * n / 2 + 0.5, 0, 1)
    img = np.array([0.020, 0.026, 0.040]) + np.clip(0.5 - y * 0.5, 0, 1)[..., None] ** 2 * np.array([0.030, 0.042, 0.068])
    img = img + np.exp(-((x * 0.9) ** 2 + (y * 1.7) ** 2) * 2.6)[..., None] * np.array([0.0, 0.050, 0.150])
    # Strands cross in the middle and meet at both ends. Small icons get few and thick ones.
    few = size <= 48
    count, thick = (2, 0.105 if size <= 24 else 0.080) if few else (7, 0.013)
    light = np.zeros((n, n))
    glow = np.zeros((n, n))
    ends = np.clip(1 - (np.abs(x) / 0.76) ** 2, 0, 1)
    for i in range(count):
        k = i / (count - 1) * 2 - 1
        high = 0.45 * (0.85 if few else k)
        if few:
            high *= 1 if i else -1
        mid = np.sin(x * 4.0 + 0.0) * high * ends ** 0.8 + 0.05 * np.sin(x * 2.0) * ends
        slope = np.gradient(mid, axis=1) * (n - 1) / 2
        d = np.abs(y - mid) / np.sqrt(1 + slope**2)
        w = thick * (0.35 + 0.65 * ends**0.5) * (1.0 if few else 0.75 + 0.9 * abs(k))
        strong = (1.0 if i else 0.50) if few else 0.42 + 0.58 * abs(k)
        inside = (np.abs(x) < 0.76) * 1.0
        light = np.maximum(light, np.clip((w - d) * n / 5 + 0.5, 0, 1) * strong * inside)
        glow += np.exp(-((d / (w * 3.2 if few else 0.060)) ** 1.3)) * strong * ends * (0.30 if few else 0.22)
    if not few:
        # Dust along the current.
        rng = np.random.default_rng(4)
        for _ in range(420):
            u = rng.uniform(-0.74, 0.74)
            e = max(0.0, 1 - (u / 0.76) ** 2)
            v = np.sin(u * 4.0) * 0.45 * rng.uniform(-1.25, 1.25) * e**0.8 + 0.05 * np.sin(u * 2.0) * e
            r = rng.uniform(0.0022, 0.0062) * (1.6 if size < 128 else 1.0)
            cx, cy = (u + 1) / 2 * (n - 1), (v + 1) / 2 * (n - 1)
            q = int(r * n * 2) + 2
            a, b = max(0, int(cy) - q), max(0, int(cx) - q)
            yy, xx = np.mgrid[a : a + 2 * q, b : b + 2 * q]
            spot = np.exp(-(((xx - cx) ** 2 + (yy - cy) ** 2) / (r * n / 2) ** 2)) * rng.uniform(0.3, 1.0)
            part = light[a : a + 2 * q, b : b + 2 * q]
            np.maximum(part, spot[: part.shape[0], : part.shape[1]], out=part)
    heat = np.clip(1 - np.abs(x + 0.05) / 0.62, 0, 1) ** 1.2 * (0.55 if few else 0.80)
    tone = BLUE + (PALE - BLUE) * (heat * light)[..., None]
    img = img + BLUE * np.clip(glow, 0, 1)[..., None] * 0.75
    img = img * (1 - light[..., None]) + tone * light[..., None]
    # A thin line of light along the upper edge.
    rim = np.clip(1 - np.abs(edge - 0.925) * n / 2 / max(1.0, n / 300), 0, 1) * np.clip(0.15 - y * 0.5, 0, 1)
    img = img + rim[..., None] * np.array([0.13, 0.20, 0.34])
    rgba = np.dstack([np.clip(img, 0, 1), mask])
    rgba[..., :3] *= mask[..., None]
    small = Image.fromarray((rgba * 255 + 0.5).astype(np.uint8), "RGBA")
    small = np.asarray(small.resize((size, size), Image.Resampling.BOX), float)
    a = small[..., 3:]
    small[..., :3] = np.where(a > 0, small[..., :3] * 255 / np.maximum(a, 1), 0)
    return Image.fromarray(np.clip(small + 0.5, 0, 255).astype(np.uint8), "RGBA")


if __name__ == "__main__":
    out = Path(sys.argv[1] if len(sys.argv) > 1 else "assets")
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    all_ = [draw(s) for s in sizes]
    all_[-1].save(out / "icon.ico", sizes=[(s, s) for s in sizes], append_images=all_[:-1])
    draw(512).save(out / "icon.png")
