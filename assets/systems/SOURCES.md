# System pictures: sources and licences

## Night Express

The day and night valley views in `assets/media/room/express/` use original
ImageGen scenery. The train and viaduct are hand-pixelled. The lamp and
suitcase use original ImageGen artwork. The velvet curtain and station clock
come from the original Nano Banana compartment artwork. All pieces use
limited palettes and opaque or transparent pixels. The dial hands, brass
trim and woodwork are drawn in the room renderer.

## Firefly lantern

The lit and unlit lantern in `../media/props/` share one Nano Banana Pro illustration.
[Source and pixel work](../media/props/SOURCES.md#firefly-lantern).

## Shelf companions

The Jack Russell and Maltese in `../media/props/` are original pixel drawings on the tabby grids.
Each has three breathing frames, a portrait and four frames beside a record player.

## NEC PC-98

`pc-9800.png` is an original illustration of a PC-9801 with twin upright floppy drives.
OpenAI GPT Image 2 generated the draft from a text prompt, without a photograph or logo.
The final sprite uses a 184 by 175 pixel grid, a reduced palette, a dark outline and binary alpha.
The screen, lights and drive slots were retouched at sprite size.

## Console colours (2026-11-12)

`colours/gba-milky.png`, `colours/gba-pink.png` and `colours/gbc-dandelion.png` (shelf and console page) and the insert
scene bases `../media/rig/gba-milky/`, `gba-pink/`, `gbc-dandelion/` are PixelLab image-to-pixelart conversions of photos
of the real consoles in that colour, Evan-Amos, public domain (Commons API, 2026-11-12), brand lettering painted out
with the plastic round it, the photo placed in the pose of the original so the original's `rig.json` fits.

| Colour | Commons file page | Author | Licence on Commons | Checked |
|---|---|---|---|---|
| gba-milky | https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Milky-Blue-FL.jpg | Evan-Amos | Public domain | 2026-11-12 |
| gba-pink | https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Pink-FL.jpg | Evan-Amos | Public domain | 2026-11-12 |
| gbc-dandelion | https://commons.wikimedia.org/wiki/File:Game-Boy-Color-Yellow.jpg | Evan-Amos | Public domain | 2026-11-12 |

PixelLab credits (probe, 2026-11-12): 6 for the two Advance colours; 16 for the Game Boy Color work, which also made a
Teal that is not built in (a hue-turned photo, not a real teal console).

## Console colours 2 (2026-11-13): N64 Ice Blue, N64 Jungle Green, GameCube Jet Black

`colours/n64-iceblue.png`, `colours/n64-jungle.png`, `colours/gamecube-jetblack.png` and the insert scene pictures
`../media/rig/n64-iceblue/` and `n64-jungle/` (`base.png`, `over.png`), `../media/rig/gamecube-jetblack/` (`base.png`,
`top.png`, `under.png`) are PixelLab image-to-pixelart conversions of retouched photos, never drawn in code, brand lettering
painted out with the plastic round it. The **picture** is the original's public-domain photo (Evan-Amos); the **colour** of
the plastic is measured from a photo of the real console in that colour (brightness-rank matching of the shell's plastic;
cartridge, ports and buttons kept; no picture content is taken from the colour photo). The original's `rig.json` fits.

| Colour | Picture from (Public domain, Evan-Amos) | Colour of the plastic measured from | Author | Licence on Commons | Checked |
|---|---|---|---|---|---|
| n64-iceblue | https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg | https://commons.wikimedia.org/wiki/File:N64_Clear_Blue_with_Super_Mario_64_20100603.jpg | Noa Kosanovic | CC BY 3.0 | 2026-11-13 |
| n64-jungle | https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg | https://commons.wikimedia.org/wiki/File:Jungle_green_Nintendo_64_(10448842084).jpg | Valentin Kozin | CC BY 2.0 | 2026-11-13 |
| gamecube-jetblack | https://commons.wikimedia.org/wiki/File:GameCube-Set.jpg and the GameCube rig photos (`../media/rig/SOURCES.md`) | https://commons.wikimedia.org/wiki/File:12_Gamecubes.JPG | Ursinx | CC BY-SA 4.0 | 2026-11-13 |

Credits for the credits page: "N64 Clear Blue with Super Mario 64" by Noa Kosanovic, CC BY 3.0; "Jungle green Nintendo 64" by
Valentin Kozin, CC BY 2.0; "12 Gamecubes" by Ursinx, CC BY-SA 4.0 (colour measured; the pictures are Evan-Amos's public-domain
photos, changed).

## Optional Game Boy Advance SP (2026-11-08)

`gba-sp.png` is a photo-derived **CC0 1.0** asset, **modified via PixelLab** from
[Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg),
Evan-Amos, public domain (PD-self), photo retouch SerhioMagpie. Two photo conversions in total for the
SP: this open console and the outer lid described in [the rig sources](../media/rig/SOURCES.md#gba-sp).
The source photo contains a flush cartridge. PixelLab masked inpainting removes it and supplies the dark empty port; the original photographed blue rim is preserved. The lettering was removed using adjacent photographed plastic, the white background cut away.
`tools/sp_photo.py` prepares both photographs and `tools/sp_finish.py` separates and registers the
lid to its photographed hinge; no replacement console was drawn from code; the empty-port edit is confined to the photographed cartridge face.
Every derived file is listed in [NOTICE.md](../../NOTICE.md#optional-game-boy-advance-sp-pictures).

The original PD/CC0 sources were selected after reviewing the Commons Game Boy Advance SP category,
including the CC0 open and closed Tribal Edition photographs by Benoît Prieur and the CC0 open SP
by TylerMascola. The latter's worn finish and the oblique Tribal open view were less suitable than
the clean Evan-Amos front photo. No CC BY-SA console source was needed.

Each system card on the shelf shows a pixel-art picture of the console (`<system id>.png`, compiled into
pocket-ui by `src/system_art.rs`). The pictures show the hardware only so that the system can be recognised
at a glance. Every logo, brand name and product name printed on the hardware or its controller has been
painted over, so the pictures carry no trademarks. Names such as "Game Boy" or "Mega Drive" belong to their
owners and appear in pocket-ui only as plain text labels.

## Phone games (2026-11-14)

`j2me.png` (128x318) is a PixelLab image-to-pixelart conversion (seed 3) of Evan Amos's public-domain photo of a Nokia
5125, with the NOKIA lettering on the faceplate painted out with the faceplate round it, so it stands for any phone of
the 2000s; the photo's outline cuts it out. PixelLab credits: 2.

## Photos

All photos are by Evan Amos on Wikimedia Commons. The licence was read from the Commons API
(`extmetadata.LicenseShortName`) on 2026-10-22 (the rows dated 2026-10-27 on that day), and the file pages were checked as well. The 1280 px
thumbnail of each was used.

| System | Commons file page | Author | Licence on Commons | Checked |
|---|---|---|---|---|
| 3do | https://commons.wikimedia.org/wiki/File:3DO-GDO-101M-Console-Set.png | Evan-Amos | Public domain | 2026-10-27 |
| 3ds | https://commons.wikimedia.org/wiki/File:Nintendo-3DS-AquaOpen.jpg | Evan-Amos | Public domain | 2026-10-22 |
| atari2600 | https://commons.wikimedia.org/wiki/File:Atari-2600-Wood-4Sw-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| atari7800 | https://commons.wikimedia.org/wiki/File:Atari-7800-Console-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| atarijaguar | https://commons.wikimedia.org/wiki/File:Atari-Jaguar-Bare-HL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| atarilynx | https://commons.wikimedia.org/wiki/File:Atari-Lynx-Handheld-Angled.jpg | Evan-Amos | Public domain | 2026-10-27 |
| colecovision | https://commons.wikimedia.org/wiki/File:ColecoVision-Console-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| dreamcast | https://commons.wikimedia.org/wiki/File:Sega-Dreamcast-Console-FL.jpg | Evan-Amos | Public domain | 2026-10-22 |
| fds | https://commons.wikimedia.org/wiki/File:Nintendo-Famicom-Disk-System.jpg | Evan-Amos | Public domain | 2026-10-27 |
| gamecube | https://commons.wikimedia.org/wiki/File:GameCube-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| j2me | https://commons.wikimedia.org/wiki/File:Nokia-5125-Cobalt-Front-Upright.jpg | Evan-Amos | Public domain | 2026-11-14 |
| gamegear | https://commons.wikimedia.org/wiki/File:Game-Gear-Handheld.jpg | Evan-Amos | Public domain | 2026-10-22 |
| gb | https://commons.wikimedia.org/wiki/File:Game-Boy-FL.jpg | Evan-Amos | Public domain | 2026-10-22 |
| gba | https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Purple-FL.jpg | Evan-Amos | Public domain | 2026-10-22 |
| gbc | https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Color-FL.jpg | Evan-Amos | Public domain | 2026-10-22 |
| intellivision | https://commons.wikimedia.org/wiki/File:Mattel-Intellivision-Console-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| mastersystem | https://commons.wikimedia.org/wiki/File:Sega-Master-System-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| megadrive | https://commons.wikimedia.org/wiki/File:Sega-Mega-Drive-JP-Mk1-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| n64 | https://commons.wikimedia.org/wiki/File:N64-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| nds | https://commons.wikimedia.org/wiki/File:Nintendo-DS-Fat-Blue.jpg | Evan-Amos | Public domain | 2026-10-22 |
| neocd | https://commons.wikimedia.org/wiki/File:Neo-Geo-CD-TopLoader-wController-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| neogeo | https://commons.wikimedia.org/wiki/File:Neo-Geo-AES-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| nes | https://commons.wikimedia.org/wiki/File:NES-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| ngpc | https://commons.wikimedia.org/wiki/File:Neo-Geo-Pocket-Color-Blue-Left.jpg | Evan-Amos | Public domain | 2026-10-27 |
| pcengine | https://commons.wikimedia.org/wiki/File:PC-Engine-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| pcenginecd | https://commons.wikimedia.org/wiki/File:NEC-TurboGrafx-16-CD-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| ps2 | https://commons.wikimedia.org/wiki/File:PS2-Fat-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| psp | https://commons.wikimedia.org/wiki/File:Psp-1000.jpg | Evan-Amos | Public domain | 2026-10-22 |
| psx | https://commons.wikimedia.org/wiki/File:PSX-Console-wController.jpg | Evan-Amos | Public domain | 2026-10-22 |
| sega32x | https://commons.wikimedia.org/wiki/File:Sega-Genesis-Model2-32X.jpg | Evan-Amos | Public domain | 2026-10-27 |
| segacd | https://commons.wikimedia.org/wiki/File:Sega-CD-Model1-Set.jpg | Evan-Amos | Public domain | 2026-10-27 |
| sg-1000 | https://commons.wikimedia.org/wiki/File:Sega-SG-1000-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| snes-us | https://commons.wikimedia.org/wiki/File:SNES-Mod1-Console-Set.jpg | Evan-Amos | Public domain | 2026-10-22 |
| snes | https://commons.wikimedia.org/wiki/File:Nintendo-Super-Famicom-Set-FL.jpg | Evan-Amos | Public domain | 2026-12-09 |
| famicom | https://commons.wikimedia.org/wiki/File:Nintendo-Famicom-Console-Set-FL.jpg | Evan-Amos | Public domain | 2026-12-09 |
| tg16 | https://commons.wikimedia.org/wiki/File:TurboGrafx16-Console-Set.jpg | Evan-Amos | Public domain | 2026-12-09 |
| vectrex | https://commons.wikimedia.org/wiki/File:GCE-Vectrex-Bare-FL.jpg | Evan-Amos | Public domain | 2026-10-27 |
| virtualboy | https://commons.wikimedia.org/wiki/File:Virtual-Boy-Set.png | Evan-Amos | Public domain | 2026-10-27 |
| wii | https://commons.wikimedia.org/wiki/File:Wii-console.jpg | Evan-Amos | Public domain | 2026-10-22 |
| wonderswan | https://commons.wikimedia.org/wiki/File:WonderSwan-Black-Left.jpg | Evan-Amos | Public domain | 2026-10-22 |
| psvita | https://commons.wikimedia.org/wiki/File:PlayStation-Vita-1101-FL.jpg | Evan-Amos | Public domain | 2026-10-29 |
| xbox | https://commons.wikimedia.org/wiki/File:Xbox-Console-FL.jpg | Evan-Amos | Public domain | 2026-10-28 |
| ps3 | https://commons.wikimedia.org/wiki/File:Sony-PlayStation-3-CECHA01-Console-FL.jpg | Evan-Amos | Public domain | 2026-12-11 |
| wiiu | https://commons.wikimedia.org/wiki/File:Nintendo-Wii-U-Console-FL.jpg | Evan-Amos | Public domain | 2026-12-11 |
| c64 | https://commons.wikimedia.org/wiki/File:Commodore-64-Computer-FL.jpg | Evan-Amos | Public domain | 2026-11-02 |
| atari800 | https://commons.wikimedia.org/wiki/File:Atari-800-Computer-FL.jpg | Evan-Amos | Public domain | 2026-11-02 |
| atari5200 | https://commons.wikimedia.org/wiki/File:Atari-5200-4-Port-Console-FL.jpg | Evan-Amos | Public domain | 2026-11-02 |
| amiga | https://commons.wikimedia.org/wiki/File:Amiga_500_Plus_(white_background).jpg | Sernot (it.wikipedia), retouched by Ubcule | Public domain | 2026-11-02 |
| zxspectrum | https://commons.wikimedia.org/wiki/File:ZX_Spectrum_Plus2_(retouched).jpg | StuartBrady ("Photographed by StuartBrady. Public domain.", his upload comment of 2005-12-30), retouched by Ubcule | Public domain | 2026-11-02 |
| pc (DOS, 0.9; before: two floppy disks drawn in pixels) | https://commons.wikimedia.org/wiki/File:IBMPS1.jpg (an IBM PS/1, 1990: beige monitor on its base with a 3.5-inch drive, keyboard) | Kungfoocow369 (English Wikipedia) | Public domain | 2026-12-05 |
| scene/c64 (the C64's start only, 0.9) | `c64.png` above, unchanged, and https://commons.wikimedia.org/wiki/File:Commodore-64-1541-Floppy-Drive-01.jpg (its 1541 floppy drive) | Evan-Amos | Public domain | 2026-12-05 |
| arcade | https://commons.wikimedia.org/wiki/File:Sega_astro_city_candy_cab.jpg | The real dog god (own work, uploaded 2010-01-13) | Public domain (PD-self) | 2026-11-11 |

The first Dreamcast choice, `Dreamcast-Console-Set.jpg`, is CC BY-SA 3.0 on Commons, so the public-domain
`Sega-Dreamcast-Console-FL.jpg` (console without controller) was used instead.

The pictures for `wii` (the console standing upright, with a Wiimote and its strap) and `3ds` (the original
Nintendo 3DS, opened) cover the aliases `wiiware` and `n3ds` as well. The 3ds photo carries no logo, only the
labels SELECT, HOME, START, POWER and OFF, which were painted over because the pixel conversion turned them
into noise. On the Wii photo the white Wiimote stands in front of the white console, so the object mask
misses the top of the remote: `tools/cutout.py` was run with `--fill 505,262,665,320` to keep it. The Wii
and Nintendo logos, the ATI logo, the POWER, RESET and HOME labels and the "Wii" lettering on the console and
on the Wiimote were removed.

Fifteen pictures were added on 2026-10-27 the same way: `segacd` (the Model 1, the Mega Drive with the CD unit
under it; it also stands for the `megacd` folder), `sega32x` (the 32X on a Model 2 Mega Drive), `pcenginecd` (the
TurboGrafx-CD with its interface unit; also `tg16cd`), `neogeo` (the AES console), `neocd` (the top-loader with its
pad), `atarilynx`, `atari7800`, `ngpc` (also the `ngp` folder, as the WonderSwan picture covers the WonderSwan
Color), `virtualboy`, `atarijaguar`, `3do` (the GoldStar model with its pad), `fds` (the Disk System under a
Famicom), `colecovision`, `intellivision` and `vectrex`. A Sega CD picture made a little earlier on this machine
without PixelLab was replaced by a PixelLab conversion, so it matches the others. Some of Evan Amos's photos of these
consoles are CC BY-SA 3.0 on Commons (the "Console-Set" photos of the 7800, Jaguar, Intellivision and Vectrex, and the
JPEG copies of the Virtual Boy and 3DO photos); in each case the public-domain file in the table was taken instead.
The two PNG photos (`3do`, `virtualboy`) have a transparent background; it was filled with white before step 1. The
lettering removed: SEGA, GENESIS, 16-BIT and the red band on the Sega CD lid, the SEGA CD and SEGA marks on its tray;
SUPER 32X and SEGA; the TurboGrafx logo and NEC labels; NEO GEO, SNK and the AES/CD lettering; LYNX, ATARI and the
orange button labels on the Lynx; the Atari 7800 logo; NEO GEO POCKET COLOR and SNK; VIRTUAL BOY and Nintendo on
the visor, the pad and the stand; JAGUAR and ATARI; 3DO and GoldStar; FAMILY COMPUTER, Nintendo and the Disk System
lettering; COLECOVISION and the Coleco badge; INTELLIVISION / Mattel Electronics; the Vectrex lettering. For
slanted strips of lettering `tools/fix.py` takes a polygon (`poly`) instead of a box.

The `xbox` picture (added 2026-10-28; the original Xbox, console only) was made the same way from `Xbox-Console-FL.jpg`. The Xbox
lettering on the jewel and on the front plate was painted over, as were the small markings on the front and the back edge.
PixelLab made three conversions (3 credits); the first was kept, the two others are in `assets/pixellab/_check/`.

The `psvita` picture (added 2026-10-29; the first PS Vita, PCH-1000) was made the same way from `PlayStation-Vita-1101-FL.jpg`. The SONY and PS VITA lettering and the PlayStation symbol on the button were painted over on the photo before the conversion. PixelLab made one conversion (1 credit); the rim step (`tools/rim.py`) was applied because the picture is almost entirely dark.

The `ps3` (the slim PS3, console only) and `wiiu` (the Wii U console, standing flat, without the GamePad) pictures (added 2026-11-02) were made the same way. On the photos the "PS3" embossing, SONY and the PlayStation symbol, the Nintendo logo and the "Wii U" lettering were painted over before the conversion (a fill from the plastic round each box). PixelLab made one conversion each (2 credits); the rim step (`tools/rim.py`) was applied because both are almost entirely dark, and `tools/fix.py` filled a black patch the conversion left on the PS3's top.
`saturn` (added 2026-11-02) is the shut console of the Saturn rig (`assets/media/rig/saturn`: base, lid and front parts composed, 255 colours), no conversion of its own.


The computers (added 2026-11-02): `c64`, `atari800`, `atari5200`, `amiga` (an Amiga 500 Plus, also standing for the CD32 and the other Amigas) and `zxspectrum` (the +2). The brand lettering on the photos (Commodore, Atari, AMIGA, Sinclair, ZX Spectrum, Datacorder) was painted over on the photo before the conversion, by a fill from the plastic round each shape (limited to the object), and `tools/rim.py` was applied to the dark ones. PixelLab made one conversion each (5 credits). The ZX Spectrum came out navy and was desaturated to grey after the conversion. Checked against the Commons file pages and their histories on 2026-11-02: the three Evan Amos photos carry his own `PD-self`; the Amiga's original is Sernot's own work (`PD-user-it`, moved from it.wikipedia) and the white-background file only removes the background; the ZX Spectrum's original was uploaded by StuartBrady on 2005-12-30 with the comment "Photographed by StuartBrady. Public domain." (Commons marks the author "assumed" only because the file has no formal author field), and Ubcule's retouched version builds on it. Not made, for want of a clearly public-domain photo of the plain machine: MSX, Atari ST, Amstrad CPC (the Commons photos are CC BY or CC BY-SA, or show a shelf of other things).

What was changed in every picture above:

1. **Crop.** The photo was cropped to the object with a 3 % margin and scaled to 1280 px on its long side
   (`tools/prep.py`). The nes, snes, psx and n64 photos were used uncropped.
2. **Pixel-art conversion.** PixelLab `image-to-pixelart`, output a fifth of the input (about 256 px on the
   long side). The settings are in `pixellab-assets.json`.
3. **Background removed.** A flood fill from the image border, guarded by an object mask taken from the photo
   so that white plastic is not cut away, followed by removal of the light edge left by the photo backdrop
   (`tools/cutout.py`, `tools/fix.py`).
4. **Logos and brand text removed.** Every logo, brand name, product name and model lettering on the
   console and the controller was repainted with the surrounding plastic colour (`tools/fix.py`, with one
   entry per area in `tools/cleanup-ops.json`).
5. **Stored** as a lossless palette PNG with on/off transparency (`tools/finalize.py`).

Plain function labels such as START, SELECT, POWER and the A/B button letters were left where they are
too small to read. The coloured face buttons of the PlayStation-family controllers keep their colours.

## Generated from text (SuperGrafx, Pokémon mini)

Commons has no public-domain photo of these two (Evan Amos's photos of the SuperGrafx are CC BY-SA 3.0, the others
CC BY or CC BY-SA; of the Pokémon mini there are only CC BY-SA photos), and a CC BY-SA photo converted to pixels would
bring its share-alike condition into the pictures. So `supergrafx.png` and `pokemini.png` are **generated from text**:
PixelLab `create-image-pixflux` (v2) from a text prompt alone, **no photo and no input image of any kind**, on
2026-10-27: transparent background asked for, `single color black outline`, `medium shading`, `medium detail`, view
`high top-down`, direction `south`, text guidance 8. Eleven requests in all (5 for the Pokémon mini and 6 for the
SuperGrafx, one generation each, 11 credits from the "reserve" row of the shared budget); the two that were used are in
the table, every request with its prompt and seed is in `pixellab-assets.json` (keys `t_sg_*`, `t_pm_*`, `t_pmL_*`).
The first three Pokémon mini requests (192x160, a blue handheld) came out only 134 px big, below the 150 px the
pictures' test wants, so it was asked again on a 256x224 canvas.

| File | Prompt | Seed | Size asked | Request |
|---|---|---|---|---|
| `supergrafx.png` | a wide low black plastic retro home video game console, boxy with slightly sloped top, a horizontal card slot on the top, seen from the front at a three-quarter angle, next to a small black rectangular game pad with a cross d-pad, two red round buttons and a cable plugged into the console, matte dark charcoal, no logo, no text, no letters | 15 | 256x160 | `t_sg_15` |
| `pokemini.png` | a tiny rounded pocket handheld game console in translucent blue plastic, small grey LCD screen on the upper part, a small cross d-pad on the left, two small round buttons on the right, a small cartridge slot on top, seen from the front slightly from above, no logo, no text, no letters, single object | 24 | 256x224 | `t_pmL_24` |

What was changed (`tools/text_art.py make`): both came back on an opaque white backdrop (the SuperGrafx with a light grey
drop shadow as well), which a flood fill from the border removed. The SuperGrafx: the lettering the generator had
invented on the console's lid (a white word and a red one, and red specks) and the white inside the cable's loop were
repainted with the surrounding plastic colour, and it got the one-pixel light rim by name (below). The Pokémon mini
needed nothing else; it has no lettering. Both were stored as lossless palette PNGs.

What they are and are not: these are pictures *in the style of* the others (one-pixel dark outline, flat shading, about
25 to 65 colours), **not** pictures of the real hardware. The SuperGrafx is a generic black console with a card slot
and a pad with two red buttons; the real console's shape and its pad differ in the details. The Pokémon mini is a
generic light-blue handheld with a screen, a D-pad and two buttons (it looks more like a Game Boy than like the real
thing); it carries no Pokémon artwork and no lettering. They are there so that the two systems are recognised as "a
console" and "a handheld" on the shelf. Neither shows a logo or a brand name; the names "SuperGrafx" and "Pokémon
mini" appear in pocket-ui only as text.

Licence: PixelLab's terms (see `NOTICE.md`) give the user the copyright in what is created; with no photo behind
them, nothing of Evan Amos's or anyone else's is in these two. They ship under GPL-2.0-or-later like the others.

## Systems without hardware

| System | Source | Licence | What was changed |
|---|---|---|---|
| pico-8 | Drawn for this project: a generic cartridge with a blank picture label (`tools/draw_generic.py`) | GPL-2.0-or-later, like pocket-ui | Pixel-art conversion, background removed |
| ports | Drawn for this project: a folder holding three generic cartridges (`tools/draw_generic.py`) | GPL-2.0-or-later, like pocket-ui | Pixel-art conversion, background removed |

PICO-8 is a fantasy console and the Ports entry holds PC games, so neither has a device to picture.
Neither drawing copies a real product or carries a logo.

| System | Source | Licence | What was changed |
|---|---|---|---|
| scummvm | Drawn for this project: a beige CRT monitor showing a plain adventure scene, a pointer and blank verb bars | GPL-2.0-or-later | The same |
| tic-80 | Drawn for this project: a small handheld computer whose screen shows a 16 colour palette | GPL-2.0-or-later | The same |
| streaming | Drawn for this project: a monitor with a play triangle, radio waves and a small handheld; used by the "PC streaming" row in Settings > Games > Systems on the shelf | GPL-2.0-or-later | The same |

DOS has no console, ScummVM and TIC-80 are software, and "PC streaming" is an app, so none has a device to
photograph (Evan Amos's Commons photos cover consoles; an IBM PC photo would have shown a brand's logo and
case). The three were drawn instead, in the style of the converted photos next to them: a one pixel dark outline,
three or four tones a material, transparent background. No lettering, no logos: the screens and the verb bars
are blank. PICO-8 already had its cartridge (above) and was left as it is. PixelLab was not
used for them, so no generations were spent.

## Regional consoles (2026-12-09)

The consoles sold under two names show the console of the name chosen under Settings > Look > Cozy extras
(`system_art::regional`): `snes.png` is the Super Famicom-shaped SNES (SNES and Super Famicom; the PAL SNES has that
shape), `snes-us.png` the US SNES (the earlier `snes.png`, unchanged), `famicom.png` the Famicom and `tg16.png` the
TurboGrafx-16. The three new pictures are PixelLab image-to-pixelart conversions of the photos in the table above, made
as the others were (`tools/prep.py`, `tools/cutout.py`, `tools/finalize.py`, the TurboGrafx-16 with `tools/rim.py`).
Painted over on the photo first, with the plastic round it: the Nintendo and Super Famicom lettering and the colour
logo on the console and the pad; the FAMILY COMPUTER and Nintendo lettering on the Famicom's band (its thin line drawn
again) and the two printed labels on its top; the TurboGrafx-16 logo plate, the pad's TurboPad print, its emboss and the
Select and Run labels. The backdrop's white left outside the dark outline was cleared and the TurboGrafx-16's light
fringe taken off before the rim. Four conversions each (seeds 1 to 4), the cleanest kept: 12 generations.

## Rim for pictures that are dark all over

Pictures of which 85 % or more of the pixels are nearly as dark as the spine (#1F1F22) get a one pixel light
grey-blue rim (#8C93A3) just outside the silhouette (`tools/rim.py`), because they vanished on dark rows and
tiles: Mega Drive, PlayStation 2, PlayStation Portable, Atari 2600 and Master System, and of those added later the
Sega CD, 32X, PC Engine CD, Neo Geo, Neo Geo CD, Lynx, Jaguar and TurboGrafx-16. ColecoVision (84 %) and Vectrex (76 %) got it by
name: their black outline vanished on the dark spine all the same, and so did the generated SuperGrafx (56 %). The other pictures are
unchanged. `system_art.rs` has a test that fails for a picture that is dark all over and has no rim.

## Other systems

Systems that are not listed here keep the plain coloured card. The SuperGrafx and the Pokémon mini first stayed
without a picture because Commons has no public-domain photo of them; they have one now, generated from text
(above).

## Arcade cabinet (2026-11-11)

`arcade.png` stands for every arcade set (`arcade`, `mame`, `fbn`/`fbneo`, `cps1`-`cps3`, `naomi`, `atomiswave` and the
others aliased in `src/system_art.rs`): one upright Japanese "candy" cabinet from the front left, its marquee and control
panel blank. The photo, [Sega astro city candy cab.jpg](https://commons.wikimedia.org/wiki/File:Sega_astro_city_candy_cab.jpg),
is the uploader's own work (`{{own}}`, `{{PD-self}}`, camera EXIF of a Kodak EasyShare C613, uploaded 2010-01-13 and
unchanged since); licence and history read from the Commons API on 2026-11-11. The cabinet was cut from its room (blue
wall, shelves, a guitar, a magazine) by a colour mask inside a hand outline. Painted over on the photo before the
conversion, each with the plastic or print round it: the marquee's lettering (game name), the brand plate with its
maker's and the cabinet's name and its stripes, the control panel's name plate and small print, the lamp's reflection on
the screen (the glass made one smooth neutral dark grey) and a red cable hanging from the coin door. PixelLab
`image-to-pixelart`, 166x256, strength 300: four seeds on a first input (the screen kept a warm stain, not used) and four
on the cleaned one; seed 19 kept (8 credits). The steps are in the workshop scripts `arcade_cut.py`,
`arcade_prep.py` and `arcade_finish.py` (not shipped); the picture was cut out with the photo's own mask at the art's
size. The game has no medium to show: the cabinet's screen lights up when a game starts (`insert_scene::lights_up_only`).
An earlier try (2026-10, a CC0 illustration from the aggregator publicdomainq with no named author) was taken out before
0.1.12 because its licence could not be shown.

## Console colours 4 (2026-12-04)

Seven colours finished in two earlier probes (2026-11-12, never built in; their workshops and reports are outside the repo) and checked again on 2026-12-04 against main 6b21291fd (after the
handheld rigs were redone): every rig picture has its original's canvas and layers; for the handhelds the display that
`insert_rig::display_mask` finds from the original's `rig.json` (seed, fuzz) covers 89-98 % of the original's display, and
the display check as for the built-in colours. No new PixelLab call. Shelf pictures
are a few pixels smaller than the originals, as the built-in colours are. Method as "Console colours" 1-3 above: picture
from Evan-Amos's public-domain photo in the original's pose; where no free photo of the colour exists, the plastic's colour
measured from a photo of the real console (brightness-rank matching, no picture content taken from it).

| File (`colours/<id>.png`, `../media/rig/<id>/`) | Name | Picture from | Colour from | Licence / credit |
|---|---|---|---|---|
| gba-arctic | Arctic White | [Nintendo-Game-Boy-Advance-White-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-White-FL.jpg) (same pose as the Purple original) | same photo | Public domain, Evan-Amos |
| n64-fireorange | Fire Orange | [N64-Console-Orange.jpg](https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg) (shelf); rig: the original rig photo with this console's plastic laid on | same photo | Public domain, Evan-Amos |
| n64-watermelon | Watermelon Red | as n64-iceblue above | plastic of [Nintendo_64_Rouge_Translucide.JPG](https://commons.wikimedia.org/wiki/File:Nintendo_64_Rouge_Translucide.JPG) | PD picture; colour from "Nintendo 64 Rouge Translucide" by Aurélien POUZAT, CC BY-SA 3.0 |
| gamecube-spice | Spice Orange | [GameCube-Set.jpg](https://commons.wikimedia.org/wiki/File:GameCube-Set.jpg) and the rig photos (first probe) | the orange plastic of [N64-Console-Orange.jpg](https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg) | Public domain, Evan-Amos (the second probe's amber version read as mustard yellow in review) |
| gamecube-pearl | Pearl White | as gamecube-jetblack above | plastic in [12_Gamecubes.JPG](https://commons.wikimedia.org/wiki/File:12_Gamecubes.JPG) | PD picture; colour from "12 Gamecubes" by Ursinx, CC BY-SA 4.0 |
| gamecube-platinum | Platinum | [GameCube-Set.jpg](https://commons.wikimedia.org/wiki/File:GameCube-Set.jpg) and the rig photos | the silver console of [GameCube-Silver-Optional-Set.jpg](https://commons.wikimedia.org/wiki/File:GameCube-Silver-Optional-Set.jpg) | Public domain, Evan-Amos |
| nds-red | Red | the DS rig photo ([Nintendo-DS-Fat-Blue.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-DS-Fat-Blue.jpg)) | red shell of [NDS-12.16.2005_161430_(74274542).jpg](https://commons.wikimedia.org/wiki/File:NDS-12.16.2005_161430_(74274542).jpg) | PD picture; colour from Lordcolus, CC BY 2.0 |

All seven are in `system_art::COLOURS` (`n64-watermelon.png` got two transparent rows on top so its canvas matches the
other N64 colours; the console is unchanged); the credits for the CC BY / CC BY-SA colour sources are in NOTICE.md.
Dropped: GBC Kiwi and Berry (flat scan pictures beside the finely shaded GBC base), GameCube Mint (clashes with the
console page's violet field), N64 Grape from a photo whose author is not named (made again from public-domain files,
below).

## Console colours 5 (N64 Grape Purple, GBC Teal, Advance SP Flame Red)

No new photo and no new PixelLab conversion (`tools/recolour_plastic.py`, its settings in the table below). Each colour
is a set of files that already exist, its plastic laid onto a
colour chosen by hand (no colour photo used), pixel for pixel, so every rig layer keeps the canvas, the outline and the
registration of the files it comes from:

| File (`colours/<id>.png`, `../media/rig/<id>/`) | Name | From | Plastic picked by | Colour (body, highlight) |
|---|---|---|---|---|
| n64-grape | Grape Purple | `n64-fireorange` (shelf picture, `base.png`, `over.png`) | orange hue, saturated | #5A2A86, #B796DC |
| gbc-teal | Teal | `gbc-dandelion` (shelf picture, `base.png`) | yellow and its orange shadow, saturated | #11A0A6, #8FE3DE |
| gba-sp-flame | Flame Red | the Pearl Blue SP pixel art (`gba-sp.png`, `gba-sp/pixel_closed.png`, `pixel_half.png`, `pixel_open.png`), palette only (`tools/recolour_palette.py`) | blue hue, saturated or pale highlight | #C41E22, #FF9A8A |
| gba-sp-cobalt | Cobalt Blue | the Pearl Blue SP pixel art (`gba-sp.png`, `gba-sp/pixel_closed.png`, `pixel_half.png`, `pixel_open.png`), palette only (`tools/recolour_palette.py`) | blue hue, saturated or pale highlight | #1B46A8, #6B9DF5 |
| dreamcast-black | Sega Sports Black | the Dreamcast (`dreamcast.png`, `dreamcast/base.png`, `over.png`, `top.png`, `under.png`) | shell plastic outside the open CD well | matte charcoal-black (#242830) |

Each pixel's brightness against the median of the plastic (all layers of a rig together, so a seam between two layers
keeps one colour) scales the body colour below the median and moves towards the highlight colour above it; the SP's
pale blue gets its contrast raised (power 1.6), the Teal 1.4. Buttons, screens, cartridge, ports and the N64
controller's coloured buttons are left as they were. Pale, colourless pixels along the outline (the photo backdrop's
rest, and the Dandelion's light bevel along its bottom edge) take the plastic next to them, so no light rim shows on a
dark or a light background. Licences are those of the files they come from: the GBC and N64 files public domain as
above, the SP files as in NOTICE.md (its lid `top.png` CC BY-SA 3.0, PiaCarrot; the others CC0).

## The DOS PC and the C64's floppy drive (0.9)

`pc.png` is the IBM PS/1 photo (public domain) cut out of its floor with OpenCV's GrabCut (the mouse beside the
keyboard left out), the IBM logo on the monitor and the PS/1 badge on the base painted out (a blend between the
edges of their boxes), then PixelLab `image-to-pixelart` at 200x189 (seed 2 of 3, 1 generation each). PixelLab warmed
the beige to tan: the hue and saturation were taken back from the photo pixel by pixel (the value is PixelLab's), the
saturation capped at a beige's except on the blue knobs, the alpha from the cut-out.

`scene/c64.png` is what the C64's start shows: the system picture `c64.png` unchanged and, behind it to the right, its
1541 floppy drive from Evan-Amos's photo (public domain): the Commodore logo, the rainbow, "1541" and the emblem on
the lid painted out (OpenCV inpainting), PixelLab `image-to-pixelart` at 140x100 (seed 1 of 2), the drive's beige
taken to the C64's (hue and saturation), scaled 1.4 times without smoothing and placed with its door in view; the photo's pale edge dropped and the drive's
outline drawn in the C64's own outline colour. The
C64's card, shelf and TV keep `c64.png` (`system_art::scene_get`). Budget line `floppy-09`.

## Console colours 6 (3DS Aqua Blue & Cosmo Black, DS Jet Black, PSP Ceramic White, PS2 Satin Silver)

Pixel-registered shell recolours of the existing public-domain/CC0 shelf pictures and rig layers (no new photos or conversions), keeping screens, coloured controller buttons, ports, and display masks intact:

| File (`colours/<id>.png`, `../media/rig/<id>/`) | Name | From | Plastic picked by | Colour (body, highlight) |
|---|---|---|---|---|
| 3ds-aqua | Aqua Blue | `3ds.png`, `3ds/base.png` | blue shell plastic (upper bezel kept black) | #26E6DC, #B6FFF8 |
| 3ds-black | Cosmo Black | `3ds.png`, `3ds/base.png` | blue shell plastic (displays preserved) | #2C3038, #747C8A |
| nds-black | Jet Black | `nds.png`, `nds/base.png` | royal blue shell (displays and buttons preserved) | #262A32, #727884 |
| psp-white | Ceramic White | `psp.png`, `psp/{front,base,top,under}.png` | black shell plastic (LCD, DC jack, chrome ring preserved) | #E2E5EC, #FAFBFD |
| ps2-silver | Satin Silver | its own master beside `ps2.png` (see "PlayStation 2 Fat pixel art" below) | the same outline as the black frames | #BFC5CE, #EEF1F6 |

Licences are those of the existing files they derive from (Public domain, Evan-Amos; `3ds/base.png` CC0, Xviila).

## PlayStation 3 and Wii U console refresh and white variants (ps3, ps3-white, wiiu, wiiu-white)

`ps3.png` (256x140), `colours/ps3-white.png` (Ceramic White), `wiiu.png` (256x163) and `colours/wiiu-white.png` (Basic White) replace the earlier dark silhouette versions with studio cutouts matching the front slot-in rigs in `assets/media/rig/ps3/` and `assets/media/rig/wiiu/`. Both derive exclusively from Evan-Amos's public-domain Wikimedia Commons photographs (`Sony-PlayStation-3-CECHA01-Console-FL.jpg` and `Nintendo-Wii-U-Console-FL.jpg`), with all brand lettering and emblems painted out using adjacent surface shading, white studio backdrop fringe cleared, and tones sculpted so the dark consoles read crisply on dark shelves without an artificial outline rim. The Ceramic White and Basic White colour variants map the glossy outer shells of the same cleaned public-domain photographs to white while keeping chrome trim, vents, disc slots and the red Sync button intact.

## PlayStation 2 Fat pixel art (ps2, ps2-silver)

`ps2.png`, `colours/ps2-silver.png` and their rig frames (`../media/rig/ps2/pixel_{closed,half,open,led}.png`,
`../media/rig/ps2-silver/pixel_*.png`) come from four generated pixel-art masters (black and Satin Silver, each with
the tray shut and open) made with Google's Gemini image model in the style of the Dreamcast and GameCube pictures,
on a flat magenta backdrop. Each master was sampled on its own pixel grid (300 x 200), the backdrop keyed to binary
alpha and unmixed from the outline, and the colours reduced to one palette per colour. The tray badge was replaced
with a plain blue accent bar, so no logo or lettering is kept. The power light is red while the console stands by
(`pixel_led` lights it green with a blue eject light). The open frame is the shut frame with only the tray area taken
from the open master; the half frame moves that tray halfway in behind the drive opening's upper lip. Satin Silver
has exactly the black frames' outline, so both colours share one `rig.json` and the disc seats the same in either.

## Pixel-art console refresh (60 systems + C64 drive scene, 0.11)

The original 60 shelf pictures in `assets/systems/*.png` (excluding the PC-98 documented above) plus the C64 + 1541 floppy-drive start scene (`assets/systems/scene/c64.png`) are clean isometric pixel-art console illustrations snapped to an exact pixel grid via `tools/pixel_grid_snap.py` (indexed palette, zero semi-transparent pixels, zero white backdrop fringe, all logos and trademarks omitted). They are original project assets for pocket-ui with no third-party photo cutouts.

The Advance SP's front face (`gba-sp.png` and its rig frames `../media/rig/gba-sp/pixel_*.png`): the open gap under the
face between the two feet is closed into one solid face with a single slim cartridge slot, centred and 70 % of the front
edge long, as on the real console (`tools/sp_front_slot.py`, which also prints the slot line kept in `gba-sp/rig.json`).
The Flame Red and Cobalt Blue pictures are this drawing with its palette recoloured (`tools/recolour_palette.py`), so
every colour shares one outline, one slot and one set of rig frames.
