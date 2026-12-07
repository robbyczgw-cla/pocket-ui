"""finish.py <name> <seed> [out-name]: raw/<name>-s<seed>.png -> ../out/acc/<out-name>.png
Alpha: the prep photo's mask scaled onto the object's box (threshold 50 %) AND pixels that differ from PixelLab's
background (corner colour). Hue fix: each pixel takes the photo's hue + saturation at that place (photo box-averaged to
the output grid) and keeps PixelLab's own value; small saturated features PixelLab kept (buttons) stay as they are when
their hue is far from the averaged photo's. Palette <= 32 colours, cropped."""
import colorsys, json, sys
import numpy as np
from PIL import Image
n, seed = sys.argv[1], sys.argv[2]; out = sys.argv[3] if len(sys.argv) > 3 else n
meta = json.load(open(f'in/{n}.json')); ox, oy, ow, oh = meta['box']
r = np.array(Image.open(f'raw/{n}-s{seed}.png').convert('RGBA')).astype(int); H, W = r.shape[:2]
prep = Image.open(f'prep/{n}.png').convert('RGBA')
m = np.zeros((H, W), bool)
m[oy:oy + oh, ox:ox + ow] = np.array(prep.getchannel('A').resize((ow, oh), Image.BOX)) >= 128
ph = np.zeros((H, W, 3)); ph[oy:oy + oh, ox:ox + ow] = np.array(prep.convert('RGB').resize((ow, oh), Image.BOX))
corner = np.median(np.array([r[0, 0], r[0, -1], r[-1, 0], r[-1, -1]]), 0)[:3]
NEAR = int(dict(a.split('=') for a in sys.argv[4:] if '=' in a).get('near', 40))
near = np.abs(r[..., :3] - corner).sum(2) <= NEAR
def grow(k):
    g = k.copy(); g[1:] |= k[:-1]; g[:-1] |= k[1:]; g[:, 1:] |= k[:, :-1]; g[:, :-1] |= k[:, 1:]; return g
keep = grow(m)
# PixelLab's background colour and its light/dark halo, peeled from the outside in (3 passes)
for _ in range(3):
    outside = ~keep
    edge = keep & grow(outside)
    lum = r[..., :3].mean(2); clum = corner.mean()
    halo = edge & (near | ('nolight' not in sys.argv) & ((np.abs(lum - clum) < 70) & (r[..., :3].std(2) < 14) & (np.abs(lum - clum) < np.abs(lum - 128) + 40)))
    keep &= ~halo
# where the photo only partly covers a cell, a pixel closer to PixelLab's background than to the photo is background
cov = np.zeros((H, W)); cov[oy:oy + oh, ox:ox + ow] = np.array(prep.getchannel('A').resize((ow, oh), Image.BOX)) / 255
dbg = np.abs(r[..., :3] - corner).sum(2); dph = np.abs(r[..., :3] - ph).sum(2)
keep &= ~((cov < 0.5) & (dbg < dph))
if 'darkobj' in sys.argv:  # a light halo PixelLab put round a dark object: far lighter than the photo there
    keep &= ~((r[..., :3].mean(2) - ph.mean(2) > 90) & (cov < 1))
o = np.zeros((H, W, 4), np.uint8)
for y in range(H):
    for x in range(W):
        if not keep[y, x]: continue
        pr, pg, pb = r[y, x, :3] / 255
        h, s, v = colorsys.rgb_to_hsv(pr, pg, pb)
        fh, fs, fv = colorsys.rgb_to_hsv(*(ph[y, x] / 255))
        dh = min(abs(h - fh), 1 - abs(h - fh))
        if 'nokeep' not in sys.argv and s > 0.4 and (dh > 0.11 or fs < 0.15) and s > fs + 0.2:
            nh, ns = h, s                  # a small coloured feature (button) PixelLab kept
        else:
            nh, ns = fh, fs
        c = colorsys.hsv_to_rgb(nh, ns, v)
        o[y, x] = [round(c[0] * 255), round(c[1] * 255), round(c[2] * 255), 255]
# a dark 1-px outline on the object's outer ring (the props' single colour outline), where it is not dark already
A = o[..., 3] > 0
ring = A & grow(~A)
for y, x in zip(*np.nonzero(ring)):
    c = o[y, x, :3].astype(int)
    if c.mean() > 70: o[y, x, :3] = (c * 0.3).astype(np.uint8)
im = Image.fromarray(o); im = im.crop(im.getbbox())
a = im.getchannel('A'); q = im.convert('RGB').quantize(32, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a)
q.save(f'../out/acc/{out}.png'); print(out, q.size)
