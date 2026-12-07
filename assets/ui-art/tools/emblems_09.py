"""finish.py (shelf emblems, 04.12.): cut as ui-art (alpha < 200 cleared, crop, palette <= 48)."""
import numpy as np
from PIL import Image
for n, s in dict(collection=1, history=2, recent=2, rediscover=1, review=1, series=1).items():
    a = np.array(Image.open(f'raw/{n}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b7/emblem-{n}.png'); print(n, q.size)
# Series and review lacked the emblems' dark outline: their outer ring (where lighter than the outline)
# becomes the dark (40, 30, 32); series' flat book faces get a one-step darker right half for depth
def outline(p, shade=False):
    a = np.array(Image.open(p).convert('RGBA')).astype(int); A = a[..., 3] > 0; o = ~A
    g = o.copy(); g[1:] |= o[:-1]; g[:-1] |= o[1:]; g[:, 1:] |= o[:, :-1]; g[:, :-1] |= o[:, 1:]
    ring = A & g; ring[0] |= A[0]; ring[-1] |= A[-1]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
    if shade:
        for x0, x1 in runs(A):
            mid = (x0 + x1) // 2
            sub = a[:, mid:x1 + 1]; m = sub[..., 3] > 0
            sub[m, :3] = (sub[m, :3] * 0.88).astype(int)
    a[ring & (a[..., :3].mean(2) > 70), :3] = [40, 30, 32]
    Image.fromarray(a.astype(np.uint8)).save(p); print('outlined', p)
def runs(A):
    cols = A.any(0); out = []; x = 0; W = len(cols)
    while x < W:
        if cols[x]:
            s = x
            while x < W and cols[x]: x += 1
            out.append((s, x - 1))
        x += 1
    return out
outline('../out/b7/emblem-series.png', shade=True)
outline('../out/b7/emblem-review.png')
