# Interface pictures: sources and licences

The small pixel-art pictures of the interface (`src/ui_art.rs`): the vignettes above an empty page's words, the
handhelds on About, first start and the manual's Controls page, the Settings categories' icons and the Year in
review's stickers. None of them is traced from a photo or copies a product's artwork, and none carries a logo,
a brand name or lettering. Words that go with them (the labels of the Controls picture) are drawn by pocket-ui, so
they are translated like every other text.

## Generated from text prompts (PixelLab)

Made with [PixelLab](https://www.pixellab.ai) `create-image-pixflux` from a text prompt alone (no input image) on
2026-10-27: transparent background, `single color black outline`, `medium shading`, `medium detail`, view `side`,
text guidance 8. Every prompt ended with ", cozy, calm, warm muted colours, soft light, single object, centered,
front view, no text, no letters" (the vignettes, and the `emblem-*` pictures of 2026-10-29 on the fronts of the shelf's
boxes that are not a game) or ", die-cut vinyl sticker with a thick white border, cute, warm
muted colours, single object, centered, no text, no letters, no numbers" (the stickers). Every request, the ones not
used included, with its seed: `pixellab-assets.json`.

| File | Prompt (before the common ending) | Seed | Size asked |
|---|---|---|---|
| `empty-no-games.png` | an empty wooden shelf with a small green plant in a pot on top | 11 | 160x120 |
| `empty-no-favorites.png` | a small paper star resting on an empty soft velvet cushion | 21 | 160x120 |
| `empty-history.png` | an open blank diary notebook with a pencil lying on it | 31 | 160x120 |
| `empty-offline.png` | a small wooden radio with its antenna pushed down and a little moon and stars above it, sleeping | 44 | 160x120 |
| `empty-hotel.png` | a shiny brass service bell on a small wooden reception desk with an hourglass beside it | 53 | 160x120 |
| `empty-screenshots.png` | a retro instant camera with a blank photo lying in front of it | 63 | 160x120 |
| `empty-search.png` | redone 2026-12-05 (the first one was flat and lineless): a brass magnifying glass with a dark wooden handle and a pale blue glass lens with a white glint, leaning against a small open cardboard box (single color black outline; alpha < 200 cleared, cropped to 89x93) | 9 | 160x120 |
| `empty-store.png` | a small closed shop stall with an awning and empty shelves | 81 | 160x120 |
| `empty-nothing-played.png` | a retro handheld game console resting on a cushion with a small blanket, sleeping | 91 | 160x120 |
| `logo.png` | pocket-ui's mark (2026-10-30): "app icon: one retro video game cartridge seen straight from the front, warm grey plastic shell, rounded beveled top shoulders, vertical grip ridges along both sides, a large recessed cream paper label with rounded corners in the upper middle, the bottom edge is narrower and stepped with a row of shiny gold contact pins peeking out, small embossed arrow pointing down below the label, simple bold shapes, centered" (no common ending; 64x64, then cut to 50x52; the request is logged with the logo pack, not in `pixellab-assets.json`); finished by hand: greys turned warm, the label's four stripes and a lowercase "p" painted in, gold contacts in the three windows | 31 | 50x52 |
| `sticker-completed.png` | a small golden trophy cup with a star | 201 | 96x96 |
| `sticker-hundred-hours.png` | a golden hourglass with sparkles | 211 | 96x96 |
| `sticker-ten-games.png` | a small row of game cartridges standing on a shelf with a ribbon | 222 | 96x96 |
| `sticker-streak.png` | a small flame like a candle flame, warm orange | 231 | 96x96 |
| `sticker-came-back.png` | a small bird returning to its birdhouse | 242 | 96x96 |
| `emblem-curator.png` | a tidy little wooden crate holding a row of plain coloured game cartridges, a small brass label holder on its front | 304 | 160x120 |
| `emblem-streaming.png` | a small desktop computer monitor with a game controller resting in front of it | 321 | 160x120 |
| `emblem-sticker.png` | redone 2026-12-05 (the first one read as a dotted card): one small cream paper sticker sheet lying slightly tilted, with four big glossy stickers on it: a gold star, a red heart, a green clover and a blue ribbon rosette, white die-cut borders, the bottom right corner of the sheet peeling up (PixelLab drew the stickers without the sheet; alpha < 200 cleared, cropped to 78x45) | 12 | 160x120 |
| `logo.png` | pocket-ui's mark (2026-10-30): "app icon: one retro video game cartridge seen straight from the front, warm grey plastic shell, rounded beveled top shoulders, vertical grip ridges along both sides, a large recessed cream paper label with rounded corners in the upper middle, the bottom edge is narrower and stepped with a row of shiny gold contact pins peeking out, small embossed arrow pointing down below the label, simple bold shapes, centered" (no common ending; 64x64, then cut to 50x52; the request is logged with the logo pack, not in `pixellab-assets.json`); finished by hand: greys turned warm, the label's four stripes and a lowercase "p" painted in, gold contacts in the three windows | 31 | 50x52 |

What was changed (`tools/finalize.py`): cut to the picture with a 1 px margin, transparency made on/off (solid from
half on); the stickers got the same edge each, 2 px of paper white and 1 px of dark outline, in place of the uneven
borders PixelLab drew. The handheld under the blanket is a generic one with blank buttons.

Licence: PixelLab's terms (read 2026-10-22, see `NOTICE.md`) give the user the copyright in what is created and let
it be used and distributed for any purpose. The pictures ship with pocket-ui under GPL-2.0-or-later.

## Made from photographs (PixelLab)

| File | What | Photos |
|---|---|---|
| `emblem-justplay.png` | Just Play's front on the shelf (2026-11-03): a game cartridge with a big red play triangle on its label and a blue and a green die in front, for "one press, a game picked for you" | the three below |

Made the way `assets/systems` and `assets/media/game` were (see their SOURCES.md): the photos' lettering painted over,
then PixelLab `image-to-pixelart` (v2, `assets/media/game/tools/pixellab_i2p.py`, default strength, output about 104 px
on the long side), the backdrop flooded away and every pixel made opaque or clear (`tools/justplay_finish.py`). Three
candidates were made, one conversion each (the requests with their usage: `pixellab-justplay-log.jsonl`; A the cartridge alone, B the cartridge with dice, C the joystick); B was kept. The prepared
photos are made by `tools/justplay_prep.py`: the cartridge's Atari label and the logo on its underside are painted
over (a plain cream label with a red triangle, drawn by the script), the two dice are cut out of the dice photo by
colour. The joystick (candidate C) was not used, nothing of it ships. The generic cartridge is no console's shell:
the Atari 5200 cartridge was chosen because its shape carries no Nintendo or other current trademark, and its name
is gone.

All photos are on Wikimedia Commons; the licence was read from the Commons API (`extmetadata.LicenseShortName`) and
on each file page on 2026-11-03. The 1280 px thumbnails were used.

| Used for | Commons file page | Author | Licence on Commons | Checked |
|---|---|---|---|---|
| the cartridge (A, B) | https://commons.wikimedia.org/wiki/File:Atari-5200-Cartridge.jpg | Evan-Amos | Public domain | 2026-11-03 |
| the two dice (B) | https://commons.wikimedia.org/wiki/File:Colorful_dices_on_wooden_background_(41903826620).jpg | Ready Elements (Flickr 41903826620) | CC0 | 2026-11-03 |
| the joystick (C, not shipped) | https://commons.wikimedia.org/wiki/File:Atari-2600-Joystick.jpg | Evan-Amos | Public domain | 2026-11-03 |

## Drawn for this project

| File | What | Tool |
|---|---|---|
| `device-miniv2.png` | Retroid Pocket Mini V2, front | `tools/draw_devices.py` |
| `device-miniv1.png` | Retroid Pocket Mini (V1): the same shell, a 4:3 screen | the same |
| `device-rp5.png` | Retroid Pocket 5 | the same |
| `device-flip2.png` | Retroid Pocket Flip 2, opened | the same |
| `device-rp6.png` | Retroid Pocket 6 | the same |
| `device-nova.png` | Retroid Pocket Nova | the same |
| `anchors.json` | Where each control of the Mini V2 picture is, for the Controls page's labels (copied into `src/ui_art.rs`, a test keeps them equal) | the same |
| `icon-*.png` | The Settings categories: a half-dark circle (Look & feel), a game pad (Playing), a cartridge (Games), a Wi-Fi fan (Connections), a cog (System); the phone tabs add a star (Favourites), a magnifying glass (Search) and a crate of cartridges (Curator); 16 x 16, white on clear, painted in the row's colour | `tools/draw_icons.py` |

The handhelds are drawn in pixels from their published proportions (body size, screen size and aspect ratio, where
the D-pad, face buttons, sticks and small buttons sit), in the style of `assets/systems`: one dark outline pixel,
three or four tones a material, a light rim where the shell is dark. No photo was traced; the screens show
pocket-ui's own shelf; there are no logos and no letters on the buttons (the Controls page writes them on). Licence:
GPL-2.0-or-later, like pocket-ui. No PixelLab generations were spent on them.

## New milestone stickers (2026-12-03, for 0.9; not wired into the code yet)

Same endpoint and settings as the stickers above (`create-image-pixflux`, 96x96, single color black outline, medium
shading, medium detail, `view` side), prompt + ", die-cut vinyl sticker with a thick white border, cute, warm muted
colours, single object, centered, no text, no letters, no numbers". Two seeds each, reviewed against the existing ones.
Finish: `tools/milestones_09.py` (cut, palette <= 48; fixes after review at its end).

| File | Meant for | Prompt start | Seed | After |
|---|---|---|---|---|
| `sticker-explorer.png` | every system played | a small globe on a stand with a tiny paper airplane | 2 | blue specks in the border whitened, 1-px dark outline outside the border |
| `sticker-marathon.png` | a long session | a small steaming coffee mug next to a tiny game controller | 1 | black steam lines to warm grey, outer outline |
| `sticker-night-owl.png` | playing late | a small sleepy owl sitting on a crescent moon | 1 | 2-px white die-cut border + 1-px dark outline added (the generator left it out) |
| `sticker-year.png` | the year in review | a small wrapped gift box with a ribbon and a tiny star | 2 | border added as night-owl, dark brown inner outline where the box meets it, cream warmed |

## New shelf emblems (2026-12-04, for 0.9; not wired into the code yet)

For the boxes on the shelf that today borrow an empty page's vignette or have none (`app_cabinet::emblem`): same
endpoint, settings and common prompt ending as the `emblem-*` pictures above, 160x120, two seeds each, reviewed.
Finish `tools/emblems_09.py` (cut, palette <= 48; after review a dark 1-px outline on series and review).

| File | Meant for | Prompt (before the common ending) | Seed |
|---|---|---|---|
| `emblem-collection.png` | a smart shelf (e.g. Racing) | a small stack of three plain game cartridges tied together with a red ribbon bow | 1 |
| `emblem-series.png` | a series | three matching game boxes standing in a row with identical coloured spines and a bookmark ribbon | 1 |
| `emblem-review.png` | the year in review | a small desk calendar with a gold star sticker on its page | 1 |
| `emblem-rediscover.png` | rediscover | a small open wooden treasure chest with a plain game cartridge inside and a little sparkle | 1 |
| `emblem-recent.png` | recently played | a plain game cartridge leaning against a small round alarm clock | 2 |

Dropped: a pocket watch beside a cartridge for History (two loose pieces, and the same idea as recent; History keeps
the notebook).

## More empty-page vignettes and milestone stickers (2026-12-04, for 0.9; not wired in yet)

Same settings as above (vignettes 160x120 with the vignette ending, stickers 96x96 with the sticker ending), two seeds
each; `tools/ui_round2_09.py` (cut, palette; a sticker without a mostly white outer ring gets the 2-px white border and
1-px dark outline, the others a 1-px dark outline).

| File | Meant for | Prompt (before the common ending) | Seed |
|---|---|---|---|
| `empty-achievements.png` | no achievements yet | a small empty wooden display shelf with one little dusty bronze plaque waiting | 2 |
| `empty-manual.png` | no manual for this game | a closed thin instruction booklet with a red bookmark ribbon and a small magnifying glass resting on it | 2 |
| `empty-series.png` | no series yet | a pair of wooden bookends standing with an empty gap between them | 2 |
| `sticker-anniversary.png` | a year with pocket-ui | a small slice of birthday cake with one candle | 2 |
| `sticker-earlybird.png` | playing early in the morning | a small bird singing on a branch in front of a rising sun (border added) | 1 |
| `sticker-rainyday.png` | a rainy-day session | a small open umbrella with a few raindrops (border added) | 1 |

Dropped: a sync vignette (two tiny unclear clouds), a holiday snowflake sticker (empty face, smudged rim).

## Empty-page vignettes for the pages without a picture (2026-12-04, for 0.9; not wired in yet)

Rule: every view shows something visible and understandable when data is missing. The list comes from the
code (pages that draw only words when empty, or borrow an unrelated vignette): `backup_page` (no saves or states),
`app_storage` (no games on the SD card, no hidden games), `app_test_buttons`/`app_controllers` (no controller),
`app_bluetooth` (no devices found), `app_tools` (no tools), `app_ports` (no ports). Same settings and vignette ending
as above, 160x120, two seeds each (a second round for saves and the SD card); `tools/empty_vignettes_09.py`, fixes in
`tools/empty_vignettes_fix_09.py` (dark parts lifted so they read on the black page).

| File | For | Prompt (before the common ending) | Seed |
|---|---|---|---|
| `empty-saves.png` | no saves or states | a small grey plastic game memory card standing upright with a ribbed grip at the top and an empty paper label | 3 |
| `empty-sdcard.png` | no games on the SD card | a large blue SD memory card standing upright next to an empty open cardboard box | 3 |
| `empty-controller.png` | no controller | a game controller lying on its own with its unplugged cable curled loosely beside it (lifted, the cable light grey) | 1 |
| `empty-bluetooth.png` | no Bluetooth devices found | a pair of wireless headphones resting next to a small magnifying glass (lifted) | 1 |
| `empty-tools.png` | no tools | an open empty wooden toolbox | 2 |
| `empty-hidden.png` | no hidden games | a small closed red curtain hanging in front of a little wooden shelf | 2 |
| `empty-ports.png` | no ports | a small open cardboard box with a floppy disk and a little wrench inside | 1 |

Not kept: no covers (four tries: a blank notepad, then twice a well-known handheld), a game console without games (a
well-known handheld), an empty sieve for "nothing matches these filters" (unclear).

## Milestone stickers for the History cards without one (2026-12-04)

`history_page::card_art` gives no sticker to the top game, genres, first game, longest session and "you might like
next" cards. Sticker settings as above, 96x96, two seeds; `tools/milestones2_09.py`. For the longest session the
`sticker-marathon.png` already on main fits.

| File | Card | Prompt (before the common ending) | Seed |
|---|---|---|---|
| `sticker-topgame.png` | top game | a small golden crown with three little gems | 3 |
| `sticker-genres.png` | genres | a small wooden painter's palette with a few round dabs of different colours (border added) | 4 |
| `sticker-first.png` | first game | a tiny green sprout with two round leaves growing from a small terracotta pot, dark outline | 3 |
| `sticker-next.png` | you might like next | a small wooden signpost with two blank arrow-shaped signs pointing right (border added) | 4 |

## Your year's new stickers (2026-12-05)

PixelLab v2 `create-image-pixflux` as the props of `assets/media/props/SOURCES.md` ("Your year"), 80x80, seed 7113, then
cropped. The year's other stickers (`sticker-first`, `-topgame`, `-night-owl`, `-earlybird`, `-marathon`, `-genres`) are
the ones above, now painted by the year's cards.

| File | Prompt start |
|---|---|
| `sticker-rosette.png` | Cute die cut sticker with thick white sticker border and black outer outline, warm tangerine and gold pleated award rosette ribbon with a star in the center, warm cocoa palette |
| `sticker-sleep.png` | Cute die cut sticker with thick white sticker border and black outer outline, glowing warm amber crescent moon resting on a small cream pillow, warm cocoa palette |
| `sticker-weekend.png` | Cute die cut sticker with thick white sticker border and black outer outline, cozy terracotta armchair cushion with a small steaming cream teacup beside it, warm cocoa palette |

## Pocket Media's emblem (2026-12-28)

| File | Meant for | Picture |
|---|---|---|
| `emblem-media.png` | Pocket Media's front on the shelf | a slate cinema clapperboard with cream and coral stripes and a golden play triangle, a brass film reel and a cream and tangerine audio cassette in front of it, no text, no letters, warm cocoa palette, thin dark outline |

Made with Google's Gemini image model from a text prompt, with a sheet of the emblems above as the reference for its style.
Finished with a script: the green ground cut out, each 8x8 block brought down to one pixel, 28 colours, the outline closed, the
clapperboard's three rivets and the reel's holes cleaned up, 94x91.
