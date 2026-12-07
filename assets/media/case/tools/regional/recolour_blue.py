"""recolour_blue.py <specs.json> <kind> <part> <prep.png>: the PAL Dreamcast case's blue plastic: every pixel outside the
label/band rectangles (final-PNG px times the prep factor) gets a blue of its own brightness (dark tray -> deep blue,
light clear edges -> pale blue), before the PixelLab conversion."""
import json, sys
from PIL import Image
sp = json.load(open(sys.argv[1]))[sys.argv[2]][sys.argv[3]]; p = sys.argv[4]
im = Image.open(p).convert('RGB'); W, H = sp['size']; s = im.width // W; px = im.load()
lx, ly, lw, lh = sp['label']
for y in range(im.height):
    for x in range(im.width):
        if lx * s <= x < (lx + lw) * s and ly * s <= y < (ly + lh) * s: continue
        r, g, b = px[x, y]; l = (r * 30 + g * 59 + b * 11) / 100 / 255
        px[x, y] = (int(20 + 90 * l), int(60 + 120 * l), int(140 + 110 * l))
im.save(p); print('blue', p)
