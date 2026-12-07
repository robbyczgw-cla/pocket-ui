# Sources

All pictures generated with PixelLab v2 `create-image-pixflux` (text to pixel art, no input photo), prompts and seeds in requests.json. Credits: 14 (1 per call, 14 calls).

## Stickers
completed, hundred, favourite, playing: generated from text, 2 variants each, cleanest picked.
hundred: ribbons cropped off, outer shape masked to a circle, 1 px dark-gold outline added, centre disc painted flat #EEBE3C.
goty: the frame is drawn in code (outline, white die-cut border, gold foil); the laurel is the left wreath of a generated banner plus a mirrored copy; the text area is flat #E9BE69.
Post-processing: alpha < 200 cleared, rest 255, tight crop, median-cut palette <= 48 colours without dithering (tools/finish.py).

## CRT TV (tv.png)
Generated from text (seed 62), no photo. Wikimedia Commons was searched (CRT television, Trinitron, portable television 1990s, CRT television set): the only PD/CC0 photos are a 1950s Mitsubishi set (CC0, Asanagi, cluttered museum background) and a Sony Trinitron with a hand and remote in front (PD, Csendes Vivien); neither is a clean 90s portable, so not used.
Prompt: "a small 1990s portable CRT television set, front view slightly from above, warm beige plastic body, large curved glass screen on the left, a speaker grille and two round knobs on the right side, small feet, no antenna, no logo, cozy retro, single object, centered, pixel art" (112x96, highly detailed, flat shading, view high top-down).
Edits: a small stray glyph at the bottom right of the body painted over with body colour; glass area filled with #FF00FF (tools/tv.py).

## New stickers (2026-12-03, for 0.9; not wired into the code yet)

PixelLab v2 `create-image-pixflux`, `flat shading`, `medium detail`, negative "text, letters, numbers, logo, words,
background, floor, shadow, table, hand, people, brand"; generic, no real shop or rental chain. Sizes and plain areas in
`stickers-09.json`. Scripts `tools/finish_09.py` (first round) and `tools/round2_09.py` (price, nextup after review).

| File | Seed, size | Prompt start | After |
|---|---|---|---|
| `rental.png` | 1, 64x32 | a long narrow video rental shop sticker strip, deep blue band with a yellow stripe and a small black barcode block, blank plain area, generic, retro 1990s, thin white die-cut border | a generic 13-bar barcode painted into the band's right end; plain band left of it for a short word from code; then recoloured by hue only (the blue band with a yellow stripe recalled a known rental chain): blue -> forest green, yellow -> cream (`tools/recolour_rental_09.py`) |
| `price.png` | 22, 48x32 | a small rounded rectangle price label sticker, bright warm orange, smooth rounded corners, thin white die-cut border, single color dark outline, a blank plain area for a price, retro shop price gun label | cut and palette as the others; plain orange area for a price from code |
| `coop.png` | 2, 32x32 | a round printed vinyl sticker, teal blue circle with two small white game controller silhouettes side by side in the centre, two players | it drew one pad: a second copy of that pad, behind and up-left in light teal, so it reads as two players (not the single-pad `playing`); outer fringe closed into a solid white ring |
| `nextup.png` | 32, 32x32 | a round printed vinyl sticker, warm butter yellow circle with one bold dark brown triangle arrow pointing right in the centre, like a play button, thin white die-cut border | outer fringe made one solid white die-cut ring (`tools/nextup3_09.py`); two earlier sticky-note versions were dropped in review |

Case patina (2026-12-03): tried, nothing kept: a torn price-sticker remnant and yellowed sticky tape (fully opaque, read
as a patch and as masking tape), scratch overlays from PixelLab (it drew whole cases) and from the CC0 jewel case photo
(noise after three tries). Corner wear is drawn in code already (`media::box_wear`).
