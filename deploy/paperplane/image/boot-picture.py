#!/usr/bin/env python3
"""boot-picture.py: draws app/boot-picture.png, what the screen shows until the shelf (`pocket-fb --first-picture`).

pocket-ui's module with "powered by PaperPlaneOS" below it, on black. One pixel here is two on a 640x480 screen. Needs Pillow.
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/boot-picture.png"

logo = Image.open(ROOT / "assets/ui-art/logo.png").convert("RGBA")
logo = logo.resize((logo.width * 2, logo.height * 2), Image.NEAREST)
line = Image.new("1", (400, 30))
draw = ImageDraw.Draw(line)
draw.fontmode = "1"
draw.text((2, 2), "powered by PaperPlaneOS", font=ImageFont.truetype(ROOT / "assets/fonts/DepartureMono-Regular.otf", 11), fill=1)
line = line.crop(line.getbbox())
picture = Image.new("RGB", (max(logo.width, line.width), logo.height + 12 + line.height))
picture.paste(logo, ((picture.width - logo.width) // 2, 0), logo)
picture.paste((0xB0, 0x96, 0x78), ((picture.width - line.width) // 2, logo.height + 12), line)
picture.quantize(64, dither=Image.Dither.NONE).save(OUT, optimize=True)
print(f"{OUT.name}: {picture.width}x{picture.height}, {OUT.stat().st_size} bytes")
