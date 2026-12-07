"""finish.py (milestone stickers, 03.12.): cut as ui-art (alpha < 200 cleared, crop, palette <= 48); where the generator
left out the white die-cut border (fifty-games, night-owl, year) a 2-px white border and a 1-px dark outline are added
round the shape, as the existing sticker-*.png have."""
import numpy as np
from PIL import Image
PICK = {'explorer': (2, False), 'fifty-games': (2, True), 'first-game': (2, False), 'marathon': (1, False), 'night-owl': (1, True), 'year': (2, True)}
def grow(m):
    g = m.copy(); g[1:] |= m[:-1]; g[:-1] |= m[1:]; g[:, 1:] |= m[:, :-1]; g[:, :-1] |= m[:, 1:]; return g
for n, (s, border) in PICK.items():
    a = np.array(Image.open(f'raw/{n}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    if border:
        a = np.pad(a, ((4, 4), (4, 4), (0, 0))); A = a[..., 3] > 0
        w = grow(grow(A)) & ~A; o = grow(grow(grow(A))) & ~grow(grow(A))
        a[w] = [244, 240, 228, 255]; a[o] = [40, 30, 32, 255]
    im = Image.fromarray(a); im = im.crop(im.getbbox())
    al = im.getchannel('A'); q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b4/sticker-{n}.png'); print(n, q.size)

# --- second round ---
def ring_out(a):  # 1-px dark outline round the white die-cut border, outside it
    a = np.pad(a, ((1, 1), (1, 1), (0, 0))); A = a[..., 3] > 0; a[grow(A) & ~A] = [40, 30, 32, 255]; return a
def save(a, n):
    im = Image.fromarray(a.astype(np.uint8)); im.crop(im.getbbox()).save(f'../out/b4/sticker-{n}.png'); print('fixed', n)
# explorer: blue stray pixels inside the white border (within 4 px of the outside) -> border white; outer outline
e = np.array(Image.open('../out/b4/sticker-explorer.png').convert('RGBA')).astype(int); A = e[..., 3] > 0
near = ~A
for _ in range(4): near = grow(near)
blue = near & A & (e[..., 2] > e[..., 0] + 30)
e[blue, :3] = [244, 240, 228]; save(ring_out(e), 'explorer')
# marathon: the black steam lines above the mug (rows 0-17) -> a soft warm grey-brown; outer outline
m = np.array(Image.open('../out/b4/sticker-marathon.png').convert('RGBA')).astype(int)
st = np.zeros(m.shape[:2], bool); st[:18] = True
m[st & (m[..., 3] > 0) & (m[..., :3].max(2) < 120), :3] = [150, 128, 116]; save(ring_out(m), 'marathon')
# year: a dark brown inner outline where the box/bow meets the added white border; the pale cream box warmer
y = np.array(Image.open('../out/b4/sticker-year.png').convert('RGBA')).astype(int)
white = (np.abs(y[..., :3] - [244, 240, 228]).sum(2) < 6) & (y[..., 3] > 0)
obj = (y[..., 3] > 0) & ~white & (y[..., :3].mean(2) > 60)
edge = obj & grow(white)
cream = obj & (y[..., :3].min(2) > 170) & (y[..., 0] - y[..., 2] < 80)
y[cream, :3] = (y[cream, :3] * [0.97, 0.88, 0.72]).astype(int)
y[edge, :3] = [74, 44, 36]; save(y, 'year')
