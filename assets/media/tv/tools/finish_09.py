"""finish_tv.py <raw.png> <name> <notes>: cut-out (alpha>=128), crop, glass = teal/highlight region flooded from the
middle of the screen plus enclosed holes -> #FF00FF, palette <=47 colours (no dither) on the rest; writes
out/tv/tv-<name>.png and tv-<name>.json (same format as assets/media/tv/tv.json)."""
import json, sys
from collections import deque
from PIL import Image
raw, name, notes = sys.argv[1:4]
im = Image.open(raw).convert('RGBA'); px = im.load()
for y in range(im.height):
    for x in range(im.width):
        r, g, b, a = px[x, y]; px[x, y] = (r, g, b, 255) if a >= 128 else (0, 0, 0, 0)
im = im.crop(im.getbbox()); px = im.load(); W, H = im.size
isg = lambda p: p[3] and ((p[2] > p[0] + 8 and p[1] > p[0] + 5) or min(p[:3]) > 175)
# seed: the glass pixel nearest the middle of the largest teal blob (search outward from 40 % / 45 %)
cx, cy = int(W * float(sys.argv[4]) if len(sys.argv) > 4 else W * 0.42), int(H * 0.42)
seed = min(((x, y) for y in range(H) for x in range(W) if isg(px[x, y])), key=lambda q: (q[0]-cx)**2 + (q[1]-cy)**2)
seen = {seed}; q = deque([seed])
while q:
    x, y = q.popleft()
    for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        n = (x + dx, y + dy)
        if 0 <= n[0] < W and 0 <= n[1] < H and n not in seen and isg(px[n]): seen.add(n); q.append(n)
xs = [p[0] for p in seen]; ys = [p[1] for p in seen]
x0, y0, x1, y1 = min(xs), min(ys), max(xs), max(ys)
# holes: box pixels not reachable from the box edge through non-glass -> glass
out = set()
q = deque((x, y) for x in range(x0, x1 + 1) for y in (y0, y1) if (x, y) not in seen)
q.extend((x, y) for y in range(y0, y1 + 1) for x in (x0, x1) if (x, y) not in seen)
out.update(q)
while q:
    x, y = q.popleft()
    for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        n = (x + dx, y + dy)
        if x0 <= n[0] <= x1 and y0 <= n[1] <= y1 and n not in seen and n not in out: out.add(n); q.append(n)
glass = {(x, y) for x in range(x0, x1 + 1) for y in range(y0, y1 + 1) if (x, y) not in out}
# smooth the glass edge: 3x3 majority, twice (pixel noise along PixelLab's bezel -> a clean rounded shape)
for _ in range(2):
    new = {(x, y) for x in range(x0, x1 + 1) for y in range(y0, y1 + 1)
           if sum((x + i, y + j) in glass for i in (-1, 0, 1) for j in (-1, 0, 1)) >= 5}
    glass = new
# glass pixels given back to the bezel take the darkest non-glass neighbour within 2 px
for (x, y) in [(x, y) for x in range(x0 - 1, x1 + 2) for y in range(y0 - 1, y1 + 2) if (x, y) not in glass and isg(px[x, y])]:
    nb = [px[x + i, y + j] for i in range(-2, 3) for j in range(-2, 3)
          if 0 <= x + i < W and 0 <= y + j < H and not isg(px[x + i, y + j]) and px[x + i, y + j][3]]
    if nb: px[x, y] = min(nb, key=lambda p: sum(p[:3]))
xs = [p[0] for p in glass]; ys = [p[1] for p in glass]
x0, y0, x1, y1 = min(xs), min(ys), max(xs), max(ys)
a = im.getchannel('A')
base = im.convert('RGB').quantize(47, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGB')
bp = base.load()
for p in glass: bp[p] = (255, 0, 255)
base = base.convert('RGBA'); base.putalpha(a)
base.save(f'out/tv/tv-{name}.png')
rect = [x0, y0, x1 - x0 + 1, y1 - y0 + 1]
json.dump({"screen": rect, "size": [W, H], "notes": "screen = bounding rect of the #FF00FF pixels (the curved glass, "
           "rounded corners). " + notes}, open(f'out/tv/tv-{name}.json', 'w'), indent=1)
print(name, [W, H], rect, len(glass))
