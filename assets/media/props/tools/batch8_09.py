"""finish.py (block D, 04.12.): props cut as before (alpha < 200 cleared, largest piece, crop, palette <= 48). The awake
cat (cat_awake_<coat>.png) also in grey and black, recoloured from the tabby as the sleeping cat's coats."""
import colorsys
import numpy as np
from collections import deque
from PIL import Image
PICK = dict(candle_jar=1, cassettes=6, cat_awake=8, magazines=5, mini_tree=2, remote=6)
NAME = dict(candle_jar='candle', cat_awake='cat_awake_tabby')
def biggest(a):
    H, W = a.shape[:2]; lab = np.zeros((H, W), int); n = 0; best = (0, 0)
    for y in range(H):
        for x in range(W):
            if a[y, x, 3] and not lab[y, x]:
                n += 1; q = deque([(y, x)]); lab[y, x] = n; c = 0
                while q:
                    cy, cx = q.popleft(); c += 1
                    for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)):
                        ny, nx = cy + dy, cx + dx
                        if 0 <= ny < H and 0 <= nx < W and a[ny, nx, 3] and not lab[ny, nx]: lab[ny, nx] = n; q.append((ny, nx))
                if c > best[0]: best = (c, n)
    a[lab != best[1]] = 0; return a
for k, s in PICK.items():
    a = np.array(Image.open(f'raw/{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a = biggest(a)
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b8/{NAME.get(k, k)}.png'); print(NAME.get(k, k), q.size)
t = np.array(Image.open('../out/b8/cat_awake_tabby.png').convert('RGBA'))
for coat in ('grey', 'black'):
    g = t.copy()
    for y in range(g.shape[0]):
        for x in range(g.shape[1]):
            if not g[y, x, 3]: continue
            h, s, v = colorsys.rgb_to_hsv(*(g[y, x, :3] / 255))
            if 15 / 360 <= h <= 50 / 360 and s > 0.25:
                c = colorsys.hsv_to_rgb(0.6, 0.08, min(1, v * 0.82)) if coat == 'grey' else colorsys.hsv_to_rgb(0.7, 0.12, v * 0.32)
                g[y, x, :3] = [round(c[0] * 255), round(c[1] * 255), round(c[2] * 255)]
    Image.fromarray(g).save(f'../out/b8/cat_awake_{coat}.png')
print('coats done')
