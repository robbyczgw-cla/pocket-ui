# Sources: cabinet TVs

`tv.png`: see `assets/media/stickers/SOURCES.md` (PixelLab text-to-pixel-art, seed 62).

## Four more TV models (2026-12-03, for 0.9; not wired into the code yet)

Generated from text alone with PixelLab v2 `create-image-pixflux` (no input photo, so no third-party licence), 112x96,
`highly detailed`, `flat shading`, `view` "high top-down", single color black outline, three seeds per model, the one
nearest the existing TV's footprint kept. Each prompt ended with: "front view slightly from above, large curved glass
screen on the left, single object, centered, no antenna, no logo, no text, cozy retro, pixel art".

| File | Seed | Prompt start |
|---|---|---|
| `tv-pvm.png` | 11 | a professional broadcast CRT video monitor, boxy dark grey metal case, flat front with a large slightly curved glass screen, a row of small knobs and buttons under the screen, studio monitor |
| `tv-wood80s.png` | 22 | a 1980s CRT television set in a warm walnut wood-grain cabinet, beige plastic front panel on the right with two big round dial knobs and a speaker grille, short legs |
| `tv-black90s.png` | 22 | a late 1990s matte black CRT television set, rounded black plastic body, large curved glass screen, small buttons and speaker slots under the screen, sturdy living room TV |
| `tv-silver2000s.png` | 44 | an early 2000s silver CRT television set, soft brushed silver grey plastic front frame, large curved glass screen, a dark grey speaker strip under the screen with a few small buttons (second round after review; the first, seed 22, had a glaring white top edge) |

Finish (`tools/finish_09.py`): alpha >= 128 kept, cropped; the glass = the teal/highlight area flooded from the
screen's middle plus enclosed holes, edge smoothed (3x3 majority, twice), filled with #FF00FF; the rest median-cut to
<= 47 colours, no dither. After review (`tools/fix_09.py`): each glass replaced by a clean rounded rectangle over the
same box (corner radius keeping its pixel count), uncovered bezel pixels from their darkest neighbour; wood80s: bluish
stray pixels at the feet removed; black90s: a three-dot blot under the screen painted out, outer ring lifted to dark
grey so it stands off a black wall. `tv-*.json` as `tv.json` (`screen` = the glass's bounding rect, `size`).

| File | Size | Glass rect |
|---|---|---|
| `tv-pvm.png` | 82 x 72 | 10, 10, 47 x 36 |
| `tv-wood80s.png` | 80 x 69 | 7, 7, 53 x 42 |
| `tv-black90s.png` | 79 x 73 | 9, 8, 60 x 43 |
| `tv-silver2000s.png` | 82 x 77 | 9, 8, 64 x 49 (6 px taller than the others) |

Existing `tv.png`: 81 x 71, glass 45 x 38. Checked over real Cabinet snapshots at 640x480, 1024x768 and 1280x720
(bottom-right aligned as `app_cabinet_tv` places the TV).

## 80s wood TV at twice the density (2026-12-04, for 0.9)

`tv-wood80s-hd.png` (174 x 141, glass 14, 13, 112 x 87): the same model as `tv-wood80s.png` at twice its pixel density, so
it is drawn at half the scale and does not look blocky beside the consoles (on the mockups the 80 x 70 models
looked "almost more pixelated" than today's TV). Generated from text alone with PixelLab v2 `create-image-pixflux` (no
input photo, so no third-party licence), 224 x 192, `flat shading`, `medium detail`, `view` "high top-down", single
color black outline, three seeds (22, 31, 47), seed 22 kept (31 bulky, 47 had an antenna). The `tv-wood80s.png` prompt,
ending "..., pixel art, clean flat colours, bold readable shapes". Finish: alpha >= 128 kept, cropped; the glass (the
teal area flooded from the screen's middle, holes filled) replaced by a clean rounded rectangle over the same box
(radius 25, keeping its pixel count), uncovered bezel pixels from their darkest neighbour, a few teal pixels at its
corners given the bezel's colour; median-cut, no dither. `tv-wood80s-hd.json` as the others. For the wiring: fit it into
today's TV box (its aspect is 1.23, today's 1.14), and below one screen pixel a template pixel (the RG35XX Plus) scale it
down smoothly with glass and body apart (else the grille shimmers and magenta bleeds into the bezel). PixelLab: 3 credits.

## 90s black and 2000s silver TVs at twice the density (2026-12-04, for 0.9)

`tv-black90s-hd.png` (158 x 145, glass 28, 17, 114 x 85) and `tv-silver2000s-hd.png` (164 x 146, glass 16, 15, 132 x 95):
the same models as `tv-black90s.png` and `tv-silver2000s.png`, made like `tv-wood80s-hd.png` above: PixelLab v2
`create-image-pixflux` from text alone (no input photo, so no third-party licence), 224 x 192, `flat shading`,
`medium detail`, `view` "high top-down", single color black outline, the prompts of the 80 x 70 models ending
"..., pixel art, clean flat colours, bold readable shapes", seeds 22, 31 and 47; kept: black seed 22, silver seed 31.
Finish as the wood TV's: glass replaced by a clean rounded rectangle over the same box, the teal rim pixels given the
bezel's colour, median-cut to <= 64 colours, no dither. PixelLab: 6 credits.
Rim light on the black set (2026-12-05: on the dark wall it read as a hole and its feet seemed to float): the outer
three pixels of its top and both sides mixed toward a cool grey #767482 (55, 30, 12 %, outermost first; the bottom row
left in the shelf's shade), the two rows of feet 45 / 30 % toward it. Same outline and glass, no new pixels.

The Cabinet picks the TV by the selected game's console era (`cabinet_tv_art::TvModel::of`): 80s wood up to the 16-bit
consoles, 90s black for the 32/64-bit generation and the Dreamcast, 2000s silver for PS2, GameCube, Xbox, Wii and later,
and the upright arcade cabinet (`tv-arcade-hd.png`) for arcade systems; everything else keeps `tv.png`. Each is fitted
into `tv.png`'s box at its size (aspect kept) and averaged down with glass and body apart where a template pixel is
under one screen pixel.

## Upright wooden arcade cabinet at twice the density

`tv-arcade-hd.png` (138 x 150, glass 22, 40, 94 x 65): classic wooden upright arcade cabinet with sunset-stripe marquee,
navy control deck, red ball-top joystick, four arcade buttons, and brass coin slot. Sampled on its native 4 px pixel
grid to strip JPEG compression borders, background flood-filled transparent, downscaled nearest-neighbour to 138 x 150,
CRT glass replaced by an exact rounded `#FF00FF` rectangle over the same bounding box, bezel rim cleaned of stray pink
pixels, body median-cut quantized to <= 48 flat colours (no dither). `tv-arcade-hd.json` records `screen` and `size`.

## Sleeping cat for the TV's top: see `assets/media/props/SOURCES.md` (`cat_sleep_*`).
