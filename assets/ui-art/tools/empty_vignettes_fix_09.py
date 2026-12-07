"""fix.py: empty-controller and empty-bluetooth sank into the black page: every dark pixel inside the
object (not its outer 1-px ring, which stays the dark outline) lifted to a warm mid grey, its own light and shade kept
(value mapped 0.30 + 0.9 v, a touch of warm hue)."""
import colorsys
import numpy as np
from PIL import Image
for n in ():   # already applied once (a second run would lift twice)
    p = f'out/b13/{n}.png'; a = np.array(Image.open(p).convert('RGBA')).astype(int); A = a[..., 3] > 0; o = ~A
    g = o.copy(); g[1:] |= o[:-1]; g[:-1] |= o[1:]; g[:, 1:] |= o[:, :-1]; g[:, :-1] |= o[:, 1:]; ring = A & g
    for y, x in zip(*np.nonzero(A & ~ring)):
        h, s, v = colorsys.rgb_to_hsv(*(a[y, x, :3] / 255))
        if v < 0.45:
            r = colorsys.hsv_to_rgb(0.08 if s < 0.25 else h, max(s, 0.10), 0.30 + 0.9 * v); a[y, x, :3] = [round(c * 255) for c in r]
    Image.fromarray(a.astype(np.uint8)).save(p); print('lifted', n)
# review (second look): the controller's loose cable (1 px, all of it on the outer ring) still vanished: the dark pixels
# left of the pad's body (x < 40 % of the width) lifted to the body's mid grey, ring or not
p = 'out/b13/empty-controller.png'
if False:  # (applied once)
  a = np.array(Image.open(p).convert('RGBA')).astype(int); H, W = a.shape[:2]
  for y in range(H):
    for x in range(int(W * 0.40)):
        if a[y, x, 3] and a[y, x, :3].mean() < 90: a[y, x, :3] = [128, 122, 118]
  Image.fromarray(a.astype(np.uint8)).save(p); print('cable lifted')
# and the cable's loop above the pad (rows above 35 % of the height)
a = np.array(Image.open(p).convert('RGBA')).astype(int); H, W = a.shape[:2]
for y in range(int(H * 0.35)):
    for x in range(W):
        if a[y, x, 3] and a[y, x, :3].mean() < 90: a[y, x, :3] = [128, 122, 118]
Image.fromarray(a.astype(np.uint8)).save(p); print('loop lifted')
