"""fix.py (block F): floor residue off succulents, globe and radio (light low-saturation pixels joined to
the bottom rows, as tools/batch23_fix_09.py); the snake plant's white pot toned to warm cream; the wall clock's empty
face (transparent inside the rim) filled warm cream, so the dark hands read."""
import sys
import numpy as np
from collections import deque
from PIL import Image
sys.path.insert(0, '.')
from importlib import util
spec = util.spec_from_file_location('b23', 'b23fix.py')
src = open('b23fix.py').read(); helpers = src[:src.index("B2, B3 = ")]
ns = {}; exec(helpers, ns)
floor_off, load, save = ns['floor_off'], ns['load'], ns['save']
B = 'out/b10/'
for n in ('succulents', 'globe', 'radio'):
    save(floor_off(load(B + n + '.png'), 5), B + n + '.png')
s = load(B + 'snake_plant.png'); w = (s[..., :3].min(2) > 200) & (s[..., 3] > 0); s[w, :3] = (s[w, :3] * [0.93, 0.89, 0.82]).astype(int); save(s, B + 'snake_plant.png')
c = load(B + 'wall_clock.png'); H, W = c.shape[:2]; out = c[..., 3] == 0
seen = np.zeros((H, W), bool); q = deque((y, x) for y in range(H) for x in (0, W - 1) if out[y, x])
q.extend((y, x) for x in range(W) for y in (0, H - 1) if out[y, x])
for y, x in q: seen[y, x] = True
while q:
    y, x = q.popleft()
    for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        ny, nx = y + dy, x + dx
        if 0 <= ny < H and 0 <= nx < W and out[ny, nx] and not seen[ny, nx]: seen[ny, nx] = True; q.append((ny, nx))
hole = out & ~seen
c[hole] = [238, 226, 200, 255]; save(c, B + 'wall_clock.png'); print('clock face px', int(hole.sum()))
g = load(B + 'globe.png'); H, W = g.shape[:2]
for y in range(H - 5, H):
    for x in range(int(W * 0.55), W):
        if g[y, x, 3] and g[y, x, :3].mean() > 140: g[y, x] = 0
save(g, B + 'globe.png')
