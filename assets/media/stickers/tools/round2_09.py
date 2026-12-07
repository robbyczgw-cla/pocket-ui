"""r2/finish.py: second round. price: seed 22 (rounded label, no eyelet), cut as the
stickers (alpha >= 200, crop, palette <= 48), its plain area recorded. nextup: seed 21 mirrored (its double arrow pointed
left). fir_sprig: seed 21, cut as the props."""
import json
import numpy as np
from PIL import Image
def clean(im, cut=200):
    a = np.array(im.convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= cut, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return im.crop(im.getbbox())
def pal(im, n=48):
    a = im.getchannel('A'); q = im.convert('RGB').quantize(n, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a); return q
p = pal(clean(Image.open('r2/price-s22.png'))); p.save('out/stickers/price.png')
n = pal(clean(Image.open('r2/nextup-s21.png')).transpose(Image.FLIP_LEFT_RIGHT)); n.save('out/stickers/nextup.png')
f = pal(clean(Image.open('r2/fir-s21.png'))); f.save('out/winter/fir_sprig.png')
m = json.load(open('out/stickers/stickers-09.json'))
w, h = p.size; m['price'] = {'size': [w, h], 'plain_rect': [4, 4, w - 8, h - 8], 'note': 'plain orange area for a price drawn in code'}
m['nextup'] = {'size': list(n.size)}; json.dump(m, open('out/stickers/stickers-09.json', 'w'), indent=1)
print(p.size, n.size, f.size)
# nextup: review found the first note vanished on light covers: a 1-px dark brown outline on its outer ring
a = np.array(Image.open('out/stickers/nextup.png').convert('RGBA')); A = a[..., 3] > 0; o = ~A
g = o.copy(); g[1:] |= o[:-1]; g[:-1] |= o[1:]; g[:, 1:] |= o[:, :-1]; g[:, :-1] |= o[:, 1:]
ring = A & g; ring[0] |= A[0]; ring[-1] |= A[-1]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
a[ring, :3] = [92, 58, 34]; Image.fromarray(a).save('out/stickers/nextup.png')
