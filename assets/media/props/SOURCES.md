# Sources: new room props (2026-12-03, for 0.9; not wired into the code yet)

The older props are listed with prompts and seeds in `pixellab-assets.json`. The December batches were made with PixelLab v2
(https://www.pixellab.ai), a mock-library Cabinet snapshot at 640x480 and 1024x768 used to check each at the size the
app draws it, and reviewed by a second model before it was kept. Scripts: `tools/*_09.py` (the PixelLab client
`tools/pl.py` reads the key by path only and books each call in the shared credit budget).

## Winter (text to pixel art, `create-image-pixflux`, no input photo)

Common: `no_background`, single color outline, `highly detailed`, medium shading, `view` side, negative "text, letters,
logo, words, background, floor, table, shadow, people, wall"; props end their prompt with "cozy, calm, muted warm
colours, soft light, single object, centered, front view, pixel art".

| File | Seed, size | Prompt start | After |
|---|---|---|---|
| `cocoa.png` | 3, 32x32 | a cozy ceramic mug of hot cocoa with a little whipped cream and a wisp of steam, warm red mug with a handle | alpha < 200 cleared, crop, palette <= 48; the white steam toned to warm greys |
| `fir_sprig.png` | 21, 48x32 | a small fir tree branch sprig lying flat with one small pine cone and three red berries, muted deep green needles, warm brown twig (single color black outline) | as cocoa |
| `fairy_lights_tile.png` | 2, 128x32 | a string of small warm glowing fairy lights hanging in two gentle sagging swags from left to right, thin dark wire, tiny round warm yellow and amber bulbs, christmas garland, horizontal | alpha >= 128; one swag cut between columns 44 and 126 (wire at the same height, both rising) so tiles join without a kink; the bulb 3 px after the cut taken off (doubled at the join); 82 x 13, meant to repeat along the underside of a shelf board |

## Shelf accessories (public-domain photos, `image-to-pixelart`)

| File | Photo (Wikimedia Commons, public domain, by Evan-Amos) | Before | After |
|---|---|---|---|
| `acc_pad_snes.png` | [File:SNES-Controller-Flat.jpg](https://commons.wikimedia.org/wiki/File:SNES-Controller-Flat.jpg) | the console name above the pad and the SELECT/START words painted over (blend between the box's edges + blur) | seed 1, output 44x26 (pad 36 px wide) |

Licence read from the Commons API (`extmetadata` LicenseShortName "Public domain", Artist "Evan-Amos") on 2026-12-03.
Input: the prepared photo at 5x the output size on a flat background; after: alpha from the photo's mask, PixelLab's
background and halo peeled from the outside, each pixel takes the photo's hue and saturation and keeps PixelLab's value
(the conversion had turned grey plastic cream), whites brought down to the existing SNES console's warm grey, a 1-px
dark outline (40,32,34). Also tried and not kept (not recognisable at shelf size): N64 pad, Game Boy Camera, N64 Rumble
Pak, PS1 memory card, Mega Drive pad, Game Boy link cable, Dreamcast VMU ([File:Sega-Dreamcast-VMU.jpg](https://commons.wikimedia.org/wiki/File:Sega-Dreamcast-VMU.jpg), its buttons stayed a blur).

## Sleeping cat for the cabinet TV's top (`cat_sleep_<coat>_<frame>.png`)

`create-image-pixflux` seed 4, 48x32: "an orange tabby cat sleeping in a loaf pose, paws tucked under, eyes closed, tail
curled along its side, only the cat, nothing under the cat, side view, cozy, calm, muted warm colours, single object,
centered, pixel art", negative "bed, cushion, pillow, basket, mat, rug, blanket, nest, floor, shadow, text, logo,
background". 45 x 27, the bottom row is what lies on the TV.

- Frames 0-2 (breathing): 0 as generated; 1: in the body's columns (right of the head, x >= 18) the middle half lifts
  the upper half of each column 1 px; 2: all body columns. Play 0-1-2-1 slowly.
- Coats: `tabby` as generated; `grey` and `black`: the orange fur (hue 15-50 deg) recoloured keeping its value pattern,
  white fur, nose, ears and outline unchanged; on `black` the hip's light stripe greyed and the back's top rows lifted.
- For wiring it in (0.9): on the TV's top the ears come close to the Cabinet's "▲ 7 / 7" counter at 640x480 and
  1024x768 (checked over real snapshots); keep the counter clear (place the cat further left on the TV's top, or skip
  it when the counter would overlap), and leave room for the 1 px the back rises in frame 2.

## More room props (2026-12-03, second and third round, for 0.9)

Text to pixel art (`create-image-pixflux`), the props' settings above, prompt + ", cozy, calm, muted warm colours, soft
light, single object, centered, front view, pixel art", two seeds each, the better one kept after review. Cut as the
older props (`tools/batch2_09.py`, `tools/batch3_09.py`); fixes after review in `tools/batch23_fix_09.py`.

| File | Seed, size | Prompt start | After review |
|---|---|---|---|
| `lamp_lava.png` | 1, 32x64 | a small 1990s lava lamp, tapered glass bottle with warm amber and red wax blobs glowing, metal base and cap, switched on | |
| `lamp_salt.png` | 2, 32x40 | a small glowing pink himalayan salt lamp on a little wooden base, warm orange pink glow | pink recoloured to warm amber, floor rim off, dark outline |
| `headphones.png` | 2, 32x32 | a pair of 1990s over-ear headphones with orange foam ear pads and a thin metal headband, lying folded | |
| `alarm_clock.png` | 1, 32x32 | a small retro flip clock alarm clock, warm cream plastic case, black flip number cards | floor residue off |
| `bookend_tapes.png` | 1, 40x40 | a short stack of four VHS tapes lying flat, black plastic with plain white spine labels, used as a bookend | |
| `plant_vine.png` | 1, 48x64 | a small pothos plant in a terracotta pot with long trailing vines hanging down over the edge | floor fleck off |
| `plant_bonsai.png` | 2, 48x48 | a small bonsai tree with a twisted trunk and round green foliage pads in a shallow dark blue ceramic pot | floor residue off |
| `cactus_bloom.png` | 2, 32x40 | a small round cactus in a white pot with one bright pink flower blooming on top | floor residue off, pot white warmed |
| `figure_astronaut.png` | 2, 32x40 | a small collectible vinyl toy figurine of a little astronaut in a white spacesuit with a round helmet | white toned down, dark outline |
| `figure_dino.png` | 2, 32x40 | … of a little friendly green dinosaur standing | |
| `figure_fox.png` | 2, 32x40 | … of a little orange fox sitting with a fluffy tail | |
| `figure_frog.png` | 2, 32x40 | … of a little green frog sitting | |
| `figure_ninja.png` | 2, 32x40 | … of a little round ninja in a dark blue outfit | |
| `figure_penguin.png` | 1, 32x40 | … of a little penguin standing | |
| `figure_wizard.png` | 2, 32x40 | … of a little wizard with a tall starry hat and a long beard | |
| `poster.png` | 2, 40x56 | a small framed wall poster of a calm pixel art fantasy landscape with mountains, a castle and a sunset, thin wooden frame, no text | |
| `pinboard.png` | 2, 56x40 | a small cork pinboard with a few instant photos pinned on it with colourful pins, photos show tiny blurry landscapes, wooden frame, no text | |

Figures are generic archetypes, none modelled on a known game character (checked in review).

Trophy tiers (no PixelLab call): `trophy_bronze.png`, `trophy_silver.png`, `trophy_platinum.png` are the existing gold
`trophy.png` with its gold pixels (hue 0-60 deg, above the wooden base) recoloured, value kept, so silhouette, size and
base match exactly.

Dropped in review: banker's lamp, TV remote, magazine stack, cassettes, iron and stone bookends, ghost, slime and UFO
figures, the generated trophies, a rainy day window.

## Home computer media (2026-12-03, for 0.9)

`create-image-pixflux` as the props above (`tools/batch5_09.py`): `floppy35.png` (seed 1, 32x32, "a single 3.5 inch
floppy disk, dark blue plastic, silver metal shutter, blank white paper label") and `datasette.png` (seed 2, 40x32, "a
single computer data cassette tape in a clear case standing upright, beige tape label without text, two visible tape
reels"). Dropped in review: a table runner and a lace doily for the top board, a second (awake) cat pose.

## Shelf props, round 4 (2026-12-04, for 0.9)

`create-image-pixflux` as the props above (prompt + the cozy ending, two seeds each; three for the vitrine); cut by
`tools/batch6_09.py` (only the largest connected piece kept: a generated table line or floor speck goes), fixes after
review in `tools/batch6_fix_09.py`.

| File | Seed, size | Prompt start | After review |
|---|---|---|---|
| `figure_bear.png` | 2, 32x40 | a small collectible vinyl toy figurine of a little brown teddy bear sitting | |
| `figure_bunny.png` | 1, 32x40 | … of a little white bunny with long ears sitting | white fur toned to warm cream |
| `figure_chick.png` | 1, 32x40 | … of a little round yellow chick | |
| `figure_monkey.png` | 2, 32x40 | … of a little brown monkey sitting | |
| `figure_pirate.png` | 1, 32x40 | … of a little round pirate with a striped shirt and a tricorn hat | |
| `bookend_speaker.png` | 2, 32x40 | a single small retro wooden hi-fi speaker box used as a bookend, cloth grille | |
| `bookend_cat.png` | 2, 32x40 | a single dark wooden bookend carved in the shape of a sitting cat silhouette | cat lifted to warm anthracite, the L recoloured to the old bookend's warm dark brown |
| `lamp_banker.png` | 4, 48x40 | a classic banker's desk lamp with a wide horizontal oblong emerald green glass shade on a brass stand and base, switched on, warm glow | the generated table line dropped; shade a deeper bottle green |
| `vitrine.png` | 2, 48x64 | a small wooden glass display cabinet showcase with three glass shelves holding tiny gold silver and bronze trophies and medals | |

Dropped in review: a red mushroom creature (too close to a well-known game's), an octopus (glaring violet, no outline),
an upright turtle (too close to well-known game characters), a stack of audio cassettes as a bookend; earlier tries of
the banker's lamp. Famicom cartridge and 3DS card pictures (assets/media/game) were tried and not kept.

## Shelf and board, round 5 (2026-12-04, for 0.9)

`create-image-pixflux` as above, two seeds each; cut by `tools/batch8_09.py` / `tools/seasons_09.py`, fixes after
review in `tools/batch8_fix_09.py`.

| File | Seed, size | Prompt start | After review |
|---|---|---|---|
| `candle.png` | 1, 32x32 | a small lit candle in a short glass jar with a warm flame, winter | |
| `mini_tree.png` | 2, 32x40 | a tiny decorated christmas tree in a small clay pot with a few warm lights and a little star on top | foot specks cleared, violet pot made terracotta |
| `cassettes.png` | 6, 40x32 | two audio cassette tapes standing upright side by side, each with a clear window showing two tape reels, plain cream labels without text | |
| `magazines.png` | 5, 40x32 | a small neat stack of four retro game magazines lying flat seen from the front edge, muted colourful spines, no readable text | |
| `remote.png` | 6, 48x32 | a small chunky 1990s TV remote control lying flat on a shelf seen from the front at a low angle, dark grey with tiny rubber buttons and one red button | for the top board beside the TV |
| `cat_awake_tabby.png`, `cat_awake_grey.png` | 8, 48x32 | an orange tabby cat lying in a loaf pose with its head up and eyes open, looking calmly forward, paws tucked under, only the cat, nothing under the cat, side view | pink specks under the chin cleared, icy eyes amber; grey recoloured from the tabby; a second pose for the TV's top beside `cat_sleep_*` |
| `flower_vase.png` | 1, 32x32 | a small glass vase with a few spring flowers, yellow daffodils and white blossoms | |
| `lemonade.png` | 1, 32x32 | a tall glass of lemonade with ice cubes and a lemon slice | |
| `acorns.png` | 1, 32x32 | two acorns with a few orange autumn leaves | |
| `spice_mug.png` | 2, 32x32 | a ceramic mug of pumpkin spice latte with cinnamon and a small orange leaf | |

Dropped in review: a spiral seashell (read as a cinnamon roll), a rabbit-ears TV antenna (unreadable at size), a black
coat of the awake cat (would need a white muzzle drawn in).

## Wall and shelf, round 6 (2026-12-04, for 0.9)

`create-image-pixflux` as above (two seeds each); cut by `tools/batch10_09.py`, fixes after review in
`tools/batch10_fix_09.py`.

| File | Seed, size | Prompt start | After review |
|---|---|---|---|
| `poster_sea.png` | 2, 40x56 | a small framed wall poster of a calm pixel art seaside with a lighthouse at sunset, thin wooden frame, no text | |
| `poster_space.png` | 1, 40x56 | a small framed wall poster of a calm pixel art night sky with a ringed planet and stars, thin wooden frame, no text | |
| `wall_clock.png` | 2, 32x32 | a round retro wall clock with a wooden rim and simple hands, no numbers | the empty (transparent) face filled warm cream |
| `bunting_tile.png` | 2, 96x24 | a short string of small triangular fabric bunting flags in warm muted colours hanging in one gentle swag, horizontal | alpha >= 128 for the string; both ends at the same height, so it repeats under a board as the fairy lights |
| `snake_plant.png` | 1, 32x48 | a small snake plant with tall upright striped leaves in a white ceramic pot | pot toned to warm cream |
| `succulents.png` | 1, 40x32 | three tiny succulents in small round clay pots side by side | floor residue off |
| `piggy_bank.png` | 1, 32x32 | a small pink ceramic piggy bank | |
| `radio.png` | 2, 40x32 | a small retro portable transistor radio with a wooden case and a round speaker grille | floor residue off |

Dropped in review: a wall calendar (read as a receipt), a desk globe (its foot would need drawing).

## Wall, round 7 (2026-12-04, for 0.9)

`create-image-pixflux` as above (two seeds each); `tools/batch12_09.py`.

| File | Seed, size | Prompt start | After |
|---|---|---|---|
| `poster_forest.png` | 2, 40x56 | a small framed wall poster of a calm pixel art pine forest with a little wooden cabin and warm lit window at dusk | generated without a frame: the frame of `poster.png` (its four outer rings' colours) put round it |
| `poster_city.png` | 2, 40x56 | a small framed wall poster of a calm pixel art city skyline at night with lit windows and a big moon | its thin dark frame cut off, `poster.png`'s frame put round it (it sank into the black wall) |
| `hanging_plant.png` | 1, 32x56 | a small trailing green plant in a clay pot hanging from a macrame rope holder | hang it from the top edge or a small hook so the rope does not end in the air |
| `wreath.png` | 2, 32x32 | a small round christmas wreath of fir branches with a red bow and a few berries | meant to hang on the window in December |

Not taken: a snowy mountain village poster (the same idea as the forest cabin). Window and windowsill variants (`window_*.png`, `sill_*.png`) were removed from the tree when `room_window` was retired.

## Your year (2026-12-05, `year_shelf.rs`)

PixelLab v2 `create-image-pixflux` from a text prompt alone: `no_background`, single color black outline, medium shading,
medium detail, view side; the prompt ended with ", pixel art, side view, front view, centered, single object, light from
top left, flat solid background, no text, no logos"; negative "text, letters, numbers, logo, brand name, watermark,
people, hands, fingers, game boy, vertical handheld, isometric, angled floor shadow, christmas tree, santa, tinsel".
After: cropped to the picture. Picked from 2-3 seeds each, checked in mock cards at 640x480 and 1024x768 and by a second
model's review.

| File | Seed, size | Prompt start |
|---|---|---|
| `year_blanket.png` | 7126, 80x48 | Neatly folded chunky knitted wool blanket in muted rust and oatmeal cream resting flat, cozy warm cocoa palette |
| `year_camera.png` | 7113, 64x48 | Compact vintage pocket film camera with brushed silver top and warm cocoa leather body, small round glass lens, straight front view |
| `year_corkboard.png` | 7113, 240x144 | Empty horizontal cork pinboard with warm tan cork texture and dark cocoa wooden border frame, straight front view |
| `year_cubby.png` | 7113, 240x160 | Empty rectangular wooden display cubby box with dark walnut outer frame and warm muted amber inner back wall, soft cozy lighting, straight front view |
| `year_desk_lamp.png` | 7126, 96x96 | Vintage curved brass desk lamp facing down-right with warm glowing cream and amber shade light, warm cocoa brown and tangerine gold palette |
| `year_plinth.png` | 7113, 64x32 | Small stepped dark walnut wooden trophy pedestal with a tiny blank warm brass front plate, blank plate |
| `year_tape.png` | 7113, 32x32 | Small angled piece of translucent cream masking tape with a tiny round warm brass pushpin beside it |
## Bookend recoloured (2026-12-05)

`bookend.png` (the older PixelLab bookend, see `pixellab-assets.json`) recoloured by script, no new generation: each pixel's
brightness mapped onto a five-step brass ramp (#2a180e, #6e4620, #a87434, #bd8748, #f2d590; kept out of the trophy's gold, which tests/room_extras.rs tells apart by colour), its base row set to the
darkest step as a contact line. The dark brown one disappeared on the Cabinet's walnut; the shape is unchanged.
## Trophies (2026-12-05, Cozy extras → Trophies; museum photos, `image-to-pixelart`)

Cups for RetroAchievements progress and the console plaque of the Cabinet's Trophies shelf. Each photo was cut out,
its lettering and emblems painted over (a smooth fill, then blurred), converted by PixelLab v2 `image-to-pixelart`,
cut from PixelLab's background with the photo's mask, and then given one metal palette per tier: every pixel's colour
taken from the reference metal at the same brightness rank, PixelLab's shading kept. Pure black outline pixels were warmed
to a dark brown; the platinum cup has a cool pearl sheen on its lighter pixels.

| File | Photo (Wikimedia Commons) | Licence | PixelLab | After |
|---|---|---|---|---|
| `cup_bronze.png`, `cup_silver.png`, `cup_beaten.png` | [Anthony Nelme, Two-Handled Cup, 1961.197.a, Cleveland Museum of Art](https://commons.wikimedia.org/wiki/File:Anthony_Nelme_(British)_-_Two-Handled_Cup_-_1961.197.a_-_Cleveland_Museum_of_Art.jpg) | CC0 | seed 1, 48x40 | bronze palette from the copper conversion of the Bateman cup (seed 2, 66x96); silver from its grey conversion; gold (beaten) from its gold conversion |
| `cup_gold.png`, `cup_platinum.png` | [Peter Bateman, Cup, 1968.30, Cleveland Museum of Art](https://commons.wikimedia.org/wiki/File:Peter_Bateman_-_Cup_-_1968.30_-_Cleveland_Museum_of_Art.tif) | CC0 | gold: seed 1, 44x64 from the photo; platinum: seed 1, 44x64 from the photo made grey | gold palette from the 66x96 conversion (seed 1); 1 px outer outline in dark brown; platinum with the pearl sheen |
| `trophy_plaque.png` | [Image of Curatorial Object 021425zue010, San Diego Air & Space Museum archive](https://commons.wikimedia.org/wiki/File:021425zue010_Image_of_Curatorial_Object_(54689673915).jpg) | Public domain | seed 1, 30x42 | the seal replaced by a plain brass medallion and the engraved plate by a dark one before the conversion; the app paints the plate in the console's colours |

Licences read from the Commons API (`extmetadata` LicenseShortName) on 2026-12-05.

## Firefly lantern

`lantern.png` and `lantern_off.png` (20×34 each, 2027-01-01) share a single Google Nano Banana Pro
(`gemini-3-pro-image`) illustration of a kerosene lantern with a teal frame, brass fittings and a warm flame.
Style references were `../rig/gamecube/pixel_closed.png`, `../rig/snes/pixel_closed.png` and `lamp.png`.
The cropped sprite was sampled onto the prop grid, palette reduced and retouched pixel by pixel.
The daylight variant replaces the flame and amber glass with a cold wick and blue-grey reflections.
