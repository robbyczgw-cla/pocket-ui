"""fix.py (block D): awake cat: the pink-red specks under the chin (row 16; they read as fangs) take the fur
colour of the pixel above, the icy blue eyes an amber of their own value; the grey coat recoloured again from the fixed
tabby (the black awake coat dropped: it would need a white muzzle drawn in). Mini tree: the two pink-violet blocks at
its foot (outside the pot's own columns, bottom rows) cleared, the violet pot recoloured terracotta."""
import colorsys
import numpy as np
from PIL import Image
def hsv(p): return colorsys.rgb_to_hsv(*(p[:3] / 255))
def rgb(h, s, v): return [round(c * 255) for c in colorsys.hsv_to_rgb(h, s, v)]
a = np.array(Image.open('out/b8/cat_awake_tabby.png').convert('RGBA')).astype(int); H, W = a.shape[:2]
for y in range(14, 18):
    for x in range(W):
        if a[y, x, 3]:
            h, s, v = hsv(a[y, x])
            if (h < 0.03 or h > 0.88) and s > 0.3 and v > 0.4: a[y, x] = a[y - 1, x]
for y in range(H):
    for x in range(W):
        if a[y, x, 3]:
            h, s, v = hsv(a[y, x])
            if 0.45 < h < 0.65 and s > 0.2: a[y, x, :3] = rgb(0.1, 0.75, min(1, v * 0.9))
Image.fromarray(a.astype(np.uint8)).save('out/b8/cat_awake_tabby.png')
g = a.copy()
for y in range(H):
    for x in range(W):
        if g[y, x, 3]:
            h, s, v = hsv(g[y, x])
            if 15 / 360 <= h <= 50 / 360 and s > 0.25: g[y, x, :3] = rgb(0.6, 0.08, min(1, v * 0.82))
Image.fromarray(g.astype(np.uint8)).save('out/b8/cat_awake_grey.png')
t = np.array(Image.open('out/b8/mini_tree.png').convert('RGBA')).astype(int); H, W = t.shape[:2]
pot = [x for x in range(W) if t[H - 4, x, 3]]
for y in range(H - 3, H):
    for x in range(W):
        if t[y, x, 3] and (x < min(pot) or x > max(pot)): t[y, x] = 0
for y in range(H):
    for x in range(W):
        if t[y, x, 3]:
            h, s, v = hsv(t[y, x])
            if 0.72 < h < 0.95 and s > 0.2: t[y, x, :3] = rgb(0.04, min(0.7, s + 0.1), v * 0.95)
im = Image.fromarray(t.astype(np.uint8)); im.crop(im.getbbox()).save('out/b8/mini_tree.png')
print('fixed')
