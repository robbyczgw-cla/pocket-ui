# Sources: the era rooms (Settings › Look › Colours › 80s, 90s, 2000s; `src/era_room.rs`)

All pictures here were made with PixelLab v2 (https://www.pixellab.ai), `create-image-pixflux`, from a text prompt only (no
input photo: generic decor, no real product, no brand or lettering), ours under PixelLab's terms. Requests ended with
"pixel art, front view, centered, single object, light from top left, flat solid background" (the wall texture: "flat
front view, evenly lit, no shadows, no floor, no objects, no text"), negative "text, letters, numbers, logo, brand name,
words, people, hands, watermark". Kept from 1 to 3 seeds after a look at real app renders. After:
alpha under 128 cleared and the picture cut to its pixels (a prop's shadow is drawn at its right edge).

| File | Seed, size | Prompt start |
|---|---|---|
| `era80-panel.png` | 14, 128x128 | seamless texture of vertical dark walnut wood wall panel boards with thin dark grooves between boards, flat even lighting, 1970s den (used as brightness only: tinted, each row evened out, repeated side by side, `era_room::panel_luma`) |
| `era80-lamp.png` | 101, 48x64 | vintage 1970s 1980s warm amber glass mushroom table lamp with brushed brass base and glowing golden cream warm light inside the shade |
| `era80-turntable.png` | 13, 56x40 | 1970s record player turntable with teak wood base, open smoked plastic lid, black vinyl record |
| `era80-vinyl.png` | 232, 44x36 | small warm wooden tabletop vinyl LP record holder crate with five colourful vintage vinyl record sleeves standing upright inside |
| `era90-lamp.png` | 363, 48x60 | 1990s classic dark brass banker desk lamp with rich emerald green glass shade glowing softly with warm golden tungsten light from underneath |
| `era90-hifi.png` | 353, 64x48 | 1990s matte black stacked mini hi-fi stereo system with center receiver deck, glowing small amber and emerald green equalizer LED display, twin dark speakers |
| `era90-headphones.png` | 383, 44x36 | 1990s retro black and brushed silver studio over-ear headphones resting neatly on top of a small flat stack of three plastic CD jewel cases |
| `era00-lava.png` | 403, 36x68 | 2000s sleek brushed chrome base glass lava lamp filled with luminous glowing aqua cyan and deep cobalt blue liquid wax blobs, crisp glass highlights |
| `era00-stereo.png` | 393, 64x44 | early 2000s brushed silver metallic micro hi-fi CD stereo system with curved silver mesh speakers on sides and a bright glowing ice-blue backlit rectangular LCD display |
| `era00-planter.png` | 305, 36x42 | clean modern matte white ceramic cylindrical tabletop planter pot holding a lush bright green small monstera houseplant with glossy leaves |

The walls themselves (plaster, rails, grooves, gloss, the lamps' light) are painted in code (`era_room::wall`,
`era_room::light`), as the cabinet's wood grain is; the 2000s cabinet's brushed aluminium too (`cabinet_art::wood`).
