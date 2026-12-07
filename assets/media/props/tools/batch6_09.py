"""finish.py (block A, 04.12.): props cut as the older ones (alpha < 200 cleared, only the largest connected piece kept,
which drops a generated table line or floor speck, crop, palette <= 48)."""
import numpy as np
from collections import deque
from PIL import Image
PICK = dict(fig_bear=2, fig_bunny=1, fig_chick=1, fig_monkey=2, fig_mushroom=1, fig_octopus=1, fig_pirate=1, fig_turtle=2,
            bookend_speaker=2, bookend_catbookend=2, lamp_banker=4, vitrine=2)
NAME = {'bookend_catbookend': 'bookend_cat'}
for k, s in PICK.items():
    a = np.array(Image.open(f'raw/{k}-s{s}.png').convert('RGBA')); a[..., 3] = np.where(a[..., 3] >= 200, 255, 0)
    H, W = a.shape[:2]; lab = np.zeros((H, W), int); n = 0; best = (0, 0)
    for y in range(H):
        for x in range(W):
            if a[y, x, 3] and not lab[y, x]:
                n += 1; q = deque([(y, x)]); lab[y, x] = n; c = 0
                while q:
                    cy, cx = q.popleft(); c += 1
                    for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)):
                        ny, nx = cy + dy, cx + dx
                        if 0 <= ny < H and 0 <= nx < W and a[ny, nx, 3] and not lab[ny, nx]: lab[ny, nx] = n; q.append((ny, nx))
                if c > best[0]: best = (c, n)
    a[lab != best[1]] = 0
    im = Image.fromarray(a); im = im.crop(im.getbbox()); al = im.getchannel('A')
    q2 = im.convert('RGB').quantize(48, method=Image.MEDIANCUT, dither=Image.NONE).convert('RGBA'); q2.putalpha(al)
    name = NAME.get(k, k).replace('fig_', 'figure_'); q2.save(f'../out/b6/{name}.png'); print(name, q2.size)
