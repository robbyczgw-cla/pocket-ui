"""finish.py (seasons, 04.12.): props cut as before (alpha < 200 cleared, largest piece, crop, palette <= 48); the three
seasonal skies painted into window_day.png's panes as the other windows."""
import sys
import numpy as np
from PIL import Image
sys.path.insert(0, 'assets/media/props/tools')
from batch8_09 import biggest  # noqa: E402  (b8/finish.py's helper; running it again only rewrites its own outputs)
P = 'assets/media/props/'
for k, s in dict(acorns=1, flower_vase=1, lemonade=1, spice_mug=2).items():
    a = np.array(Image.open(f'raw/{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a = biggest(a)
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    name = 'tv_antenna' if k == 'antenna' else k; q.save(f'../out/b9/{name}.png'); print(name, q.size)
day = np.array(Image.open(P + 'window_day.png').convert('RGBA')).astype(int); night = np.array(Image.open(P + 'window_night.png').convert('RGBA')).astype(int)
pane = (np.abs(day - night)[..., :3].sum(2) > 30) & (day[..., 3] > 0)
ys, xs = np.nonzero(pane); x0, y0, x1, y1 = xs.min(), ys.min(), xs.max(), ys.max()
for sky, name in (('raw/sky-autumn-s2.png', 'window_autumn_day'), ('raw/sky-spring-s1.png', 'window_spring_day'), ('raw/sky-fireflies-s2.png', 'window_fireflies_night')):
    s = np.array(Image.open(sky).convert('RGB').resize((x1 - x0 + 1, y1 - y0 + 1), Image.NEAREST)).astype(float)
    if 'autumn' in name:   # The pale turquoise sky glared on the black wall: calmer and warmer
        sk = s.mean(2) > 150; s[sk] = s[sk] * np.array([0.86, 0.80, 0.72])
    s = s.astype(np.uint8); o = day.copy()
    for y, x in zip(ys, xs): o[y, x, :3] = s[y - y0, x - x0]
    Image.fromarray(o.astype(np.uint8)).save(f'../out/b9/{name}.png'); print(name)
# fireflies (read as plain stars): six more 1-px fireflies over the tree line in the lower panes, every
# firefly with a soft 1-px glow (its colour mixed 40 % into the four neighbours)
f = np.array(Image.open('../out/b9/window_fireflies_night.png').convert('RGBA')).astype(int)
FF = np.array([214, 236, 120])
for (fx, fy) in ((12, 30), (19, 34), (27, 29), (33, 33), (11, 37), (36, 27)):
    if pane[fy, fx]: f[fy, fx, :3] = FF
glow = [(y, x) for y, x in zip(ys, xs) if (np.abs(f[y, x, :3] - FF).sum() < 90) or (f[y, x, 1] > 180 and f[y, x, 1] > f[y, x, 2] + 40)]
for y, x in glow:
    for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        ny, nx = y + dy, x + dx
        if pane[ny, nx] and (ny, nx) not in glow: f[ny, nx, :3] = (f[ny, nx, :3] * 0.6 + FF * 0.4).astype(int)
Image.fromarray(f.astype(np.uint8)).save('../out/b9/window_fireflies_night.png'); print('fireflies', len(glow))
