"""finish.py (milestone stickers for the History cards without one, 04.12.): vignettes and stickers cut as ui-art (alpha < 200 cleared, crop, palette <= 48). A sticker
whose outer ring is not mostly white gets the 2-px white die-cut border and 1-px dark outline the others have."""
import numpy as np
from PIL import Image
def grow(m):
    g = m.copy(); g[1:] |= m[:-1]; g[:-1] |= m[1:]; g[:, 1:] |= m[:, :-1]; g[:, :-1] |= m[:, 1:]; return g
def cut(p):
    a = np.array(Image.open(p).convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return np.array(im.crop(im.getbbox()))
def save(a, out):
    im = Image.fromarray(a); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al); q.save(out); print(out.split('/')[-1], q.size)
for n, s in {'first': 3, 'genres': 4, 'next': 4, 'topgame': 3}.items():
    a = cut(f'raw/sticker-{n}-s{s}.png'); A = a[..., 3] > 0; ring = A & grow(~A)
    white = (a[ring][:, :3].min(1) > 200).mean()
    if white < 0.6:
        a = np.pad(a, ((4, 4), (4, 4), (0, 0))); A = a[..., 3] > 0
        w = grow(grow(A)) & ~A; o = grow(grow(grow(A))) & ~grow(grow(A)); a[w] = [244, 240, 228, 255]; a[o] = [40, 30, 32, 255]
    else:
        a = np.pad(a, ((1, 1), (1, 1), (0, 0))); A = a[..., 3] > 0; a[grow(A) & ~A] = [40, 30, 32, 255]
    save(a, f'../out/b14/sticker-{n}.png'); print('  border added' if white < 0.6 else '  outline only', round(float(white), 2))
