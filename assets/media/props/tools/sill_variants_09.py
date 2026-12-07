"""finish.py (windowsill variants, 04.12.): cut as the sill pieces (alpha < 200 cleared, largest piece, crop, palette 48)."""
import sys
import numpy as np
from PIL import Image
sys.path.insert(0, 'assets/media/props/tools')
from batch8_09 import biggest
for k, s in dict(autumn_apples=1, autumn_jar=2, spring_birdhouse=2, spring_can=2, summer_ship=1, summer_sunglasses=2, winter_gingerbread=2, winter_snowman=1).items():
    a = np.array(Image.open(f'raw/sill_{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a = biggest(a)
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b15/sill_{k}.png'); print(k, q.size)
