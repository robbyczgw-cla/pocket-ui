"""prep.py: photos -> prep/<name>.png (RGBA). Logo/lettering boxes (given in a 310x300 thumbnail's pixels) painted over
with a straight blend between the box's edge colours (row and column blends averaged) + a light blur, as
assets/media/power/tools/prep.py; background = near-white pixels flooded from the border -> transparent; cropped,
padded to the object's size + margin. Also writes prep/<name>-check.jpg to look at the paint-outs."""
import sys
import numpy as np
from PIL import Image, ImageFilter
from collections import deque
J = {  # name: (photo, [boxes in thumbnail px (x0,y0,x1,y1)], fill or None)
 'rumble':   ('rumble',   [(46, 114, 126, 182, None), (138, 36, 208, 70, None)]),
 'gbcam':    ('gbcam',    [(30, 86, 112, 116, 'red'), (12, 204, 147, 248, None)]),
 'pad-snes': ('pad-snes', [(100, 28, 184, 54, None), (106, 103, 178, 119, None)]),
 'pad-n64':  ('pad-n64',  [(117, 32, 190, 58, None)]),
 'pad-md':   ('pad-md',   [(148, 49, 194, 71, None), (136, 82, 172, 97, None)]),
 'vmu':      ('vmu',      [(28, 54, 164, 86, None), (92, 178, 152, 194, None), (102, 228, 116, 240, None), (138, 222, 154, 234, None)]),
 'memcard':  ('memcard-ps1', [(108, 48, 228, 128, None), (40, 130, 120, 185, None)]),
 'link':     ('link',     []),
}
def blend(a, x0, y0, x1, y1):
    a = a.astype(float); p = a[y0:y1, x0:x1].copy(); h, w = p.shape[:2]
    L, R, T, B = a[y0:y1, x0 - 1], a[y0:y1, x1], a[y0 - 1, x0:x1], a[y1, x0:x1]
    u = (np.arange(w) + 1) / (w + 1); v = (np.arange(h) + 1) / (h + 1)
    row = L[:, None] * (1 - u)[None, :, None] + R[:, None] * u[None, :, None]
    col = T[None, :] * (1 - v)[:, None, None] + B[None, :] * v[:, None, None]
    return ((row + col) / 2).astype(np.uint8)
names = sys.argv[1:] or list(J)
for n in names:
    ph, boxes = J[n]
    im = Image.open(f'photos/{ph}.jpg').convert('RGB'); W, H = im.size
    s = min(310 / W, 300 / H)
    a = np.array(im)
    for (x0, y0, x1, y1, fill) in boxes:
        X0, Y0, X1, Y1 = int(x0 / s), int(y0 / s), int(x1 / s), int(y1 / s)
        if fill == 'red':  # a plain label: the median of the box's red pixels (its lettering is white/black)
            p = a[Y0:Y1, X0:X1].reshape(-1, 3).astype(int); red = p[(p[:, 0] > p[:, 1] + 60) & (p[:, 0] > 120)]
            a[Y0:Y1, X0:X1] = np.median(red, 0).astype(np.uint8); continue
        a[Y0:Y1, X0:X1] = blend(a, X0, Y0, X1, Y1)
        pat = Image.fromarray(a[Y0 - 4:Y1 + 4, X0 - 4:X1 + 4]).filter(ImageFilter.GaussianBlur(6))
        a[Y0:Y1, X0:X1] = np.array(pat)[4:-4, 4:-4]
    # background: near-white, flood from the border
    bgm = (a.min(2) > (247 if n == 'vmu' else 225))
    seen = np.zeros((H, W), bool); q = deque()
    for x in range(W):
        for y in (0, H - 1):
            if bgm[y, x]: seen[y, x] = True; q.append((y, x))
    for y in range(H):
        for x in (0, W - 1):
            if bgm[y, x] and not seen[y, x]: seen[y, x] = True; q.append((y, x))
    while q:
        y, x = q.popleft()
        for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            ny, nx = y + dy, x + dx
            if 0 <= ny < H and 0 <= nx < W and not seen[ny, nx] and bgm[ny, nx]: seen[ny, nx] = True; q.append((ny, nx))
    if n == 'link': seen |= bgm  # the loop's inside is background too
    alpha = np.where(seen, 0, 255).astype(np.uint8)
    out = Image.fromarray(np.dstack([a, alpha])); al = Image.fromarray(alpha).filter(ImageFilter.MinFilter(3)); out.putalpha(al)
    out = out.crop(out.getbbox())
    out.save(f'prep/{n}.png')
    c = Image.new('RGB', out.size, (120, 120, 120)); c.paste(out, (0, 0), out); c.thumbnail((640, 640)); c.save(f'prep/{n}-check.jpg', quality=75)
    print(n, out.size)
