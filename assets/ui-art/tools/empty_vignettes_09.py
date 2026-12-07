"""finish.py (empty-page vignettes, 04.12.): cut as ui-art (alpha < 200 cleared, crop, palette <= 48)."""
import numpy as np
from PIL import Image
for n, s in {'empty-hidden': 2, 'empty-ports': 1, 'empty-tools': 2}.items():   # (bluetooth s1 and controller s1: cut the same way, then b13/fix.py)
    a = np.array(Image.open(f'raw/{n}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b13/{n}.png'); print(n, q.size)

# second round (the first saves, covers and SD card did not read): saves seed 3, SD card seed 3 (covers
# dropped: both new tries drew a well-known handheld)
for n, s in {'empty-saves': 3, 'empty-sdcard': 3}.items():
    a = np.array(Image.open(f'raw/{n}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b13/{n}.png'); print(n, q.size)
