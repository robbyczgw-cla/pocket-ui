"""fix_tv.py: every glass becomes a clean rounded rectangle over the same bounding box,
corner radius chosen to keep the glass's pixel count (no 1-px notches, symmetric); bezel pixels uncovered by that take
the darkest non-glass neighbour within 2 px. wood80s: bluish stray pixels round the feet -> the nearest brown.
black90s: the three-dot blot under the screen (x 34-44, y 57-59) painted with the row above; its outer ring lifted to a
dark grey so the set stands off a black wall."""
import json, math, sys
import numpy as np
from PIL import Image
MAG = np.array([255, 0, 255])
for n in sys.argv[1:]:
    p = f'out/tv/tv-{n}.png'; a = np.array(Image.open(p).convert('RGBA')).astype(int); H, W = a.shape[:2]
    g = (a[..., :3] == MAG).all(2) & (a[..., 3] > 0)
    ys, xs = np.nonzero(g); x0, y0, x1, y1 = xs.min(), ys.min(), xs.max(), ys.max(); w, h = x1 - x0 + 1, y1 - y0 + 1
    r = math.sqrt(max(0, (w * h - g.sum()) / (4 - math.pi)))
    yy, xx = np.mgrid[0:H, 0:W]
    cx = np.clip(xx, x0 + r - 0.5, x1 - r + 0.5); cy = np.clip(yy, y0 + r - 0.5, y1 - r + 0.5)
    rr = ((xx - cx) ** 2 + (yy - cy) ** 2 <= r * r) & (xx >= x0) & (xx <= x1) & (yy >= y0) & (yy <= y1)
    old = a.copy()
    for y, x in zip(*np.nonzero(g & ~rr)):
        nb = [old[y + j, x + i] for i in range(-2, 3) for j in range(-2, 3) if 0 <= y + j < H and 0 <= x + i < W and not g[y + j, x + i] and old[y + j, x + i, 3]]
        a[y, x] = min(nb, key=lambda q: q[:3].sum()) if nb else old[y, x]
    a[rr] = [255, 0, 255, 255]
    if n == 'wood80s':
        for y in range(H - 9, H):
            for x in range(W):
                if a[y, x, 3] and a[y, x, 2] > a[y, x, 0]:
                    nb = [a[y, x + d] for d in (-1, 1, -2, 2, -3, 3) if 0 <= x + d < W and a[y, x + d, 3] and a[y, x + d, 0] > a[y, x + d, 2]]
                    if nb: a[y, x] = nb[0]
                    else: a[y, x] = 0
    if n == 'black90s':
        a[57:60, 34:45] = a[56, 34:45][None]
        A = a[..., 3] > 0; out = ~A
        ring = A & (np.roll(out, 1, 0) | np.roll(out, -1, 0) | np.roll(out, 1, 1) | np.roll(out, -1, 1))
        ring[0, :] |= A[0, :]; ring[-1, :] |= A[-1, :]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
        a[ring & (a[..., :3].sum(2) < 150), :3] = [62, 60, 70]
    Image.fromarray(a.astype(np.uint8)).save(p)
    m = (a[..., :3] == MAG).all(2) & (a[..., 3] > 0); ys, xs = np.nonzero(m)
    j = json.load(open(f'out/tv/tv-{n}.json')); j['screen'] = [int(xs.min()), int(ys.min()), int(xs.max() - xs.min() + 1), int(ys.max() - ys.min() + 1)]
    json.dump(j, open(f'out/tv/tv-{n}.json', 'w'), indent=1); print(n, j['screen'], 'r', round(r, 1))
