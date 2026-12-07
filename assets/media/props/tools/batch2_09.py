"""finish.py (batch 2, 03.12.): props as the older ones (pixellab-assets.json note): alpha < 200 cleared (floor
shadows), cropped, palette <= 48 without dither. Rain windows painted into window_day's panes as window_night was."""
import numpy as np
from PIL import Image
P = 'assets/media/props/' if __import__('os').path.exists('assets/media/props/window_day.png') else 'assets/media/props/'
PICK = dict(lamp_lava=1, lamp_banker=2, lamp_salt=2, lamp_moon=1, headphones=2, remote=2, magazines=2, cassettes=1,
            alarm_clock=1, bookend_metal=1, bookend_stone=2, bookend_tapes=1, plant_vine=1, plant_bonsai=2, cactus_bloom=2)
def clean(im, cut=200):
    a = np.array(im.convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= cut, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return im.crop(im.getbbox())
def pal(im, n=48):
    a = im.getchannel('A'); q = im.convert('RGB').quantize(n, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a); return q
for k, s in PICK.items():
    im = pal(clean(Image.open(f'raw/{k}-s{s}.png'))); im.save(f'../out/b2/{k}.png'); print(k, im.size)
day = np.array(Image.open(P + 'window_day.png').convert('RGBA')); night = np.array(Image.open(P + 'window_night.png').convert('RGBA'))
pane = (np.abs(day.astype(int) - night.astype(int)).sum(2) > 30) & (day[..., 3] > 0)
ys, xs = np.nonzero(pane); x0, y0, x1, y1 = xs.min(), ys.min(), xs.max(), ys.max()
for sky, name in (('raw/sky-rainday-s2.png', 'window_rain_day'), ('raw/sky-rainnight-s2.png', 'window_rain_night')):
    s = np.array(Image.open(sky).convert('RGB').resize((x1 - x0 + 1, y1 - y0 + 1), Image.NEAREST)); o = day.copy()
    for y, x in zip(ys, xs): o[y, x, :3] = s[y - y0, x - x0]
    Image.fromarray(o).save(f'../out/b2/{name}.png'); print(name)
