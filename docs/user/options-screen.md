# Options: Screen frame and Screen orientation

Two display options from [Options → Picture](options.md#picture), explained in detail.

## Screen frame

| Choice | What it looks like |
|---|---|
| **None** | Plain black border around the game. |
| **Auto** | Picks a matching console or handheld frame automatically (see table below). |
| **Console** | The console the game ran on, all around the game, with its name printed on it. Game Boy, Game Boy Advance, PSP and DS games get a close look at the handheld on a warm desk; other handhelds get a dark handheld with a D-pad and buttons; home consoles get a CRT TV on a shelf. This frame picks the game's size itself (see below). **Game Boy model** (Game Boy and Game Boy Color only): By console, Original, Pocket or Color. |
| **Picture first** | The game as big as Screen scaling makes it. The edges around it take the console's colours and its name, plus a power light and a small POWER label where there is room. Home consoles also show a cartridge slot (or a disc lid) on top, controller ports and switches below, and vents on wide side strips. |
| **Ambient** | Softly bathes the border in the game's live colours (like bias lighting behind a TV), shifting smoothly as scenes change. |
| **DMG** | Classic original Game Boy: dark bezel with one rounded corner, twin accent stripes above the screen and a working power light. **DMG colour**: grey, clear, red, yellow, green or black. Offered for Game Boy and Game Boy Color. |
| **GB Pocket** | Slimmer Game Boy Pocket shell with tighter glass. **GB Pocket finish**: brushed silver or clear. Offered for Game Boy and Game Boy Color. |
| **GBC** | Game Boy Color bezel with **GBC colour** selector underneath: classic grey, indigo, clear purple, atomic purple, black, white or glacier blue (clear finishes are translucent). Offered for Game Boy and Game Boy Color. |
| **GBA** | Original landscape Game Boy Advance with rounded sides, peeking shoulder buttons and a small speaker grille. Offered for Game Boy Advance. |
| **GBA SP** | Open Game Boy Advance SP clamshell with the bottom hinge. **GBA SP finish**: platinum, cobalt, flame red or graphite. Offered for Game Boy Advance. |
| **DS** | Nintendo DS dual-screen frame with central hinge and top-screen speaker slits. Offered for Nintendo DS only (see below). |
| **PSP** | Glossy piano-black PSP shell with curved ends and a soft diagonal sheen. Offered for PSP only. |
| **CRT** | Vintage tube TV behind curved dark glass in dark plastic or wood (**TV cabinet** option appears below). |
| **Studio monitor** | Grey broadcast monitor with flat glass and bottom control knobs. |
| **Portable TV** | Compact portable TV with a telescoping antenna and tuning dial. |
| **Woodgrain** | Classic woodgrain front with a ribbed black top strip. |
| **Arcade** | Glossy black arcade bezel with two subtle light strips. |
| **Glow** | Slim rounded outline glowing softly in the console's shelf accent colour. |

Whenever a frame offers colour or finish choices, that row appears right below **Screen frame**. Console-specific shells
only appear for their matching system so the list stays tidy (though any previously saved choice for another console
still works).

Swan, Watch and Goggles are no longer listed manually, though **Auto** still draws them for WonderSwan, Game & Watch
and Virtual Boy.

Frames need border space around the picture, so they work with Integer, Integer smaller and Aspect scaling. Fullscreen
fills the entire screen with no room left. Frames sit strictly behind the game and never crop or cover pixels, resizing
automatically if the game changes resolution. Because standard Integer scaling leaves slim margins on some systems
(only 20 pixels per side on GBA), **Integer, smaller** gives frames extra breathing room so details like speaker
grilles, knobs and antennas can show.

**Your own bezels.** You can also use bezel sets you downloaded yourself, the kind with a `.png` and a matching `.info`
file per system. Copy the set's folder into `roms/frames/`, right beside `roms/bios/`, where a computer shows it when
you plug in the games card. pocket-ui also reads `/storage/.config/pocket-ui/frames/`, which it creates for you; when
both folders have a bezel for the same console, that one wins. Copy over Wi-Fi or with the SD card, for example
`frames/my-bezels/systems/gba-4_3.png` and `gba-4_3.info`. With **Screen frame**
on **Auto**, a console with a bezel in the set uses it; the others keep the built-in frame. pocket-ui picks the file made
for your exact screen size first (`gba-640x480` on a 640×480 screen, `gba-720x720` on 720×720). Next comes the one for
your screen's shape (`4_3` for 640×480 and 1024×768, `3_2`, `1_1` for 720×720, `16_9`), then the one without a size or
shape in its name. The bezel is scaled so its window lands on the game picture, so **Screen scaling** decides how big both
are. A bezel made for a full-size picture fits **Aspect** best; sets made for Integer scaling match **Integer**. With
another scaling the bezel can reach past the screen edge or leave black bands. Some bezels put their window off the
middle, for example at the top with the console's name in a band below it. Then the game goes into that window
instead of the middle of the screen, so the whole bezel stays on the screen: with **Aspect** the game fills the window,
and with **Integer** it takes the biggest whole-number size that fits in it. A bezel picture that can't be read gives
the built-in frame instead, with the game in the middle as usual.

**Console sizes the game itself.** It keeps room for the screen glass and the name, then makes the game as big as fits
in that space. It uses whole-number scaling when that fills the space well, and otherwise the largest size in the
game's shape, with Crisp keeping the pixels even. Aspect always takes the largest size, and Integer, smaller one whole
step down. Picture first never changes the game's size: it only fills what is left.

**The power light.** DMG, GB Pocket, GBA SP, GBA, PSP, Auto's WonderSwan frame and the Game Gear/Lynx lenses feature a
live power LED that behaves like real hardware: Game Boy and Pocket red LEDs dim at Battery low (5%, 10% on the RG Rotate, pre-alpha, at your own risk), GBA and SP turn
from green to red, PSP blinks orange and Game Gear flashes red. Console and Picture first have the same lights. It also double-blinks briefly whenever you save a state
(manual or auto). Turn off Settings → Look → Cozy extras → **Power lights** if you prefer a steady light.

**DS and the Nintendo DS.** The DS frame fits stacked dual screens (the default), placing its hinge right between them
or inside your emulator's screen gap. Switch to side-by-side or single-screen layouts and it gracefully swaps to a clean
screen lens.

When set to **Auto**, pocket-ui picks the frame for each system automatically:

| Console | Auto |
|---|---|
| Game Boy | DMG, grey |
| Game Boy Color | GB Pocket, clear |
| Game Boy Advance | GBA |
| Nintendo DS | DS |
| PSP | PSP |
| WonderSwan | Minimal pastel handheld |
| WonderSwan Color | Translucent skeleton handheld |
| Game & Watch | Brushed gold faceplate |
| Virtual Boy | Black visor with red trim |
| Atari 2600, Atari 7800 | Woodgrain |
| Game Gear, Neo Geo Pocket (Color), Lynx, Pokémon mini | **Handheld**: recessed dark lens with a small power LED where space allows |
| Every other console | **Monitor**: graphite surround with rounded corners |

Any frame you choose manually stays put; only **Auto** follows this table.

## Screen orientation

Some games were built for vertical screens: TATE shmups, many WonderSwan titles, and book-style Game Boy or DS games.
Held normally, they sit narrow in the middle with wide black bars. Turn your Pocket sideways and fill the screen:

| Choice | How you hold the Pocket |
|---|---|
| **Normal** | Standard landscape orientation. |
| **Turned left** | Rotated 90° left (D-pad at the bottom, face buttons at the top). |
| **Turned right** | Rotated 90° right (D-pad at the top, face buttons at the bottom). |

- The picture rotates upright and rescales for the vertical shape (for example, a 224 × 288 game jumps from 648 × 864 to
  1195 × 896 at Integer scaling).
- **The D-pad and sticks rotate automatically** so Up is always up in-game. Other buttons stay put; remap them under
  [Controls](options.md#controls) if needed. External Bluetooth controllers aren't rotated since you don't turn them.
- The pause menu, Quick settings and overlays stay in standard landscape; just turn the Pocket back when adjusting menus.
- Touch input rotates along with the picture.
- Only **Ambient** and **Glow** frames appear while rotated (console shells would sit sideways); switching back to Normal
  restores your frame.
- Screenshots (HOME + A) save the raw unrotated image straight from the emulator.
- Watch out for built-in emulator rotation: WonderSwan's core flips vertical games on SELECT, so combining both will
  rotate the image twice.
- Save this per game via [Keep for](options.md#keep-for) → This game.

Arcade games run in RetroArch and handle rotation differently: see [Arcade games](arcade.md#vertical-games).
