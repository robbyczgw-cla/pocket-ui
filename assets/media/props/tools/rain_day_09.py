"""rain_day.py (the first rainy day window read as scratches): the cloudy sky of seed 1 (no skyline),
darkened to rain grey, with even thin diagonal streaks (every 8th diagonal, 4 px pieces, staggered) in all four panes, as
the night window's rain reads; painted into window_day.png's panes like the others. No PixelLab call."""
import numpy as np
from PIL import Image
P = 'assets/media/props/'
day = np.array(Image.open(P + 'window_day.png').convert('RGBA')).astype(int); night = np.array(Image.open(P + 'window_night.png').convert('RGBA')).astype(int)
pane = (np.abs(day - night)[..., :3].sum(2) > 30) & (day[..., 3] > 0)
ys, xs = np.nonzero(pane); x0, y0, x1, y1 = xs.min(), ys.min(), xs.max(), ys.max()
sky = np.array(Image.open('b2/raw/sky-rainday-s1.png').convert('RGB').resize((x1 - x0 + 1, y1 - y0 + 1), Image.NEAREST)).astype(float)
sky = sky * np.array([0.62, 0.66, 0.72])
o = day.copy()
for y, x in zip(ys, xs): o[y, x, :3] = sky[y - y0, x - x0]
for y, x in zip(ys, xs):
    d = (x + y) % 8; seg = ((y + 3 * ((x + y) // 8)) // 4) % 3   # 4-px pieces along each '/' diagonal, staggered
    if d == 0 and seg == 0: o[y, x, :3] = (176, 190, 204)
Image.fromarray(o.astype(np.uint8)).save('out/b8/window_rain_day.png'); print('ok')
