"""finish.py (batch 3, 03.12.): new 10h figures, trophy tiers, wall art; cut as the older props (alpha < 200 cleared,
crop, palette <= 48, no dither)."""
import numpy as np
from PIL import Image
PICK = dict(fig_astronaut=2, fig_dino=2, fig_fox=2, fig_frog=2, fig_ghost=1, fig_ninja=2, fig_penguin=1, fig_slime=2,
            fig_ufo=2, fig_wizard=2, trophy_bronze=1, trophy_silver=2, trophy_platinum=1, poster=2, pinboard=2)
def clean(im, cut=200):
    a = np.array(im.convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= cut, 255, 0); a[a[..., 3] == 0] = 0
    im = Image.fromarray(a); return im.crop(im.getbbox())
def pal(im, n=48):
    a = im.getchannel('A'); q = im.convert('RGB').quantize(n, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q.putalpha(a); return q
for k, s in PICK.items():
    name = k.replace('fig_', 'figure_')
    im = pal(clean(Image.open(f'raw/{k}-s{s}.png'))); im.save(f'../out/b3/{name}.png'); print(name, im.size)
