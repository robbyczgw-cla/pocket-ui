"""finish.py (block H, 04.12.): props cut as before; the forest poster (generated without its frame) gets the frame of
the existing poster.png: its outer rings' colours, ring for ring (outline, wood, inner edge), around the picture."""
import sys
import numpy as np
from PIL import Image
sys.path.insert(0, 'assets/media/props/tools')
from batch8_09 import biggest
def cut(p):
    a = np.array(Image.open(p).convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a = biggest(a)
    im = Image.fromarray(a); return np.array(im.crop(im.getbbox()))
def save(a, out):
    im = Image.fromarray(a); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al); q.save(out); print(out.split('/')[-1], q.size)
for k, s in dict(hanging_plant=1, poster_city=2, wreath=2).items():
    save(cut(f'raw/{k}-s{s}.png'), f'../out/b12/{k}.png')
ref = np.array(Image.open('assets/media/props/poster.png').convert('RGBA'))
rings = [ref[ref.shape[0] // 2, i, :3] for i in range(4)]          # outline, wood, wood, inner edge (left side, mid height)
p = cut('raw/poster_forest-s2.png'); H, W = p.shape[:2]; R = len(rings)
o = np.zeros((H + 2 * R, W + 2 * R, 4), np.uint8); o[R:R + H, R:R + W] = p
for i, c in enumerate(rings):
    o[i, i:W + 2 * R - i] = list(c) + [255]; o[H + 2 * R - 1 - i, i:W + 2 * R - i] = list(c) + [255]
    o[i:H + 2 * R - i, i] = list(c) + [255]; o[i:H + 2 * R - i, W + 2 * R - 1 - i] = list(c) + [255]
save(o, '../out/b12/poster_forest.png')
# The city poster's own thin dark frame sank into the black wall: cut off (3 px, 5 at the bottom bar)
# and the existing poster's frame put round it, as the forest poster
c = cut('raw/poster_city-s2.png'); c = c[3:-5, 3:-3]; H, W = c.shape[:2]
o = np.zeros((H + 2 * R, W + 2 * R, 4), np.uint8); o[R:R + H, R:R + W] = c
for i, col in enumerate(rings):
    o[i, i:W + 2 * R - i] = list(col) + [255]; o[H + 2 * R - 1 - i, i:W + 2 * R - i] = list(col) + [255]
    o[i:H + 2 * R - i, i] = list(col) + [255]; o[i:H + 2 * R - i, W + 2 * R - 1 - i] = list(col) + [255]
save(o, '../out/b12/poster_city.png')
