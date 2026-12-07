"""finish.py (batch 5, 03.12.): cut as the older props (alpha < 200 cleared, crop, palette <= 48)."""
import numpy as np
from PIL import Image
PICK = {'floppy35': 1, 'datasette': 2, 'runner': 2, 'doily': 1}
for k, s in PICK.items():
    a = np.array(Image.open(f'raw/{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b5/{k}.png'); print(k, q.size)
