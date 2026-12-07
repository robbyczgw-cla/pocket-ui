"""fix.py (block A): bunny's white fur to warm cream; cat bookend: the black cat lifted to warm anthracite,
the cool violet L recoloured to the existing bookend's warm dark brown; banker's lamp: the mint shade to a deep warm
bottle green (value kept, hue 0.38, saturation lower)."""
import colorsys
import numpy as np
from PIL import Image
def each(p, fn):
    a = np.array(Image.open(p).convert('RGBA')).astype(int)
    for y in range(a.shape[0]):
        for x in range(a.shape[1]):
            if a[y, x, 3]:
                h, s, v = colorsys.rgb_to_hsv(*(a[y, x, :3] / 255)); r = fn(h, s, v)
                if r: a[y, x, :3] = [round(c * 255) for c in colorsys.hsv_to_rgb(*r)]
    Image.fromarray(a.astype(np.uint8)).save(p); print('fixed', p)
each('out/b6/figure_bunny.png', lambda h, s, v: (0.09, max(s, 0.10), v * 0.92) if v > 0.85 and s < 0.15 else None)
def cat(h, s, v):
    if 0.6 <= h <= 0.9 and s > 0.15: return (0.05, min(0.45, s), min(1, v * 0.9 + 0.04))   # violet L -> warm brown
    if v < 0.35: return (0.07, 0.12, v * 1.35 + 0.08)                                       # black cat -> warm anthracite
each('out/b6/bookend_cat.png', cat)
each('out/b6/lamp_banker.png', lambda h, s, v: (0.38, s * 0.8, v * 0.78) if 0.3 <= h <= 0.5 and s > 0.2 else None)
