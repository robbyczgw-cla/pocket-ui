"""ds_eu_clean.py: the EU DS case's frame (everything outside the label) was grey dither noise from the
photo's edge: repainted calm frost white: outer edge (196, 200, 205), next ring (236, 238, 241), the rest (247, 248, 249);
the outline's rounded corners (alpha) kept."""
import json
import numpy as np
from PIL import Image
spec = json.load(open('specs.json'))['ds-eu']
for part in ('front', 'spine'):
    p = f'../out/regional/ds-eu-{part}.png'; a = np.array(Image.open(p).convert('RGBA')).astype(int); H, W = a.shape[:2]
    lx, ly, lw, lh = spec[part]['label']; A = a[..., 3] > 0
    out = ~A; g1 = out.copy()
    for s_ in ((1, 0), (-1, 0), (0, 1), (0, -1)): g1 |= np.roll(out, s_, (0, 1))
    g1[0, :] = g1[-1, :] = g1[:, 0] = g1[:, -1] = True
    g2 = g1.copy()
    for s_ in ((1, 0), (-1, 0), (0, 1), (0, -1)): g2 |= np.roll(g1, s_, (0, 1))
    lab = np.zeros((H, W), bool); lab[ly:ly + lh, lx:lx + lw] = True
    frame = A & ~lab
    a[frame, :3] = [247, 248, 249]; a[frame & g2, :3] = [236, 238, 241]; a[frame & g1, :3] = [196, 200, 205]
    # a hairline round the label, as the case's inner rim
    rim = np.zeros((H, W), bool); rim[ly - 1:ly + lh + 1, lx - 1:lx + lw + 1] = True; rim &= ~lab & frame
    a[rim, :3] = [214, 218, 222]
    Image.fromarray(a.astype(np.uint8)).save(p); print(p)
