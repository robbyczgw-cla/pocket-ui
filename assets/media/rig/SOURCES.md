# Consoles at a game's start: sources and licences

Each `<system>/` holds a console for Cozy's launch (`src/insert_rig.rs`): `base.png`, the console without what moves; `over.png`, what is in front of the medium; `top.png` + `under.png`, a lid's two sides, or `tray.png`; `rig.json`, where things are. Real objects only: public-domain (Evan Amos, Wikimedia Commons) or CC0 photos, logos and lettering painted out with the plastic around them, montaged where no photo of the open state exists, then converted with PixelLab `image-to-pixelart` v2. The licence was read from the Commons API on 2026-10-31.

## gamecube
GameCube rig. Photos (Public domain, Evan Amos): https://commons.wikimedia.org/wiki/File:Nintendo-GameCube-Console-FL-Open.jpg and https://commons.wikimedia.org/wiki/File:Nintendo-GameCube-Console-FL.jpg (same pose, registered). Painted out: the logo on the lid, the emboss, the warning sticker under the lid.

## dreamcast
dreamcast rig. Photos (Public domain, Evan Amos, Wikimedia Commons, licence checked with the Commons API):
- Sega-Dreamcast-Console-FL.jpg https://commons.wikimedia.org/wiki/File:Sega-Dreamcast-Console-FL.jpg
- Nintendo-GameCube-Console-FL-Open.jpg https://commons.wikimedia.org/wiki/File:Nintendo-GameCube-Console-FL-Open.jpg (spindle/turntable/laser piece, greyed, in the lid opening; wall = Dreamcast plastic darkened)
Painted out with the plastic around: Dreamcast logo sticker, SEGA, A/B/C/D, Windows CE notice, POWER/OPEN lettering.
Underside: lid's own plastic darkened + the console's round (clean) button as clamp. PixelLab 3 credits.

## gb
Game-Boy-FL.jpg, Evan Amos, public domain, https://commons.wikimedia.org/wiki/File:Game-Boy-FL.jpg
Painted out (tools/gb_prep.py): Nintendo GAME BOY lettering, OFF-ON, DOT MATRIX text, BATTERY, SELECT/START/A/B, PHONES, EXT. CONNECTOR.
PixelLab i2p x1 (strength 300). behind:true, no over.png.

## gba
Nintendo-Game-Boy-Advance-Purple-FL.jpg, Evan Amos, public domain, https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Purple-FL.jpg
Painted out with the surrounding plastic (tools/gba_prep.py): Nintendo emboss, GAME BOY ADVANCE sticker, START/SELECT/POWER/PHONES/VOLUME lettering.
PixelLab i2p x2 (strength 300). Medium sticks out behind the top edge (behind:true), no over.png.

## gba-sp

`base.png`, `over.png` and `under.png` are **CC0 1.0**, **modified via PixelLab** (photo conversions plus a masked empty-port edit); `top.png` is **CC BY-SA 3.0** since 04.12.2026 (see the clean-ups below):
`base.png`, `over.png` and `under.png` derive from Evan-Amos's public-domain
[Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg)
(PD-self; photo retouch SerhioMagpie). `top.png` (until 04.12.2026, see below) derived from Benoît Prieur's **CC0 1.0**
[Game Boy Advance SP Tribal Edition - 1.JPG](https://commons.wikimedia.org/wiki/File:Game_Boy_Advance_SP_Tribal_Edition_-_1.JPG).
The open photo supplies the actual lower shell, hinge, inner bezel and screen. The outer-lid photo is
straightened, its tribal decoration removed using adjacent photographed plastic, and recoloured Pearl Blue.
Lettering is removed; PixelLab output is cut out and registered with `assets/systems/tools/sp_finish.py`.
The clamshell's two sides share the photographed hinge, open before insertion and remain open.
The cartridge approaches the **bottom/front** slot contacts first, label facing the underside;
its in-plane turn rotates both axes together, never mirrors the picture. The same geometry is used in Quick.
The GBA rear cartridge retains its separate CC BY-SA 4.0 licence: [game sources](../game/SOURCES.md).

The SP source photograph contains a flush inserted cartridge. A masked PixelLab inpaint removes it from the system picture and `base.png`. `over.png` retains the photographed lower shell and blue rim, with the empty mouth transparent: the moving cartridge is drawn between the dark recess and the shell. All SP assets are individually credited in NOTICE.md; all are CC0 1.0 except the rig's `top.png` (CC BY-SA 3.0).

Physical references (orientation only, no art copied): [Nintendo SP instruction booklet, section 5](https://csassets.nintendo.com/noaext/image/private/t_KA_PDF/agsmanual_english?_a=DATC1RAAZAA0),
[iFixit bottom-shell replacement, step 1](https://www.ifixit.com/Guide/Nintendo+Game+Boy+Advance+SP+Bottom+Shell+Replacement/12735)
(underside view with labelled GBA cartridge), and [Willem's real open SP](https://willem.com/en/2017-03-26_repairing-a-nintendo-gameboy-advance-sp/)
(front view with the GB cartridge's screw/rear face up).

## megadrive
Sega-Genesis-Mk2-Console-01.jpg, Evan Amos (Wikimedia Commons), Public domain.
https://commons.wikimedia.org/wiki/File:Sega-Genesis-Mk2-Console-01.jpg
(The Mk1 set photo has a controller covering the console's front, so the Mk2 console-alone photo was used; the CC BY-SA Sonic+Knuckles lock-on photo was only looked at, not used.)
Painted out with the console's own plastic: GENESIS logo, SEGA plate lettering, CARTRIDGE INPUT text + triangle, POWER/RESET button labels, CONTROL 1/2 engraving. No LED: the photo shows none. PixelLab image-to-pixelart, 1 credit. Tools: tools/md_prep.py, md_finish.py, inpaint_lib.py.
Round 2: cart picture is 112x84 mm (assets/media/game/md.png), so v = 37 art px (not 50); seat.at raised 16 px so about 70 % stays out and the label reads.

## n64
Nintendo-64-Console-FL.jpg, Evan Amos (Wikimedia Commons), Public domain.
https://commons.wikimedia.org/wiki/File:Nintendo-64-Console-FL.jpg
Painted out with the console's own plastic: embossed Nintendo logo on top, MEMORY EXPANSION lettering, RESET lettering, NINTENDO 64 lettering and logo on the front screen plate (plate left plain black). Slot floor (light grey in photo) darkened to the slot's own black. PixelLab image-to-pixelart, 1 credit. Tools: tools/n64_prep.py, n64_finish.py, inpaint_lib.py.

## nds
Nintendo-DS-Fat-Blue.jpg, Evan Amos, public domain, https://commons.wikimedia.org/wiki/File:Nintendo-DS-Fat-Blue.jpg
Painted out (tools/ds_prep.py): NINTENDO DS logo on the lower shell. PixelLab i2p x1 (strength 300). behind:true, slot = rear middle of the lower half (hinge middle).

## ps2
Console: File:Sony-PlayStation-2-30001-Console-FL.jpg, Evan Amos, public domain (Wikimedia Commons).
Tray: File:Benytone CD33 - transport - tray open.jpg, User:Retired electrician, CC0 (Commons). Cropped to the tray, recoloured black, floor seen through its openings painted with its own plastic, warped into the console's perspective.
Painted out with the console's own plastic: PS2 logo and "playstation2" on top, DISC/DVD marks, PS mark on the front, MEMORY CARD / MagicGate lettering and numbers, RESET lettering, SONY.
PixelLab image-to-pixelart: 2 credits (base, tray), strength 300. "PS2 Tray.jpg" (CC BY-SA) was looked at only, not used.
Scripts: tools/ps2_prep.py ps2_base.py ps2_tray.py ps2_finish.py
Round 2: slot moved two ridges higher on the front (base re-converted, +1 credit), tray cut to 130 mm out, 16 art px transparent padding at the bottom of base/over, disc hover in front of the tray (flat).
Pixel frames (`pixel_closed`, `pixel_half`, `pixel_open`, `pixel_led`): generated pixel-art masters, see "PlayStation 2 Fat pixel art" in `assets/systems/SOURCES.md`. `pixel_rig` in `rig.json` (seat in the round well, half-way tray spindle, power light) is measured on the open frame itself. The photo layers above (`base`, `over`, `tray`) stay for the layered fallback.

## psx
psx rig. Photos (all Public domain, Evan Amos, via Wikimedia Commons, checked with the Commons API):
- Sony-PlayStation-5501-Console-FL.jpg  https://commons.wikimedia.org/wiki/File:Sony-PlayStation-5501-Console-FL.jpg
- Nintendo-GameCube-Console-FL-Open.jpg https://commons.wikimedia.org/wiki/File:Nintendo-GameCube-Console-FL-Open.jpg (spindle/turntable/laser piece, greyed, montaged into the PS1 well; PS1 well wall = PS1's own plastic darkened)
Painted out with the plastic around: SONY, PlayStation logo, CD logo, RESET/POWER/OPEN lettering, memory-card labels and numbers.
Underside: the lid's own plastic darkened, the console's round (painted-clean) power button as the clamp. Converted with PixelLab (6 credits).

## saturn
saturn rig. Photos (Public domain, Evan Amos, Wikimedia Commons, licence checked with the Commons API):
- Sega-Saturn-Console-NA-Mk-I-FL.jpg https://commons.wikimedia.org/wiki/File:Sega-Saturn-Console-NA-Mk-I-FL.jpg
- Nintendo-GameCube-Console-FL-Open.jpg https://commons.wikimedia.org/wiki/File:Nintendo-GameCube-Console-FL-Open.jpg (spindle/turntable/laser piece, greyed, in the lid opening)
Painted out with the plastic around: Saturn logo, SEGA SATURN, SEGA, POWER/ACCESS/OPEN/RESET lettering. Underside: lid plastic blurred flat + darkened, console's own round button as clamp. PixelLab 4 credits.
Round 2: Photo highlights lifted (gamma 0.5) before PixelLab, lid outline traced from the photo's groove, underside = blurred real lid plastic at mid grey + real clamp (console's own round button). PixelLab +3 credits.

## snes-us
Nintendo-Super-NES-Console-FR.jpg, Evan Amos (Wikimedia Commons), Public domain.
https://commons.wikimedia.org/wiki/File:Nintendo-Super-NES-Console-FR.jpg
Painted out with the console's own plastic: SUPER NINTENDO logo, Nintendo logo on top, POWER/RESET/EJECT/ON-OFF lettering. Flap opening darkened with dark grey plastic tone (controller port interior). PixelLab image-to-pixelart, 1 credit. Tools: tools/snesus_prep.py, snesus_finish.py.

## snes
Nintendo-Super-Famicom-Console-FL.jpg, Evan Amos (Wikimedia Commons), Public domain.
https://commons.wikimedia.org/wiki/File:Nintendo-Super-Famicom-Console-FL.jpg
Painted out with the console's own plastic: Nintendo/Super Famicom lettering, POWER/EJECT/RESET/ON-OFF labels, colour logo, slot text. Slot opening darkened with the RESET button's dark plastic. PixelLab image-to-pixelart, 1 credit. Tool: tools/snes_prep.py, snes_finish.py.

## wii
Wii-console.jpg, Evan Amos, public domain, https://commons.wikimedia.org/wiki/File:Wii-console.jpg
No retouching of the console or the Wii Remote (as in assets/systems/wii.png); only the separate wrist strap on the white background was cut away. PixelLab i2p x1 (strength 300).
over.png = base right of the slot's left edge (hides the disc once past the slot); seat.flat:true.
Painted out after the conversion, with the plastic around them: the Wii lettering on the console and on the Wiimote.

## xbox
Console: File:Xbox-Console-FL.jpg, Evan Amos, public domain (Wikimedia Commons).
Tray: File:Benytone CD33 - transport - tray open.jpg, User:Retired electrician, CC0 (Commons), warped in as above; the tray's front band is the console's own photographed band (the door with the CD/Dolby marks, painted out), moved out with the tray.
Painted out with the console's own plastic: XBOX lettering on the front plate and on the green jewel, CD/Dolby marks, player numbers 1-4 and the maker's name (blurred away).
PixelLab image-to-pixelart: 2 credits (base, tray), strength 300.
Scripts: tools/xbox_prep.py xbox_base.py xbox_tray.py xbox_finish.py
Round 2: tray rebuilt at 130 mm out (+1 credit), 5 art px transparent padding at the bottom of base/over, disc hover in front of the tray (flat).

## nes
Nintendo-Entertainment-System-NES-Console-FL.jpg, Evan Amos (Wikimedia Commons), Public domain (licence read with the Commons API on 2026-11-11).
https://commons.wikimedia.org/wiki/File:Nintendo-Entertainment-System-NES-Console-FL.jpg
(The console alone; the NES-Console-Set photo used for the shelf picture has a controller in front.)
Painted out with the console's own plastic: Nintendo / ENTERTAINMENT SYSTEM on the door, the POWER and RESET print on the buttons, the port numbers 1 and 2, the AUDIO/VIDEO print on the side.
The open console (`base.png` inside the door's place) is a montage: no public-domain photo of an open NES door was found, so the door's place on the photo was filled with the door's own plastic darkened (the slot in front darker, the inside seen from above lighter), as the PS1's well was made. `top.png` is the door cut from the shut console's conversion, `under.png` the same picture with the door's top part darkened (once the door stands up, that part shows its inside; the front panel still shows its outer face, upside down). `over.png` is the console around the opening.
PixelLab image-to-pixelart: 2 credits (shut and open, same seed, strength 300). Scripts: `tools/nes_prep.py`, `tools/nes_finish.py` (in the art workshop; not shipped).
How it goes in, from the NES manual: lift the door, slide the Game Pak in label up, connector first, all the way, press it down, close the door. The cartridge turns round on its way from the case (never mirrored), slides in lying flat, what of it is inside is in the console's shadow and shows only through the opening (`mouth` in `rig.json`), it is pressed down with the click and the door drops shut with the lid's clunk. The Famicom (a top-loader with another cartridge) keeps the plain animation.

## gbc
Nintendo-Game-Boy-Color-FL.jpg, Evan Amos (Wikimedia Commons), Public domain (licence read with the Commons API on 2026-11-11).
https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Color-FL.jpg
Painted out: GAME BOY COLOR on the screen's bezel (the letters filled with the bezel's own dark grey) and the Nintendo emboss under it (filled from the plastic around it; the grey patch the conversion left there evened out with the plastic round it afterwards). COMM, POWER, SELECT, START, A and B are too small to read at this size and were left.
PixelLab image-to-pixelart: 4 credits (four seeds, strength 300; seed 3 kept, the others in the art workshop). The slot is at the back of the top edge, as on the Game Boy: the cartridge turns its back to the player on the way and goes in behind the shell, a sixth of it showing (`behind`, `label_away`). Scripts: `tools/gbc_prep.py`, `tools/gbc_finish.py` (art workshop).

## psp
The PSP-1000 turns round: it comes up showing its front, turns to its back (`front.png`, `Pose::face`, as the game box turns on the card), its UMD cover springs open, the UMD slides down into it label to the player and the cover shuts (`Lid::medium_behind`). The way back turns it to its front again at the end.
- Front: [Sony-PSP-1000-Body.jpg](https://commons.wikimedia.org/wiki/File:Sony-PSP-1000-Body.jpg), Evan Amos, Public domain (Commons API, 2026-11-11). Rectified straight on (the screen's four corners to its real 95 x 54 mm), the PlayStation logo, SONY, PSP, POWER and HOLD painted out; the glossy black came out grey and was darkened round the screen afterwards (a recolour).
- Back: [PSP In Hand Back.JPG](https://commons.wikimedia.org/wiki/File:PSP_In_Hand_Back.JPG), Punkidow, Public domain (Commons API, 2026-11-11). Cut out along its outline (no hand), SONY, UMD, the PSP letters in the ring, PUSH and MagicGate painted out; skin colour bleeding into the bottom edge and the MagicGate patch evened out with the plastic next to them after the conversion.
- The bay behind the cover: [PSP med UMD luckan öppen.JPG](https://commons.wikimedia.org/wiki/File:PSP_med_UMD_luckan_%C3%B6ppen.JPG), Jalla (sv.wikipedia), Public domain (Commons API, 2026-11-11): its bay (the cover taken away, the mechanism continued down, darker) warped from its oblique view onto the cover's place on the back.
- The UMD's back is not shown (its label faces the player). A conversion of it from "Pursuit Force UMD (back).jpg" (PD, Znupi) was made for the first scene and is kept in the art workshop, not shipped.
"PSP2000 UMDPlacement.jpg" (CC BY-SA) and "UMD slot at PSP-1000 rear" (CC BY) were only looked at, not used.
15.11.: the UMD picture (`assets/media/disc/umd.png`) was turned upside down to the photos of real UMDs (Commons "Pursuit Force UMD (front)", "Cars UMD": with the label upright the shell is straight at the top and rounded at the bottom, where PSP and the controller symbol are printed); it now is as they show it, and the label stays upright all the way in. PixelLab image-to-pixelart: 23 credits in all for the PSP: 6 for a first scene seen from behind and above (dropped after review: a flat strip, not recognisably a PSP), 4 + 4 for the front (the second set after rectifying it; seed 19 kept), 3 + 3 for the back shut and open (seed 9 kept), 3 for the UMD's back. How the UMD goes in, from the PSP-1000 manual: open the cover, slide the UMD in label to the rear of the system, shut the cover. Scripts: `tools/psp2_prep.py`, `tools/psp2_finish.py` (art workshop).

## mastersystem
Sega-Master-System-Console-FL.jpg, Evan Amos (Wikimedia Commons), Public domain (Commons API, 2026-11-11). https://commons.wikimedia.org/wiki/File:Sega-Master-System-Console-FL.jpg (the console alone; the set photo of the shelf picture has a pad in front).
Painted out with the plastic round them: SEGA MASTER SYSTEM/Power Base, the red panel's print and diagram (RESET, PAUSE, CARTRIDGE INPUT and its arrow, CARTRIDGE, POWER ON with its triangle, CONTROL 1/2, CARD, the TV SYSTEM box: the panel is its own plain red with its two buttons and the hatching at its foot), the POWER plate, CONTROL 1/2, CARD INPUT.
PixelLab image-to-pixelart: 4 credits (four seeds; seed 7 kept). The cartridge stands in the slot on top, label to the front, three fifths out; `over.png` is the console in front of the slot's line. Scripts: `tools/sms_prep.py`, `tools/sms_finish.py` (art workshop).

## gamegear
Game-Gear-Handheld.jpg, Evan Amos (Wikimedia Commons), Public domain (Commons API, 2026-11-11). https://commons.wikimedia.org/wiki/File:Game-Gear-Handheld.jpg
Painted out with the plastic round them (on the bezel: its own black, not its reflections): GAME GEAR and its three coloured dots, SEGA, PORTABLE VIDEO GAME SYSTEM, POWER, START.
PixelLab image-to-pixelart: 4 credits (four seeds; seed 7 kept). The cartridge goes in at the back of the top edge, as on the Game Boy: it turns its back to the player on the way (`label_away`, `assets/media/game/gg-back.png`) and goes in behind the shell, a third of it showing; the power light comes on. Scripts: `tools/gg_prep.py`, `tools/gg_finish.py` (art workshop).

## ngpc
The console's own picture (`assets/systems/ngpc.png`, [Neo-Geo-Pocket-Color-Blue-Left.jpg](https://commons.wikimedia.org/wiki/File:Neo-Geo-Pocket-Color-Blue-Left.jpg), Evan-Amos, Public domain; conversion and credits: `assets/systems/SOURCES.md`) is the rig's base, unchanged, for the Neo Geo Pocket too (`ngp`). No new PixelLab credits. As on the GBA the cartridge goes in at the back of the top edge, label to the back (`label_away`, the Neo Geo Pocket's cartridge picture turned away); the power light and the display come on. Slot, seat and light measured on the picture (15.11., tester: "the NGP/NGPC animation should look like the GBA").

## pcengine
NEC-PC-Engine-Console-FL.jpg, Evan Amos (Wikimedia Commons), Public domain (Commons API, 2026-11-11). https://commons.wikimedia.org/wiki/File:NEC-PC-Engine-Console-FL.jpg (the console alone; the shelf picture's set photo has its pad). It also stands for the TurboGrafx-16 (`tg16`), one picture for both.
Painted out: the red PC Engine logo, the embossed lettering on the two plates beside it, the print inside the card slot.
PixelLab image-to-pixelart: 4 credits (four seeds; seed 3 kept). The HuCard slides in lying on the slot's ramp, contacts first, label up, and stays half out in the finger recess; `over.png` is the console beyond the slot's back edge. Scripts: `tools/pce_prep.py`, `tools/pce_finish.py` (art workshop).

## 3ds
Nintendo3DSAqua.png, Xviila (Wikimedia Commons), CC0 (Commons API, 2026-11-11). https://commons.wikimedia.org/wiki/File:Nintendo3DSAqua.png
Replaces the first picture (Nintendo-3DS-AquaOpen.jpg, Evan Amos, public domain), poor in review: its strong slant
made it look off the middle, its screens were pale. Painted out: SELECT, HOME and its house, START, POWER, OFF and the 3D
slider's wedge, the two light symbols on the front edge. The lower screen, a pale reflection in the photo, set to the top
screen's grey; the photo turned 10 degrees to lean as the DS picture does; 262 px wide for its 134 mm against the DS
picture's 290 for 149 mm. After the conversion the screens and the black top half, warm grey in the photo, set to a
neutral dark grey with the DS picture's cool tint (brightness kept), and the backdrop's white specks on the outline cleared.
PixelLab image-to-pixelart: 6 credits (six seeds, strength 300; seed 7 kept). The card goes in at the rear of the lower
half under the hinge's middle, as on the DS: behind the console, its back to the player. The card is the DS card (front
and back) until there is a photo of a 3DS card of our own. Scripts: `tools/n3ds2_prep.py`, `tools/n3ds2_finish.py`
(scratch/smooth-anim).

## All rigs, 2026-11-02
The photo's light backdrop left on `base.png`'s outline was cleared: an edge pixel of low colour clearly lighter than the plastic within 5 pixels (30 to 670 pixels a console), and on the GBA three grey patches of the photo's shadow at its corners. No PixelLab. The GameCube's `under.png` kept the photo's white backdrop along the lid's front edge: filled with the plastic above it.

## Discs, 2026-11-08
No new pictures. The Saturn's `under.png` (the lid's underside) was darkened to the brightness of its top (RGB x 0.446; it was a pale grey slab above a black console, the underside of that lid is the same black moulding): a recolour of the existing PixelLab picture, no new conversion. The Saturn's and Dreamcast's `seat.u`/`seat.v` were enlarged by 1.25 and 1.1 so their discs are as wide beside the console as the real 12 cm disc (tests in `src/insert_rig.rs`).

## Console colours, 2026-11-12 (gba-milky, gba-pink, gbc-dandelion)
Only `base.png` per colour; the rig is the original's (`gba/rig.json`, `gbc/rig.json`: same pose, same slot, same LED), chosen by `system_art::colour_rig_base` in `insert_rig::files`.
Photos, Evan-Amos (Wikimedia Commons), Public domain (Commons API, 2026-11-12): [Nintendo-Game-Boy-Advance-Milky-Blue-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Milky-Blue-FL.jpg), [Nintendo-Game-Boy-Advance-Pink-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Pink-FL.jpg), [Game-Boy-Color-Yellow.jpg](https://commons.wikimedia.org/wiki/File:Game-Boy-Color-Yellow.jpg).
Painted out with the plastic round them: the lettering, stickers and emboss as on the original's photo. Converted with PixelLab image-to-pixelart. Details: `assets/systems/SOURCES.md`.

## Console colours 2, 2026-11-13 (n64-iceblue, n64-jungle, gamecube-jetblack)
`base.png` per colour, plus the layers the console has: the N64's `over.png`, the GameCube's `top.png` (lid) and `under.png` (lid underside). The rig is the original's (`n64/rig.json`, `gamecube/rig.json`, same pose, same slot, same lid), chosen by `system_art::colour_rig` in `insert_rig::files`.
Pictures: the original rigs' own photos (Public domain, Evan-Amos, see the N64 and GameCube sections above), recoloured: the shell's plastic laid onto the plastic colour of a real console (N64 Ice Blue from a photo by Noa Kosanovic, CC BY 3.0; N64 Jungle Green by Valentin Kozin, CC BY 2.0; GameCube Jet Black from "12 Gamecubes" by Ursinx, CC BY-SA 4.0; Commons API, 2026-11-13). Only the colour distribution is taken. Details: `assets/systems/SOURCES.md`.

## Console colours 4 and 5 (gba-arctic, n64-fireorange, n64-watermelon, n64-grape, gamecube-spice, gamecube-platinum, gamecube-pearl, nds-red, gbc-teal, gba-sp-flame)
`base.png` per colour, plus the layers the console has (N64 `over.png`; GameCube `top.png` and `under.png`). The Advance
SP's colours are pixel-art frames since 0.11 (see the additional console colours below). The rig is the original's (`<system>/rig.json`: same pose, same slot, same lid).
Colours 4 come from the same method as colours 2/3; colours 5 (`n64-grape`, `gbc-teal`, `gba-sp-flame`) are existing
files with their plastic laid onto a colour chosen by hand, pixel for pixel, no new conversion. Details and licences:
`assets/systems/SOURCES.md`, NOTICE.md.

## neogeo, atarilynx, wonderswan (19.11.2026)
Their consoles at the start are their pictures in `assets/systems/` (`neogeo.png`, `atarilynx.png`, `wonderswan.png`, each copied as
`base.png`), from Evan Amos's public-domain photos with the logos painted out, converted with PixelLab (sources and licences in
`assets/systems/SOURCES.md`). No new photo or conversion: only `rig.json`, measured on those pictures: the AES's slot along
the top (its big cartridge goes straight down, label to the front), the Lynx's card slot and the WonderSwan's cartridge
slot at the back, behind the top edge (label to the back, as their manuals show), the displays' glass for their light.
Before, these three had no rig: a stand-in cartridge landed on the console with a white glow (ritual inventory 19.11.).

## neogeo, atarilynx, wonderswan, ngpc, gbc, gamegear again from their photos (03.12.2026)
Their `base.png` is converted anew, in the look of the other rigs (the first four were the shelf's outlined pictures, in navy
instead of their real black, grey and lavender; GBC and Game Gear had a grey patch, glare and leftover lettering). Same
public-domain photos by Evan-Amos (Commons API, licence "Public domain", checked 2026-12-03):
- neogeo: https://commons.wikimedia.org/wiki/File:Neo-Geo-AES-FL.jpg
- atarilynx: https://commons.wikimedia.org/wiki/File:Atari-Lynx-Handheld-Angled.jpg
- wonderswan: https://commons.wikimedia.org/wiki/File:WonderSwan-Black-Left.jpg
- ngpc: https://commons.wikimedia.org/wiki/File:Neo-Geo-Pocket-Color-Blue-Left.jpg
- gbc: https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Color-FL.jpg
- gamegear: https://commons.wikimedia.org/wiki/File:Game-Gear-Handheld.jpg
Lettering, logos and button labels painted out with the plastic around them (SNK, NEO-GEO, LYNX, ATARI, WonderSwan,
NEOGEO POCKET COLOR, SNK emboss, Nintendo, GAME BOY COLOR, SEGA, GAME GEAR, POWER/START/SELECT/OPTION/A/B/1/2),
the Game Gear's D-pad glare toned down, cut out and stretched onto the old picture's box (at most 4 % in one direction) so
`rig.json` (slot, display, LED) fits unchanged; PixelLab image-to-pixelart v2 (strength 300, three seeds each, the cleanest
kept), hue and saturation taken back from the photo with PixelLab's value kept, its background and light rim removed.
`neogeo/over.png` is new: the console in front of its slot's front edge, so the cartridge goes into the slot. After
conversion: the GBC's glass 15 % darker (an unlit screen; the photo's studio-lit one left no room for its light), a few light
specks left of the lettering on the Lynx's and the NGPC's bezel given the plastic's colour round them. The DS was converted
too and not kept (no better). Game Gear's and DS's `display.fuzz` 16: at 24 their light ran onto the bezel.
PixelLab: 23 credits (3 of them for the DS not kept). The conversion script and its lettering boxes are kept with the
working files, outside the repository.

## Clean-ups 04.12.2026: gamegear, gamecube, psp, gba-sp
- gamegear `base.png`: the logo's red, green and blue stripes on the bezel given the bezel's colour round them.
- gamecube `under.png`: its rim had a comb of stripes (pixels repeated past the photo's edge when it was warped); those
  columns are now the rim's colour, smoothed across the columns and darker towards the edge. Test: `insert_rig::tests::no_rig_picture_has_a_comb_of_repeated_edge_pixels_along_its_rim`.
- psp `front.png`: the blown-out white glare on its four shoulder corners toned to the plastic, an orange patch at the bottom
  right given its neighbours' colour; `base.png`: the open UMD bay darker and calmer (less contrast and colour), skin-coloured
  pixels on the bottom edge and light fringes on the top corners removed; light rim pixels all round toned to the plastic. No new conversion.
- gba-sp `top.png` (the closed lid's outside): converted again from
  [Game Boy Advance SP Close.jpg](https://commons.wikimedia.org/wiki/File:Game_Boy_Advance_SP_Close.jpg), PiaCarrot,
  **[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)** (Commons API, 2026-12-04), modified: the lid's face perspective-warped onto the old lid's shape (the corner
  with the Nintendo plate left out of the source area), recoloured from pink to the SP's own Pearl Blue (hue and saturation of
  `under.png`, brightness raised to the SP's top), PixelLab image-to-pixelart v2, three seeds, seed 2 kept, 3 credits. The
  derived `top.png` is CC BY-SA 3.0.

## famicom, tg16, pc, segacd, neocd
Derived from the consoles' own public-domain pixel-art pictures in `assets/systems/` (`famicom.png`, `tg16.png`, `pc.png`, `segacd.png`, `neocd.png`, sources and licences in `assets/systems/SOURCES.md`), with outer spine rims cleaned for the launch stage and mechanism layers built directly from each console's pixel grid:
- `famicom`: `base.png` with darkened top cartridge slot recess behind the eject lever; `over.png` holds the console in front of the slot lip so the cartridge drops down behind it.
- `tg16`: `base.png` with the front HuCard ramp and darkened mouth; `over.png` holds the upper shell and side walls around the channel so the HuCard slides in contacts first, label up.
- `pc`: `base.png` from the IBM PS/1 picture; `over.png` holds the monitor and upper drive bezel above the 3.5-inch floppy slot so the floppy disk slides in shutter first and triggers the green drive LED.
- `segacd`: `base.png` padded for the extended front-left motorized tray bay; `tray.png` is a pixel-art CD tray matched to the Model 1 palette; `over.png` hides the retracted tray deck behind the upper Mega Drive and Sega CD housing.
- `neocd`: `base.png` with an open top-loading CD well, platter, laser sled, and spindle hub; `top.png` cut along the lid seam from the closed console; `under.png` in darkened lid plastic with its central magnetic clamp; `over.png` holds the front rim.

## Console colours 6 (3ds-aqua, 3ds-black, nds-black, psp-white, ps2-silver)
Pixel-registered plastic recolours of the existing rig files (`3ds/base.png`, `nds/base.png`, `psp/{front,base,top,under}.png`) matching the shelf pictures in `assets/systems/colours/`. Each handheld variant keeps its exact display glass pixels so `insert_rig::display_mask` stays identical to the original; `psp-white` includes its own Ceramic White `front.png` and darkened underside. `ps2-silver` is its own pixel frames from the PS2 Fat pixel art (`ps2-silver/pixel_*.png`, see `## ps2`). Licences are those of the original public-domain/CC0 files they derive from.

## Top-slot cartridges and CD-ROM2 (atari2600, atari7800, atarijaguar, pcenginecd, sega32x)
- `atari2600`, `atari7800`, `atarijaguar`, `sega32x`: `base.png` is the system picture from `assets/systems/<id>.png` (Evan Amos public-domain photos, sources and licences in `assets/systems/SOURCES.md`), with `over.png` cut along the front lip of the cartridge slot so each cartridge drops behind the front shell edge. `rig.json` measures the slot and seat directly on each picture (`atarijaguar` also places the red power LED below the orange power button). No new PixelLab credits.
- `pcenginecd`: derived from `assets/systems/pcenginecd.png` (Evan Amos, public domain). `top.png` cuts out the circular CD-ROM2 lid; `under.png` is the lid's molded dark plastic underside with a central disc clamp; `base.png` replaces the lid interior with an open CD well using the public-domain spindle and optical pickup detail from `saturn/base.png` (derived from Evan Amos's `Nintendo-GameCube-Console-FL-Open.jpg`) toned to the unit's dark charcoal-navy palette; `over.png` keeps the front lip arc of the disc well. No new PixelLab credits.

## Additional console colours (dreamcast-black, gba-sp-cobalt)
- `dreamcast-black` (Sega Sports Black): pixel-for-pixel recolour of `dreamcast` (`base.png`, `over.png`, `top.png`, `under.png`) onto matte charcoal-black plastic while preserving the open CD well spindle, optical pickup accents, and controller port recesses; uses `dreamcast/rig.json`. Public domain (derived from Evan Amos's Dreamcast and GameCube rig files).
- `gba-sp-cobalt` (Cobalt Blue) and `gba-sp-flame` (Flame Red): the Pearl Blue SP's pixel-art frames (`gba-sp/pixel_closed.png`, `pixel_half.png`, `pixel_open.png`) with their palette recoloured by `assets/systems/tools/recolour_palette.py` (Cobalt Blue `#1B46A8`, highlight `#6B9DF5`; Flame Red `#C41E22`, highlight `#FF9A8A`; contrast 1.6). Every pixel and the outline stay the original's, so the colours use `gba-sp/rig.json` as they are. Same licence as the Pearl Blue pixel art (`assets/systems/SOURCES.md`, pixel-art console refresh).

## 3do, virtualboy, pokemini, fds, supergrafx, sg-1000, colecovision, vectrex
Each rig's `base.png` is the console's own shelf picture (`assets/systems/<id>.png`; photo, licence and conversion in
`assets/systems/SOURCES.md`), at its size. No new PixelLab credits for the consoles. What was changed on them:
- The pale outline the dark consoles carry on the shelf (`supergrafx`, `colecovision`, `vectrex`) removed, so they show no halo on the stage.
- Single light pixels left on dark outlines and cables (the shelf rim's remains) given the dark colour round them.
- Each slot opening painted in along the slot measured on the picture, in the console's darkest colour with a one pixel
  lip of its plastic where the picture shows the slot's front edge. `over.png` is the console beyond the slot's front
  edge (in the plane the medium moves in), so the medium goes in behind it and never shows a cut edge.
- `3do/tray.png`: the GoldStar 3DO's disc tray. No public-domain photo of it open exists, so it is drawn in the console's
  colours: a dark deck with the disc's round recess and spindle, the drawer front in the grey of the console's drawer. It
  slides out of a slit painted under the drawer front, along the console's depth, and takes the disc in.

How each medium goes in (checked against the consoles' manuals and their games' instructions where those say it):
- `3do`: the disc is laid on the open tray from above, label up; the tray takes it in.
- `virtualboy`: the Game Pak goes up into the slot under the front of the visor, contacts first; the console stands on its stand.
- `pokemini`: the cartridge goes down into the top at the back, label to the back, as on the Game Boy; the display lights.
- `fds`: the Disk System's Quick Disk (`assets/media/game/quickdisk.png`) slides flat into the slot in the drive's front, read
  window first, label up, all the way in.
- `supergrafx`: the HuCard slides flat into the slot in the front, contacts first, label up, half of it staying out.
- `sg-1000`, `colecovision`: the cartridge goes straight down into the slot in the top, label to the front.
- `vectrex`: the cartridge slides flat into the slot low in the right side, label up, connector first.

## amiga, c64, zxspectrum, atari5200, atari800, intellivision, psvita
Made from the systems' own public-domain pictures in `assets/systems/` (`amiga.png`, `scene/c64.png`, `zxspectrum.png`,
`atari5200.png`, `atari800.png`, `intellivision.png`, `psvita.png`; sources and licences in `assets/systems/SOURCES.md`),
unchanged. No new PixelLab credits. Each `base.png` is the picture as RGBA; each `over.png` is the part of the same picture
in front of the medium, cut along the slot measured on it. Nothing is drawn.
- `amiga`: the Amiga 500's drive is in its right side, which the picture shows edge on. The 3.5-inch disk lies flat, turned a
  quarter round so its shutter leads, and slides in to the left; `over.png` is the right part of the machine. The drive light
  is the lower of the two lights above the keypad. Also for the Amiga 500 and 1200 folders; the CD32's discs keep the plain start.
- `c64`: the start's own picture, the C64 with its 1541. The 5.25-inch disk lies flat, label up, turned half round so its read
  window leads, and goes into the slit of the drive's front; `over.png` is the drive above the slit's upper lip. The drive's
  light comes on once the disk is in.
- `zxspectrum`: the +2's built-in tape deck. The tape goes down into its door, the open tape edge first, and shows through the
  door's window; `over.png` is everything below the door's top edge except that window.
- `atari5200`: the cartridge goes straight down into the slot in the middle of the top; `over.png` is the console in front of
  the slot's front lip. The power light is the red one at the front right.
- `atari800`: the cartridge goes straight down into the left cartridge slot under the hatch on the top; `over.png` is the
  computer in front of the slot. Only cartridge images (`.car`, `.rom`, `.bin`) use it; disk images and programs keep the plain start.
- `intellivision`: the slot is in the console's right end. The cartridge lies flat, label up, its contacts towards the
  console, and slides in along the console's length, staying out by a part of its length; `over.png` is the console behind
  the plane of that end.
- `psvita`: the game card goes into the slot in the top edge, left of the middle, behind the console (as the DS's), its label
  to the front. The display lights up with the game.

## ps3 and ps3-white
Photo: [Sony-PlayStation-3-CECHA01-Console-FL.jpg](https://commons.wikimedia.org/wiki/File:Sony-PlayStation-3-CECHA01-Console-FL.jpg), Evan-Amos (Wikimedia Commons), Public domain (Commons API).
Painted out with the surrounding plastic and chrome: the PLAYSTATION 3 lettering across the curved top, the coloured PlayStation emblem on the chrome trim and its reflection on the lower ledge, and the SONY lettering on the right front lip. The white table reflection under the left front overhang was removed from the cutout, dark tones were lifted gently so the piano-black shell reads clearly on dark shelves, and edge defringing cleared the white studio backdrop.
`over.png` holds the console pixels above the upper lip of the front Blu-ray slot so the disc slides cleanly into the mouth and stays hidden once seated; the green power LED and blue disc LED sit on the right front indicator bar.
`ps3-white` (Ceramic White) derives from the same cleaned public-domain photo, mapping the upper glossy shell to ceramic white while keeping the chrome fascia, dark slot, touch ledge and cooling vents unchanged.

## wiiu and wiiu-white
Photo: [Nintendo-Wii-U-Console-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Wii-U-Console-FL.jpg), Evan-Amos (Wikimedia Commons), Public domain (Commons API).
Painted out with the surrounding plastic: the embossed Nintendo oval at the rear top corner, the Wii U lettering on the lower right front face, and the small printed button captions (DISC, EJECT, POWER, SYNC), keeping the physical button icons and red Sync button intact. Dark tones were balanced for rich glossy black on dark shelves with zero white edge fringe.
`over.png` holds the console pixels above the upper lip of the front optical slot so the disc slides cleanly inside and stays hidden once seated; the blue power LED sits on the Power button and the white disc LED sits above the Eject button.
`wiiu-white` (Basic White) derives from the same cleaned public-domain photo, mapping the glossy shell to studio white while preserving the dark disc slot, cooling vents, rubber feet and red Sync button.

## Handheld seats: behind the screen's middle, flush
Every handheld's rig is drawn on the shelf start and on the dual-screen deck alike, in every colour (a colour of the GBA,
the GBC, the DS, the 3DS or the PSP is its photographed rig in that colour). The seats of the cartridges and cards that go
in at the back (`seat`, and `pixel_rig.seat` for the pixel-art frames) are measured on each picture's own screen: the
medium's middle lies on the line down the handheld's sides through the middle of its screen (the Vita's a fifth of the
screen's width left of it, where the PCH-1000's card slot is), and in, its top edge lies under the case's outline across
its whole width, as a real handheld's cartridge closes with its case. The Advance SP's cartridge ends in its front slot,
under two pixels of it showing there. `slot` moves along with each seat. Checked by `console_deck`'s
`every_handheld_rig_and_colour_seats_its_medium_behind_the_screen_s_middle_and_flush` and
`gba_sp_cartridge_closes_flush_with_its_front_slot`.
