# The photo album's art (`album.rs`, `album_paint.rs`)

Every piece is a photo converted to pixel art with PixelLab's image-to-pixelart (v2), then cut with `tools/finish.py`.
The scripts and requests (`tools/pixellab-log.jsonl`, never the key) are in `tools/`; intermediate prep/raw PNGs were removed from the tree after conversion.

| File | Source photo | Author | Licence | What was done |
|---|---|---|---|---|
| `polaroid.png` (84 x 104, the picture window see-through) | [Polaroid fd01.png](https://commons.wikimedia.org/wiki/File:Polaroid_fd01.png) | R. Hoyos (see the file page) | CC0 | turned 3° straight, cropped to the frame, the picture painted over in grey, PixelLab seed 2, window cut out |
| `case-plastic.png` (224 x 154) | [Amaray-case.jpg](https://commons.wikimedia.org/wiki/File:Amaray-case.jpg) | Asim18 | Public domain | both inner halves of the open case taken out of their perspective and laid flat side by side, lighter, PixelLab seed 4, the last rows (the white under the case) cleaned |
| `case-cardboard.png` (224 x 154) | the box: [Flipper Zero Video Game Module opened retail box and manual.jpg](https://commons.wikimedia.org/wiki/File:Flipper_Zero_Video_Game_Module_opened_retail_box_and_manual.jpg); the lid's cardboard: [Cardboard-546867.jpg](https://commons.wikimedia.org/wiki/File:Cardboard-546867.jpg) | Siarhei V; Humusak (Pixabay) | **CC BY-SA 4.0**; CC0 | the open box's tray (its foam insert with the game's slot) taken out of its perspective, the foam lighter; the lid's inside (its print left out) from the cardboard photo in the box's colour, with its rim and hinge; PixelLab seed 9, strength 800, modified via PixelLab. **The picture is CC BY-SA 4.0** (a derivative of Siarhei V's photo) |

The frame and the plastic case are free of conditions (CC0, public domain). The cardboard case is a derivative of a
**CC BY-SA 4.0** photo: it keeps the credit above and is shared under CC BY-SA 4.0 (NOTICE.md, "Interface pictures").

## Open manual (2026-12-03, for 0.9; not wired into the code yet)

`manual_open.png` (82 × 60): PixelLab create-image-pixflux (no photo), seed 2, 128×96, `view` high top-down: "a small open
game instruction booklet lying flat seen from above, two pages spread, rows of thin grey lines like text and a small
picture box on each page, staples in the middle fold, warm off-white paper". After (`tools/manual_open_09.py`): only the
largest piece kept (the generator scribbled pseudo-lettering under it), paper warmed, after review the three binder rings
replaced by a plain fold with two small staples and the pink cover edge made dark brown. `manual_open.json`: the two
picture boxes' insides, where a screenshot or the title screen can go. Tried and not kept: a closed booklet (the
generator gave a blank grey card), an open CD jewel case (the only CC0 photo is a close-up of a printed disc).
