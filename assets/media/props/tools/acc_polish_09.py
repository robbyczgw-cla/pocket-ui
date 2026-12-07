"""polish.py: pad_snes and vmu: whites brought down to the existing SNES console's warm grey (value
capped, a touch warmer), the outer ring a solid dark outline (40,32,34) like the props, the SNES cable stub (pixels above
the body's top row) removed."""
import numpy as np
from PIL import Image
for n in ('pad_snes', 'vmu'):
    a = np.array(Image.open(f'../out/acc/{n}.png').convert('RGBA')).astype(float)
    A = a[..., 3] > 0
    if n == 'pad_snes':  # the body starts where a row is more than 4 px wide; anything above is the cable stub
        rows = A.sum(1); top = int(np.argmax(rows > 4)); a[:top] = 0; A = a[..., 3] > 0
    rgb = a[..., :3]; lum = rgb.mean(2)
    k = np.where(lum > 150, 1 - (lum - 150) / 105 * 0.16, 1.0)[..., None]
    rgb[:] = np.clip(rgb * k + np.array([4, 1, -4]) * (lum[..., None] > 120), 0, 255)
    out = ~A; g = out.copy()
    g[1:] |= out[:-1]; g[:-1] |= out[1:]; g[:, 1:] |= out[:, :-1]; g[:, :-1] |= out[:, 1:]
    ring = A & g; ring[0] |= A[0]; ring[-1] |= A[-1]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
    a[ring, :3] = [40, 32, 34]
    im = Image.fromarray(a.astype(np.uint8)); im = im.crop(im.getbbox()); im.save(f'../out/acc/{n}.png'); print(n, im.size)
