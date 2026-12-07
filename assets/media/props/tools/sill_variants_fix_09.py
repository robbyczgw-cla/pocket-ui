"""fix.py: the snowman's white body ran into the snow: a dark 1-px outline (40, 30, 32) on its outer ring
where lighter, as the snow globe has."""
import numpy as np
from PIL import Image
p = 'out/b15/sill_winter_snowman.png'; a = np.array(Image.open(p).convert('RGBA')).astype(int); A = a[..., 3] > 0; o = ~A
g = o.copy(); g[1:] |= o[:-1]; g[:-1] |= o[1:]; g[:, 1:] |= o[:, :-1]; g[:, :-1] |= o[:, 1:]
ring = A & g; ring[0] |= A[0]; ring[-1] |= A[-1]; ring[:, 0] |= A[:, 0]; ring[:, -1] |= A[:, -1]
a[ring & (a[..., :3].mean(2) > 110), :3] = [40, 30, 32]
Image.fromarray(a.astype(np.uint8)).save(p); print('snowman outlined')
