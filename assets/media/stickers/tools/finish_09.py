"""finish.py: stickers -> ../out/stickers/ (alpha clean as assets/media/stickers/tools/finish.py, crop, palette <=48).
price: as generated (plain area for a price drawn in code). rental: a generic barcode (vertical bars) painted into the
right end of the blue band. coop: the generated pad plus a second copy of it, behind and up-left in a lighter teal-white,
so it reads two players (not the single-pad playing sticker). nextup: a small arrow in the note's dark ochre."""
import json
import numpy as np
from PIL import Image
def clean(im):
    a = np.array(im.convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return im.crop(im.getbbox())
def pal(im, n=48):
    a = im.getchannel('A'); q = im.convert('RGB').quantize(n, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a); return q
meta = {}
def save(im, name, **m):
    im = pal(im); im.save(f'../out/stickers/{name}.png'); meta[name] = dict(size=list(im.size), **m); print(name, im.size)
# price
p = clean(Image.open('raw/price-s2.png')); save(p, 'price', note='plain orange area for a price drawn in code')
# rental: barcode
r = np.array(clean(Image.open("raw/rental-s1.png"))).astype(int); h, w = r.shape[:2]
# blue band rows: find rows where middle column is blue
blue = [y for y in range(h) if r[y, w // 2, 2] > r[y, w // 2, 0] + 40 and r[y, w // 2, 3]]
y0, y1 = blue[0] + 2, blue[-1] - 2
bx1 = w - 6; bx0 = bx1 - 13
bars = [1,0,1,1,0,1,0,0,1,1,1,0,1]
for i, b in enumerate(bars):
    for y in range(y0, y1 + 1):
        r[y, bx0 + i, :3] = (20, 20, 28) if b else (236, 236, 228)
for y in (y0 - 1, y1 + 1):
    r[y, bx0 - 1:bx1 + 1, :3] = (236, 236, 228)
r[y0 - 1:y1 + 2, bx0 - 1, :3] = (236, 236, 228); r[y0 - 1:y1 + 2, bx1, :3] = (236, 236, 228)
save(Image.fromarray(r.astype(np.uint8)), "rental", plain_rect=[4, int(y0), int(bx0 - 6), int(y1 - y0 + 1)], note='plain blue band left of the barcode for a short word drawn in code')
# coop
c = np.array(clean(Image.open('raw/coop-s2.png'))); h, w = c.shape[:2]
# drop the stray die-cut fleck in the bottom-left corner (outside the circle)
yy, xx = np.mgrid[0:h, 0:w]; cx, cy = (w - 1) / 2, (h - 1) / 2; R = min(w, h) / 2 + 0.5
c[((xx - cx) ** 2 + (yy - cy) ** 2) > R * R] = 0
white = (c[..., :3].min(2) > 200) & (((xx - cx) ** 2 + (yy - cy) ** 2) < (R - 4) ** 2)
dark = (c[..., :3].max(2) < 60) & (((xx - cx) ** 2 + (yy - cy) ** 2) < (R - 4) ** 2)
pad = white | dark
ys, xs = np.nonzero(pad); px0, py0, px1, py1 = xs.min(), ys.min(), xs.max(), ys.max()
src = c.copy(); dx, dy = -3, -3
out = c.copy()
# erase pad, then paint the back pad (lighter teal-white) and the front pad (as generated) shifted down-right
bg = np.median(c[(((xx - cx) ** 2 + (yy - cy) ** 2) < (R - 3) ** 2) & ~pad & (c[..., 3] > 0)][:, :3], axis=0)
for y, x in zip(ys, xs): out[y, x, :3] = bg
for y, x in zip(ys, xs):
    if white[y, x]: out[y + dy, x + dx, :3] = (190, 226, 224)
    elif dark[y, x]: out[y + dy, x + dx, :3] = (54, 96, 102)
for y, x in zip(ys, xs):
    ty, tx = y + 2, x + 2
    if ((tx - cx) ** 2 + (ty - cy) ** 2) < (R - 2.5) ** 2: out[ty, tx, :3] = src[y, x, :3]
save(Image.fromarray(out), 'coop')
# next up: arrow
n = np.array(clean(Image.open('raw/nextup-s2.png'))); h, w = n.shape[:2]
ar = (150, 110, 40); ax, ay = w // 2 - 4, h // 2
for i in range(6): n[ay, ax + i, :3] = ar; n[ay - 1, ax + i, :3] = ar
for k in range(4):
    for y in range(ay - 1 - (3 - k), ay + (3 - k) + 1): n[y, ax + 6 + k, :3] = ar
save(Image.fromarray(n), 'nextup')
json.dump(meta, open('../out/stickers/stickers-09.json', 'w'), indent=1)
# coop: the dotted white fringe -> one solid 1-px white die-cut ring on a clean circle
c = np.array(Image.open('../out/stickers/coop.png').convert('RGBA')).astype(int); h, w = c.shape[:2]
yy, xx = np.mgrid[0:h, 0:w]; cx, cy = (w - 1) / 2, (h - 1) / 2; R = min(w, h) / 2
d = np.sqrt((xx - cx) ** 2 + (yy - cy) ** 2)
c[d > R] = 0
ring = (d <= R) & (d > R - 1.3)
c[ring] = [244, 240, 228, 255]
inner = (d <= R - 1.3) & (c[..., 3] == 0)
c[inner] = [100, 168, 172, 255]
Image.fromarray(c.astype(np.uint8)).save('../out/stickers/coop.png'); print('coop ring closed')
# and the light specks just inside that ring (the old fringe) take the circle's edge teal
c = np.array(Image.open('../out/stickers/coop.png').convert('RGBA')).astype(int)
band = (d <= R - 1.3) & (d > R - 3.2) & (c[..., :3].min(2) > 150)
c[band] = [92, 160, 166, 255]
Image.fromarray(c.astype(np.uint8)).save('../out/stickers/coop.png')
