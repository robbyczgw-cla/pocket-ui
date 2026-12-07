"""finish2.py (open manual, 03.12.): PixelLab create-image-pixflux seed 2, 128x96, view "high top-down": "a small open
game instruction booklet lying flat seen from above, two pages spread, rows of thin grey lines like text and a small
picture box on each page, staples in the middle fold, warm off-white paper". Cut: alpha >= 200, only the largest
connected piece kept (the generator also scribbled pseudo-lettering under the booklet), crop, palette <= 48. The two
picture boxes are found (the flat light-grey rectangles) and written to manual_open.json for screenshots at run time."""
import json
import numpy as np
from collections import deque
from PIL import Image
a = np.array(Image.open('raw/open-booklet-s2.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0)
H, W = a.shape[:2]; lab = np.zeros((H, W), int); best = (0, 0)
for y in range(H):
    for x in range(W):
        if a[y, x, 3] and not lab[y, x]:
            n = best[1] + 1 if False else lab.max() + 1; q = deque([(y, x)]); lab[y, x] = n; c = 0
            while q:
                cy, cx = q.popleft(); c += 1
                for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                    ny, nx = cy + dy, cx + dx
                    if 0 <= ny < H and 0 <= nx < W and a[ny, nx, 3] and not lab[ny, nx]: lab[ny, nx] = n; q.append((ny, nx))
            if c > best[0]: best = (c, n)
a[lab != best[1]] = 0
im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al); q.save('../out/manual/manual_open.png')
print('manual_open', q.size)
# the paper's glaring white (253) -> warm off-white, the faint lines/boxes (245) one step darker warm grey so they read;
# picture boxes: the 15 x 12 outlined squares at (12, 6) and (55, 6) (their insides 13 x 10 at (13, 7) and (56, 7))
b = np.array(Image.open('../out/manual/manual_open.png').convert('RGBA')).astype(int)
paper = (b[..., :3] == 253).all(2); lines = (b[..., :3] == [245, 246, 245]).all(2)
b[paper, :3] = [246, 239, 222]; b[lines, :3] = [214, 204, 186]
Image.fromarray(b.astype(np.uint8)).save('../out/manual/manual_open.png')
json.dump({'size': [b.shape[1], b.shape[0]], 'pictures': [[13, 7, 13, 10], [56, 7, 13, 10]],
           'note': 'pictures = the insides of the two outlined boxes (x, y, w, h): a screenshot or the title screen can go there'},
          open('../out/manual/manual_open.json', 'w'), indent=1)
print('toned')
# The three bulky binder rings in the fold -> the plain fold (each ring's rows take the fold's own pattern
# from a ring-free row), two small staples (2 x 1 px dark) at a third and two thirds; the pink cover edge -> dark brown
c = np.array(Image.open('../out/manual/manual_open.png').convert('RGBA')).astype(int); H, W = c.shape[:2]
x0, x1 = W // 2 - 6, W // 2 + 6
plain_row = c[18, x0:x1].copy()
for r0, r1 in ((7, 10), (25, 28), (43, 46)):
    for y in range(r0, r1 + 1): c[y, x0:x1] = plain_row
cx = int(np.argmin(np.abs(np.arange(x0, x1) - W // 2))) + x0
for y in (H // 3, 2 * H // 3):
    c[y, cx - 1:cx + 1, :3] = [96, 92, 88]; c[y + 1, cx - 1:cx + 1, :3] = [150, 146, 140]
pink = (c[..., 3] > 0) & (c[..., 0] > c[..., 1] + 40) & (c[..., 2] > c[..., 1] + 10)
c[pink, :3] = [92, 62, 48]
Image.fromarray(c.astype(np.uint8)).save('../out/manual/manual_open.png'); print('rings -> staples, edge brown')
