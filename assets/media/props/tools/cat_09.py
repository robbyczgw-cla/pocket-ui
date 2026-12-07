"""finish.py: raw/tabby-s4.png -> ../out/cat/cat_sleep_<coat>_<frame>.png, 3 breathing frames per coat.
Cut-out as the props (alpha < 200 cleared, crop). Breathing: in the body's columns (right of the head) the upper half of
each column moves up 1 px (frame 2), only the middle half of those columns in frame 1 (the back's highest part first);
frame 0 is the picture as generated. All frames share one canvas (1 px spare on top), bottom row = the TV's top.
Coats: tabby (as generated); grey and black: the orange fur (hue 15-50 deg, saturation > 0.25) recoloured keeping its
value pattern (stripes), white fur, nose, ears' pink and outline unchanged."""
import colorsys
import numpy as np
from PIL import Image
im = Image.open('raw/tabby-s4.png').convert('RGBA'); a = np.array(im)
a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
im = Image.fromarray(a); im = im.crop(im.getbbox()); a = np.array(im)
H, W = a.shape[:2]
base = np.zeros((H + 1, W, 4), np.uint8); base[1:] = a
op = base[..., 3] > 0
tops = [int(np.argmax(op[:, x])) if op[:, x].any() else None for x in range(W)]
bots = [int(H - np.argmax(op[::-1, x])) if op[:, x].any() else None for x in range(W)]
HEAD = int(W * 0.42)      # the head is the left ~40 %
body = [x for x in range(HEAD, W) if tops[x] is not None]
def breathe(cols):
    f = base.copy()
    for x in cols:
        t, b = tops[x], bots[x]; mid = (t + b) // 2
        f[t - 1:mid, x] = base[t:mid + 1, x]     # upper half up one row, the row at mid doubled
    return f
n = len(body); mid_cols = body[n // 4: n - n // 4]
frames = [base, breathe(mid_cols), breathe(body)]
def recolour(f, coat):
    g = f.copy()
    for y in range(g.shape[0]):
        for x in range(W):
            if not g[y, x, 3]: continue
            r, gg, b = g[y, x, :3] / 255; h, s, v = colorsys.rgb_to_hsv(r, gg, b)
            if 15 / 360 <= h <= 50 / 360 and s > 0.25:
                if coat == 'grey': c = colorsys.hsv_to_rgb(0.6, 0.08, min(1, v * 0.82))
                else: c = colorsys.hsv_to_rgb(0.7, 0.12, v * 0.32)
                g[y, x, :3] = [round(c[0] * 255), round(c[1] * 255), round(c[2] * 255)]
    return g
for coat in ('tabby', 'grey', 'black'):
    for i, f in enumerate(frames):
        out = f if coat == 'tabby' else recolour(f, coat)
        Image.fromarray(out).save(f'../out/cat/cat_sleep_{coat}_{i}.png')
print('size', (W, H + 1), 'body cols', body[0], body[-1])
# black coat: the hip's 1-px light stripe (the tabby's flank highlight, x >= 24) -> a muted grey, and the
# back's top two fur rows a step lighter so the cat reads on a black TV
for i in range(3):
    p = f'../out/cat/cat_sleep_black_{i}.png'; g = np.array(Image.open(p)).astype(int)
    for x in range(24, g.shape[1]):
        col = np.nonzero(g[:, x, 3])[0]
        if not len(col): continue
        for y in col:
            if g[y, x, :3].mean() > 120: g[y, x, :3] = (84, 80, 92)
        for y in col[1:3]:
            if g[y, x, :3].max() < 90: g[y, x, :3] = np.minimum(g[y, x, :3] + 22, 255)
    Image.fromarray(g.astype(np.uint8)).save(p)
print('black coat fixed')
