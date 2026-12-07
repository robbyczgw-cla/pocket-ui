"""recolour_rental.py: the blue band with the yellow stripe recalled a known rental chain; recoloured by
hue only (no new picture): blue band -> forest green, yellow stripe -> cream; value pattern, white die-cut border and
barcode unchanged."""
import colorsys, sys
import numpy as np
from PIL import Image
src, out = sys.argv[1], sys.argv[2]
a = np.array(Image.open(src).convert('RGBA')).astype(float)
for y in range(a.shape[0]):
    for x in range(a.shape[1]):
        if not a[y, x, 3]: continue
        h, s, v = colorsys.rgb_to_hsv(*(a[y, x, :3] / 255))
        if 0.52 <= h <= 0.72 and s > 0.25:          # blue band -> forest green
            c = colorsys.hsv_to_rgb(0.37, min(1, s * 0.85), v * 0.95)
        elif 0.08 <= h <= 0.18 and s > 0.35:        # yellow stripe -> warm cream
            c = colorsys.hsv_to_rgb(0.11, 0.34, v * 0.96)
        else:
            continue
        a[y, x, :3] = [round(t * 255) for t in c]
Image.fromarray(a.astype(np.uint8)).save(out); print('recoloured', out)
