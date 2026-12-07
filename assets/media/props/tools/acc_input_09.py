"""mkin.py: prep/<name>.png -> in/<name>.png (5x the output size, object fitted to `target` output px on the long side,
centred on a flat contrasting background) + in/<name>.json (output size, object box in output px)."""
import json, os
from PIL import Image
T = {'rumble': (28, 'dark'), 'gbcam': (26, 'light'), 'pad-snes': (36, 'dark'), 'pad-n64': (30, 'dark'),
     'pad-md': (32, 'navy'), 'vmu': (22, 'dark'), 'memcard': (28, 'dark'), 'link': (34, 'navy')}
os.makedirs('in', exist_ok=True)
for n, (t, bg) in T.items():
    p = Image.open(f'prep/{n}.png'); w, h = p.size; s = t / max(w, h)
    ow, oh = round(w * s), round(h * s)
    cw, ch = ow + 6, oh + 6
    while cw * ch < 1100: cw += 2; ch += 2
    K = 5
    c = Image.new('RGBA', (cw * K, ch * K), (40, 44, 48, 255) if bg == 'dark' else (34, 52, 96, 255) if bg == 'navy' else (225, 225, 220, 255))
    obj = p.resize((ow * K, oh * K), Image.LANCZOS)
    ox, oy = (cw - ow) // 2, (ch - oh) // 2
    c.paste(obj, (ox * K, oy * K), obj)
    c.convert('RGB').save(f'in/{n}.png')
    json.dump({'out': [cw, ch], 'box': [ox, oy, ow, oh]}, open(f'in/{n}.json', 'w'))
    print(n, (cw, ch), (ox, oy, ow, oh))
