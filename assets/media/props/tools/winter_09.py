"""finish.py: winter props -> ../out/winter/. Props: alpha<200 cleared (floor shadows), crop, palette <=48 (no dither).
Lights: the swag plus its mirror = one seamless tile (both ends meet at the same height). Windows: the snowy skies
painted into the day window's four panes (pixels that differ between window_day and window_night), as window_night was."""
import numpy as np
from PIL import Image
P = 'assets/media/props/'
def clean(im, cut=200):
    im = im.convert('RGBA'); a = np.array(im); a[..., 3] = np.where(a[..., 3] >= cut, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return im.crop(im.getbbox())
def pal(im, n=48):
    a = im.getchannel('A'); q = im.convert('RGB').quantize(n, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a); return q
def save(im, name): im = pal(im); im.save(f'../out/winter/{name}.png'); print(name, im.size)
save(clean(Image.open('raw/cocoa-s3.png')), 'cocoa')
save(clean(Image.open('raw/fir-jar-s2.png')), 'fir_jar')
save(clean(Image.open('raw/fir-lying-s1.png')), 'fir_sprig')
# lights: one swag cut between two columns where the wire is at the same height going the same way (x 44 and x 126,
# both y 12 rising), so tiles join without a kink; alpha >= 128 (thin wire), rows cropped to the strip
a = np.array(Image.open('raw/lights-s2.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 128, 255, 0); a[a[..., 3] == 0] = 0
# the bulb at x 47-50 sits 3 px after the one at the cut's other end (x 123-125): in a row of tiles they doubled up;
# that bulb comes off, the wire runs on through (y 11 at x 46-49, y 10 at x 50-51)
wire = a[11, 46].copy()
for x in range(46, 52):
    a[:, x] = 0; a[11 if x < 50 else 10, x] = wire
t = Image.fromarray(a[:, 44:126]); bb = t.getbbox(); t = t.crop((0, bb[1], t.width, bb[3]))
save(t, 'fairy_lights_tile')
# windows
day = np.array(Image.open(P + 'window_day.png').convert('RGBA')); night = np.array(Image.open(P + 'window_night.png').convert('RGBA'))
pane = (np.abs(day.astype(int) - night.astype(int)).sum(2) > 30) & (day[..., 3] > 0)
ys, xs = np.nonzero(pane); x0, y0, x1, y1 = xs.min(), ys.min(), xs.max(), ys.max()
for sky, name in (('raw/sky-snowday-s1.png', 'window_snow_day'), ('raw/sky-snownight-s2.png', 'window_snow_night')):
    s = np.array(Image.open(sky).convert('RGB').resize((x1 - x0 + 1, y1 - y0 + 1), Image.NEAREST)).astype(int)
    if 'day' in name:  # The pale sky glared as a white block; sky (not flakes/snow) darker and greyer-blue
        sk = s.min(2) < 236
        s[sk] = (s[sk] * np.array([0.70, 0.76, 0.84])).astype(int)
    s = s.astype(np.uint8)
    o = day.copy()
    for y, x in zip(ys, xs): o[y, x, :3] = s[y - y0, x - x0]
    Image.fromarray(o).save(f'../out/winter/{name}.png'); print(name, o.shape, 'panes', (x0, y0, x1 - x0 + 1, y1 - y0 + 1), len(xs))
# fir_jar: the generated floor shadow left two pinkish specks either side of the jar's foot: clear the bottom rows
# outside the jar's own width (taken from the row three above the bottom)
j = np.array(Image.open('../out/winter/fir_jar.png')); h = j.shape[0]
xs = np.nonzero(j[h - 4, :, 3])[0]
for y in (h - 2, h - 1): j[y, :xs.min(), 3] = 0; j[y, xs.max() + 1:, 3] = 0
j[j[..., 3] == 0] = 0; im = Image.fromarray(j); im.crop(im.getbbox()).save('../out/winter/fir_jar.png'); print('fir_jar fixed', im.crop(im.getbbox()).size)
# cocoa: the steam (rows 0-4, pure white) read as a candle wick at 640x480: a softer warm grey, its two
# lowest pixels (touching the cream) one step lighter so the wisp fades upward
c = np.array(Image.open('../out/winter/cocoa.png'))
for y in range(5):
    for x in range(c.shape[1]):
        if c[y, x, 3] and c[y, x, :3].min() > 220: c[y, x, :3] = (214, 200, 192) if y >= 3 else (178, 164, 160)
Image.fromarray(c).save('../out/winter/cocoa.png'); print('cocoa steam softened')
