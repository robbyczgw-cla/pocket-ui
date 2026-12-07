"""b23fix.py (batch 2/3): floor residue off (light, low-saturation pixels joined to the bottom row, outside
the object's own colours), dark outlines where missing, tones; trophies bronze/silver/platinum recoloured from the
existing gold trophy.png (same silhouette and base); rain skies darker with fine diagonal streaks."""
import colorsys
import numpy as np
from collections import deque
from PIL import Image
P = 'assets/media/props/'
def load(p): return np.array(Image.open(p).convert('RGBA')).astype(int)
def save(a, p):
    im = Image.fromarray(a.astype(np.uint8)); im = im.crop(im.getbbox()); im.save(p); print(p, im.size)
def sat(c): return colorsys.rgb_to_hsv(*(np.array(c[:3]) / 255))[1]
def floor_off(a, rows=4):
    """light low-sat pixels connected to the bottom rows (shadow / floor disc left by the generator) -> transparent"""
    H, W = a.shape[:2]
    bad = lambda y, x: a[y, x, 3] and a[y, x, :3].mean() > 120 and sat(a[y, x]) < 0.35
    q = deque((y, x) for y in range(H - rows, H) for x in range(W) if bad(y, x)); seen = set(q)
    while q:
        y, x = q.popleft(); a[y, x] = 0
        for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            n = (y + dy, x + dx)
            if H - rows - 1 <= n[0] < H and 0 <= n[1] < W and n not in seen and bad(*n): seen.add(n); q.append(n)
    return a
def outline(a, col=(40, 30, 32)):
    A = a[..., 3] > 0; o = ~A
    g = o.copy(); g[1:] |= o[:-1]; g[:-1] |= o[1:]; g[:, 1:] |= o[:, :-1]; g[:, :-1] |= o[:, 1:]
    ring = A & g; ring[0] |= A[0]; ring[-1] |= A[-1]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
    m = ring & (a[..., :3].mean(2) > 70); a[m, :3] = col; return a
B2, B3 = 'out/b2/', 'out/b3/'
v = load(B2 + 'plant_vine.png'); H = v.shape[0]   # the beige fleck right of the pot's foot (not joined to the bottom)
for y in range(H - 6, H):
    for x in range(v.shape[1]):
        if v[y, x, 3] and v[y, x, :3].mean() > 125 and sat(v[y, x]) < 0.4 and x > v.shape[1] * 0.6: v[y, x] = 0
save(v, B2 + 'plant_vine.png')
for n in ('alarm_clock', 'plant_vine', 'plant_bonsai'):
    save(floor_off(load(B2 + n + '.png')), B2 + n + '.png')
c = floor_off(load(B2 + 'cactus_bloom.png'))
w = (c[..., :3].min(2) > 200) & (c[..., 3] > 0); c[w, :3] = (c[w, :3] * [0.93, 0.89, 0.84]).astype(int); save(c, B2 + 'cactus_bloom.png')
save(outline(load(B2 + 'lamp_moon.png')), B2 + 'lamp_moon.png')
s = floor_off(load(B2 + 'lamp_salt.png'), 3)
for y in range(s.shape[0]):
    for x in range(s.shape[1]):
        if s[y, x, 3]:
            h, sa, v = colorsys.rgb_to_hsv(*(s[y, x, :3] / 255))
            if (h > 0.85 or h < 0.03) and sa > 0.2:   # pink -> warm amber/peach, value kept
                r = colorsys.hsv_to_rgb(0.07, min(1, sa * 0.9), v); s[y, x, :3] = [round(t * 255) for t in r]
save(outline(s), B2 + 'lamp_salt.png')
a = load(B3 + 'figure_astronaut.png'); w = (a[..., :3].min(2) > 200) & (a[..., 3] > 0)
a[w, :3] = (a[w, :3] * [0.88, 0.86, 0.84]).astype(int); save(outline(a), B3 + 'figure_astronaut.png')
# trophies from the gold one: the gold pixels (hue 30-60 deg, sat > 0.3) recoloured, value kept; the wooden base stays
g = load(P + 'trophy.png')
for name, (hh, sm, vm) in {'trophy_bronze': (0.06, 0.95, 0.80), 'trophy_silver': (0.60, 0.08, 0.98), 'trophy_platinum': (0.50, 0.30, 1.04)}.items():
    t = g.copy()
    for y in range(t.shape[0]):
        for x in range(t.shape[1]):
            if not t[y, x, 3]: continue
            h, sa, v = colorsys.rgb_to_hsv(*(t[y, x, :3] / 255))
            if y < t.shape[0] - 8 and 0.0 <= h <= 0.17 and sa > 0.3 and v > 0.3:
                r = colorsys.hsv_to_rgb(hh, min(1, sa * sm), min(1, v * vm)); t[y, x, :3] = [round(q * 255) for q in r]
    save(t, B3 + name + '.png')
# rain: darker sky, fine diagonal streaks (1 px, 3 long, down-left) through every pane
rng = np.random.default_rng(7)
for name, dark, streak in (('window_rain_day', [0.62, 0.66, 0.72], (196, 208, 220)), ('window_rain_night', [1.0, 1.0, 1.0], (120, 140, 170))):
    day = load(P + 'window_day.png'); night = load(P + 'window_night.png'); w = load(B2 + name + '.png')
    pane = (np.abs(day - night)[..., :3].sum(2) > 30) & (day[..., 3] > 0)
    w[pane, :3] = (w[pane, :3] * dark).astype(int)
    ys, xs = np.nonzero(pane)
    for _ in range(26):
        k = rng.integers(len(ys)); y, x = ys[k], xs[k]
        for i in range(3):
            if 0 <= y + i < w.shape[0] and 0 <= x - i < w.shape[1] and pane[y + i, x - i]: w[y + i, x - i, :3] = streak
    Image.fromarray(w.astype(np.uint8)).save(B2 + name + '.png'); print(name)
