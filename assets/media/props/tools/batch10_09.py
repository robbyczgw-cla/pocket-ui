"""finish.py (block F, 04.12.): props cut as before (alpha < 200 cleared, largest piece, crop, palette <= 48); the
bunting (one swag) kept whole as a tile: alpha >= 128 for its thin string."""
import sys
import numpy as np
from PIL import Image
sys.path.insert(0, 'assets/media/props/tools')
from batch8_09 import biggest
PICK = dict(globe=2, piggy_bank=1, poster_sea=2, poster_space=1, radio=2, snake_plant=1, succulents=1, wall_calendar=2, wall_clock=2)
for k, s in PICK.items():
    a = np.array(Image.open(f'raw/{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0); a = biggest(a)
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(al)
    q.save(f'../out/b10/{k}.png'); print(k, q.size)
a = np.array(Image.open('raw/bunting-s2.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 128, 255, 0); a[a[..., 3] == 0] = 0
im = Image.fromarray(a); im = im.crop(im.getbbox()); im.save('../out/b10/bunting_tile.png'); print('bunting_tile', im.size)
b = np.array(im); print('string ends: left col rows', np.nonzero(b[:, 0, 3])[0][:3], 'right col rows', np.nonzero(b[:, -1, 3])[0][:3])
