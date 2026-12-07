"""r2/nextup3.py: third next-up (the note read as "=" and broke the white-bordered style): seed 32, a round
butter-yellow sticker with a play-style arrow; cut as the others, outer fringe made one solid white die-cut ring and the
light specks inside it the circle's yellow, as coop."""
import numpy as np
from PIL import Image
a = np.array(Image.open('r2/nextup-s32.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
im = Image.fromarray(a); im = im.crop(im.getbbox()); c = np.array(im).astype(int); h, w = c.shape[:2]
yy, xx = np.mgrid[0:h, 0:w]; cx, cy = (w - 1) / 2, (h - 1) / 2; R = min(w, h) / 2
d = np.sqrt((xx - cx) ** 2 + (yy - cy) ** 2)
fill = np.median(c[(d < R - 4) & (c[..., :3].sum(2) > 500)][:, :3], 0)
c[d > R] = 0
band = (d <= R - 1.3) & (d > R - 3.2)
c[band & ((c[..., :3].min(2) > 200) | (c[..., 3] == 0))] = list(fill) + [255]
c[(d <= R) & (d > R - 1.3)] = [244, 240, 228, 255]
Image.fromarray(c.astype(np.uint8)).save('out/stickers/nextup.png'); print('nextup', (w, h))
