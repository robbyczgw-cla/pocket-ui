# Options

Pause menu → **Options** lets you dial in visuals, controls, cheats, shortcuts and performance for the game you're
playing. This page covers games running in pocket-ui's own player ([Systems](systems.md#on-pocket-uis-own-host)).
PlayStation 2, GameCube, Wii and 3DS have their own compact Options ([Options for PlayStation 2, GameCube, Wii and
3DS](options-big.md)), while RetroArch and standalone emulators open [Runs on](#runs-on). Want to tweak a game before
launching it? Press START on its card for [Game options](#game-options).

| Entry | What it holds |
|---|---|
| **Picture** | Scaling, visual look, screen frame, orientation, 3D resolution, Mode 7 and Dreamcast widescreen, with a live preview. |
| **Emulator** | Core-specific tweaks like colour palettes or sprite limits (shown when the core offers them). |
| **Controls** | Per-button mapping, stick/D-pad swaps, DS stylus/layout actions and Hold to toggle. |
| **Cheats** | Libretro cheat database plus your own `.cht` files (one-time Wi-Fi download on TrimUI). See [Cheats](options-cheats.md). |
| **Shortcuts** | Toggle individual HOME + button in-game shortcuts. |
| **Speed, rumble, fan** | Fast-forward speed and button, rewind and its button, Earlier states, on-screen overlay, rumble, performance, fan and run-ahead. |
| **Bluetooth** | Connect or disconnect headphones and controllers you already paired, without quitting the game ([Bluetooth in a game](bluetooth.md#in-a-game)). Only on handhelds with Bluetooth. |
| **Zoom** | Magnify the paused frame 2x/3x for tiny text ([Zoom](big-text.md#zoom)). |
| **Manual & notes** | Read the game manual, local guides or write a personal game note ([The pause menu](pause-menu.md)). |
| **Runs on** | Pick which emulator/core runs this game or console (uses its own Save changes; see [Runs on](#runs-on)). |
| **Keep for** | Save tweaks to **This game** or **This console** (**Restore defaults** underneath resets them). |
| **Restart game** | The last row: starts the game from the beginning, as **Load → From the start** ([below](#restart-game)). |

Move with Up/Down (wraps at ends), change inline values (**‹ value ›**) with Left/Right or A, open subpages (**›**)
with A, and go back with B. **Every change applies live and saves immediately** to whichever scope **Keep for** shows
([below](#keep-for)).

**Per-game performance profiles:** Known Nintendo 64, PSP, Dreamcast (Flycast) and Linux PlayStation 2 (ARMSX2) titles start
with built-in settings tuned for your handheld's hardware class. Supported games display a calm **Tuned for this game** note
in Game options and the Pause menu with a **Reset to recommended** action if you want to return to the profile later. Your
own choices always win, and external Android emulator apps stay untouched.

## Picture

Pause menu → Options → **Picture** previews your tweaks live on a plain dark page (the paused game shows only in the preview,
not dimmed behind it as on the other pages):

- **The whole screen**, large, as the game will show it: scaling, placement and screen frame.
- **The 1:1 loupe** on its lower right corner: the pixels from the centre of the screen at their actual size, showing
  scanlines, LCD grid, SimpleTex, Pixel Transparency, CRT Phosphor, Old TV mask, Trinitron grille and Smooth exactly as they look in motion. A small frame on the whole screen marks
  where those pixels come from.

The preview has the same size for every console: the list shows up to four rows (fewer with larger text) and scrolls when a
console has more. Under it, a short explanation of the value you have chosen. Updates live on every press (or shows
"No picture" if unavailable).

### Play on

On a dual-screen Android handheld, **Play on** lets you choose **Top screen** (the default) or **Lower screen**
for the next launch. You can choose a screen for a whole console or just one game. Changing the screen for one
game leaves its other picture settings alone. Games that use both screens together skip this choice.

### Screen scaling

| Choice | What it looks like |
|---|---|
| **Integer** | Scales by whole pixel multiples so every pixel is identical, tack-sharp with black borders (e.g. Game Boy 7× at 1120×1008, GBA 5× at 1200×800, NES/SNES 4× at ~1170×896 / 1195×896). Picks the largest whole multiple that fits. |
| **Integer, smaller** | One whole step down so pixels stay razor-sharp while leaving breathing room for screen frames (Game Boy 6×, GBA 4×, NES/SNES 3×). |
| **Aspect** | Fills as much screen as possible while keeping the console's true aspect ratio (slightly uneven pixel sizes). |
| **Fullscreen** | Stretches edge to edge across the entire display. |

### Look

Pick the vibe of your screen in one row. Handhelds include **LCD grid**, **SimpleTex** and **Pixel Transparency**; TV consoles, arcade and computers include
**CRT Phosphor**, **Scanlines**, **Old TV** and **Trinitron**. **Custom** unlocks manual Sharpness and Effect combos below.

| Choice | What it looks like |
|---|---|
| **Clean** | Pure, even pixels with zero filters (default on every console). |
| **Smooth** | Sharp pixels with jagged diagonal stair-steps gently rounded off. |
| **Soft** | Subtle blur across the picture for a softer vintage look. |
| **Bloom** | Crisp image with gentle glow around bright highlights. |
| **LCD grid** | Handhelds: fine dark pixel grid like a classic portable screen. |
| **SimpleTex** | Handhelds: bright matte LCD micro-texture with a fine, non-darkening pixel grid and crisp edges at any scale. |
| **Pixel Transparency** | Handhelds: reflective LCD backing with paper grain, subtle pixel drop shadows and a fine backing-filled pixel grid, tuned per handheld (inspired by [PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541) by SkyWalker541, MIT). |
| **CRT Phosphor** | TV consoles, arcade and computers: lightweight CRT scanlines and energy-neutral phosphor mask designed for full 60 fps on every handheld, including H700 and TrimUI Brick. |
| **Scanlines** | TV consoles, arcade and computers: subtle CRT scanlines that brighten naturally on light areas. |
| **Old TV** | Scanlines plus a fine phosphor colour mask and soft glow (image only; pair with a [Screen frame](options-screen.md#screen-frame) for the TV cabinet). |
| **Trinitron** | TV consoles, arcade and computers: bright flat CRT look with brightness-adaptive scanlines, a fine vertical RGB aperture grille and subtle horizontal phosphor glow. |

On Anbernic H700 handhelds and the RK3326 ones (R36S and others), **Smooth**, **Scanlines**, **Old TV** and **Trinitron** are left out,
also under Custom. Their graphics chip can't draw them at full speed, and games would run at about half speed. **CRT Phosphor**
is built specifically to hold full 60 fps on those GPUs and stays available on every handheld. **Bloom**
uses Sharp there for the same reason. One of the four that you picked before keeps working and shows under **Custom**.

Picking a Look sets Sharpness and Effect together without touching scaling or frames. Any custom combo (like Soft +
Scanlines, or LCD grid on PlayStation) displays under **Custom** automatically.

Quick recommendations: **Pixel Transparency**, **SimpleTex** or **LCD grid** on handhelds; **CRT Phosphor**, **Trinitron** or **Old TV** + Integer scaling on NES, SNES, Mega Drive and PC Engine;
**Clean** on PlayStation, Saturn, N64, PSP, Dreamcast and DS.

**Pixel Transparency** *(handhelds, shown with Pixel Transparency)*: controls the strength of the reflective LCD backing, drop shadows and pixel grid. **Subtle** keeps richer colours with lighter LCD shadows, **Authentic** (default) matches the classic reflective LCD look, and **Strong** deepens the shadows, grid and backing texture.

**LCD colours** *(GBA, shown with LCD grid, SimpleTex and Pixel Transparency)*: **On** applies the richer, warmer palette GBA games were tuned for (turns
on automatically with LCD grid, SimpleTex or Pixel Transparency; hidden if the core's own colour correction is enabled under Options → Emulator).

### Custom: Sharpness and Effect

Picking **Custom** reveals two sub-rows: **Sharpness** (**Sharp** hard pixels, **Crisp** balanced sub-pixels at any
scale, **Soft** gentle blur) and **Effect** (**None**, **LCD grid**, **SimpleTex**, **Pixel Transparency**, **CRT Phosphor**, **Scanlines**, **Old TV**, **Trinitron**, **Bloom**, **Smooth**; all
available on any console, except the four above on H700 and RK3326 handhelds).

### Screen frame and Screen orientation

For console shells, CRT bezels, Ambient glow and vertical TATE rotation, see
[Screen frame and Screen orientation](options-screen.md).

### Resolution

Available for Nintendo 64, PSP, Dreamcast and PlayStation on Snapdragon 865 and Snapdragon 8 Gen 2 handhelds (both
pocket-ui OS and pocket-ui for Android), and for the Nintendo DS on the same handhelds with pocket-ui OS. Sets internal 3D
rendering sharpness: **Original** (N64 320×240, PSP 480×272, Dreamcast 640×480, PS1 ~320×240, DS 256×192 per screen) up to
**2x**, **3x** or **4x**, offering only multipliers verified to run full speed on your hardware.

- **Applies when you go back to the game:** it restarts where you are ([Emulator](#emulator) has the details). In pocket-ui for
  Android it takes effect on next launch. Saved per console or per game via [Keep for](#keep-for) → This game.
- Defaults to the sharpest full-speed tier per console:

| Handheld | Nintendo 64 | PSP | Dreamcast | PlayStation | Nintendo DS |
|---|---|---|---|---|---|
| Retroid Pocket Mini V2, Mini, Pocket 5, Flip 2 (Snapdragon 865) | 2x (3x offered) | 2x (3x offered) | 2x | Original (2x offered) | 2x (3x offered) |
| Retroid Pocket 6, Nova, AYN Odin 2 family (Snapdragon 8 Gen 2) | 2x (3x offered) | 2x (3x offered) | 2x | Original (2x offered) | 2x (3x offered) |

  *(Other Android chips, H700, RK3566 and RK3326 omit this row: H700/Rockchip use ROCKNIX's emulators for N64/Dreamcast,
  PSP plays at its own 480×272 there, and PS1 Enhanced Resolution stays under [Emulator](#emulator).)*
- The TrimUI Brick has no Resolution row either: N64 starts at its own 320×240 there, for full speed. For a sharper 640×480 picture
  set **Native Resolution Factor** to 2x under [Emulator](#emulator) (busy scenes run slower). It applies as soon as you go back to the game.
- PS1 defaults to Original because 2x (Enhanced Resolution) can black out pause menus in a few titles (like Crash
  Bandicoot 2).
- When this row is present, the duplicate resolution switch under Emulator is hidden to keep one clear place.
- Nintendo DS: the row applies to DSperate, the default there. Its GPU draws the 3D larger, and the 2D parts (menus, text,
  sprites) keep their own pixels. melonDS (picked under Runs on) has no Resolution and plays at the DS's own size. On pocket-ui for Android
  the DS plays at its own size.

### Mode 7

Super Nintendo games on Snapdragon 865 and 8 Gen 2 handhelds (pocket-ui OS and pocket-ui for Android). Enhances the
SNES's rotating/tilting Mode 7 floors in *Super Mario Kart*, *F-Zero*, *Pilotwings* and more:

- **Original:** classic SNES resolution (Snes9x).
- **HD:** crisp high-res Mode 7 floors (2× on Snapdragon 865, 3× on Snapdragon 8 Gen 2), so distant tracks look razor clean
  while sprites and HUD stay authentic.
- **HD widescreen:** extends Mode 7 tracks to fill 16:9 displays on widescreen handhelds (Retroid Pocket 5, Flip 2,
  Pocket 6, Odin 2 family; omitted on 4:3/square screens like Mini V2). Menus stay 4:3, and sprites near screen edges
  may pop in slightly since the original game never drew off-screen.
- pocket-ui for Android offers Original and HD (its bsnes core supports HD without widescreen).
- On pocket-ui OS, HD / HD widescreen run on **bsnes-hd** instead of Snes9x (slightly warmer CPU; in-game saves
  carry over, while Continue states from the other core stay separate so the game starts fresh once). pocket-ui brings
  its own bsnes-hd for cards whose system has none; if it is still missing, the game plays Original on Snes9x and says so.
- **Takes effect on next launch**, saved per console or per game via [Keep for](#keep-for) → This game.

### Widescreen

Dreamcast games, wherever pocket-ui plays them with Flycast (pocket-ui OS, pocket-ui beta for dArkOS and pocket-ui for
Android; on pocket-ui OS the H700 and the other small-chip handhelds keep the Dreamcast on the system's own emulator).
Shows more of the game at the sides, in 16:9:

- **Off** (default): the console's own 4:3.
- **Patch:** Flycast's widescreen patch for the game, made for that game and clean. Many well-known games have one
  (*Sonic Adventure*, *Crazy Taxi*, *Soulcalibur* and more); a game without one stays 4:3.
- **Hack:** every 3D game draws wider. Works everywhere, but the revealed sides can show gaps, missing walls or
  objects popping in; menus and 2D screens stay 4:3 in the middle.
- The picture takes the 16:9 shape by itself (with the Dreamcast's starting scaling, Aspect). On a 4:3 or nearly square
  screen like the Mini V2's it gets black bars above and below instead.
- Vertical arcade-style games stay as they are.
- **Applies when you go back to the game**, like [Resolution](#resolution), saved per console or per game via
  [Keep for](#keep-for) → This game. The Emulator page's own widescreen switches are hidden to keep one clear place.

### Starting values per console

| Consoles | Starts with |
|---|---|
| Disc and 3D consoles: PlayStation, Mega-CD, PC Engine CD, Saturn, Nintendo 64, PSP, Dreamcast | **Aspect**, **Crisp**, None, frame None |
| Nintendo DS (stacked dual screens) | **Aspect**, **Crisp**, None, frame None |
| ScummVM (320×200 adventures) | **Aspect**, **Crisp**, None, frame None |
| All other handhelds and 2D home consoles | Integer, Sharp, None, frame None (on pocket-ui OS, Aspect and Crisp where Integer leaves much of the screen black, see below) |

On pocket-ui OS, handhelds and 2D home consoles start at **Integer** when whole-number steps give a big picture on your
screen. When Integer would be less than 85 % as tall as the biggest picture that fits, they start at **Aspect** with
**Crisp** instead, so nothing shimmers. On a 640×480 screen that is the Game Boy Advance (640×427 instead of 480×320),
WonderSwan, Master System, Virtual Boy, PICO-8 and TIC-80. On a 720×720 screen it is the NES, SNES, Mega Drive, Master
System and Virtual Boy, and on the Retroid Pocket Mini V2 the Master System. A choice you saved for a console or a game always stays, and
with a Screen frame on they keep Integer, which leaves the frame room. pocket-ui for Android keeps Integer.

Every console starts clean with no effect or frame. Turn on [Settings → Playing → Screen frames](settings-playing.md#screen-frames)
(**Handhelds** or **Every console**) to default to **Auto** frames without overriding per-game or per-console choices.

## Emulator

Pause menu → Options → **Emulator** exposes the active core's own tweaks (palettes, colour correction, accuracy hacks)
while hiding desktop clutter. Open groups with A/Right, adjust with Left/Right, skip 5 values on long lists with L1/R1.
Most settings apply when you resume. A few are read by the core only when it starts, like the N64's internal resolution; their
note says so. When you go back to the game, pocket-ui saves where you are, restarts the core and continues from there in a few
seconds. **Load → From the start** begins the game again with the new settings. In RetroAchievements Hardcore, for games
without save states, and in pocket-ui for Android, these settings apply the next time you start the game.
For the Nintendo DS with melonDS, the renderer isn't listed: melonDS plays with its software renderer at its own size,
because its OpenGL renderer draws some 3D textures wrong (an OpenGL renderer you picked there before stays). For sharper DS
3D, use DSperate and
[Resolution](#resolution).

## Controls

Pause menu → Options → **Controls** customises in-game controls per game or console:

- **Left stick as D-pad** (On/Off): On by default except PlayStation (where both sticks are analogue).
- **D-pad as left stick** (On/Off, stick-based consoles like PS1/N64/PSP/Dreamcast): lets stickless handhelds (TrimUI
  Brick, RG35XX Plus/SP, RG28XX, RG34XX) walk smoothly in 3D games (On by default for N64/PSP/Dreamcast on stickless
  units; moving a real stick always wins).
- **Button rows** (A, B, X, Y, L1, R1, L2, R2, L3, R3, Select, Start, D-pad): map each physical button to any console
  input or **None**. Stepping through a row changes only that button; the input it ends on swaps with the button that
  had it.
- **Blow into mic (Nintendo DS):** Hold **L3** (press the left stick in) while a game asks you to blow.
  If your handheld has no L3, assign **Blow into mic** to another button under **Pause → Options → Controls**.
  Both DSperate and melonDS DS simulate the sound without recording you.
- **Nintendo DS actions:** bind **Stylus mode** or **Screen layout** to any button (saved per game or console on Linux
  and Android). On stickless handhelds, **L2** toggles Stylus mode (D-pad moves pointer, DS A touches/drags; release held
  directions when toggling) and **R2** taps to swap screens (top/bottom or top-only/bottom-only) or holds to cycle
  layouts. Handhelds with sticks (like the TrimUI Brick Pro) keep L2 and R2 as they are and steer the stylus with the
  right stick; R2 touches, and pressing the right stick in (**R3**) shows the next layout. To swap the screens with a
  tap there, give **Screen layout** a button under Pause → Options → Controls. The first line of that page says which
  button has Screen layout now, and the R3 row says that it shows the next layout. A press shorter than 0.4 seconds
  swaps the screens, a longer one shows the next layout, even when you let go just after that point.
- **Hold to toggle** ([details](big-text.md#hold-to-toggle)), **Reset controls** and **Controller setup**
  ([per-controller mapping](controls-settings.md#controller-setup)).

Multiplayer maps use the same per-game layout by physical button position (printed right button = A, unaffected by menu
[Button layout](settings-sound.md#button-layout)). HOME and SELECT + START quit always stay bound to their real buttons.
On TrimUI Brick, F1 and F2 are global shortcuts configured under Settings → Controls → **Lights & buttons** and cannot
be mapped to console inputs.

## Cheats

Available on pocket-core whenever the libretro cheat database or your own `.cht` file matches the game (one-time Wi-Fi
download on TrimUI). Full guide: [Options: Cheats](options-cheats.md).

## Shortcuts

Pause menu → Options → **Shortcuts** toggles each HOME + button combo in pocket-core:

| Row | Keys | What it does |
|---|---|---|
| **Save state** | HOME + R1 | Quick-save to the active slot. |
| **Load state** | HOME + L1 | Quick-load from the active slot. |
| **Change slot** | HOME + Left / Right | Cycle active save slot (1 to 8). |
| **Fast-forward** | HOME + R2 | Toggle fast-forward on/off (speed, [button and mode](#fast-forward-and-rewind-buttons) set under [Speed, rumble, fan](#speed-rumble-fan)). |
| **Rewind** | Hold HOME + L2 | Rewind while held (requires Rewind On under [Speed, rumble, fan](#speed-rumble-fan); [another button](#fast-forward-and-rewind-buttons) can be chosen there). |
| **Screenshot** | HOME + A | Save a [screenshot](playing.md#screenshots) silently without pausing. |
| **Over the game** | HOME + Y | Cycle [Over the game](pause-menu.md#over-the-game) (Off → FPS → FPS + sensors → Pixel Path) until you quit. |
| **Zoom** | HOME + X | Magnify the paused frame ([Zoom](big-text.md#zoom); B returns; Off by default). |
| **Quick quit** | HOME + START | Quit the game in one step. It saves just like **Quit** in the pause menu, following [Continue where I quit](settings-playing.md#continue-where-i-quit), and asks first if the SD card can't take the save. Off by default, and never in Kids Mode. |

Brief toasts confirm actions ("Saved to slot 3", "Slot 4 is empty", "Screenshot saved"). Inputs never leak into the game
while HOME is held, and analogue L2/R2 trigger halfway down. Disable any shortcut here individually.

### Shortcuts in RetroArch games

RetroArch games on pocket-ui OS get the same HOME combos automatically (respecting any switches turned Off here):

| Keys | In RetroArch |
|---|---|
| HOME + R1 | Quick-save (shared with pause menu Save/Load). |
| HOME + L1 | Quick-load. |
| HOME + R2 | Toggle fast-forward. |
| Hold HOME + L2 | Rewind (when **Rewind** is On under Runs on). |
| HOME + A | Capture a screenshot into Settings → Games → Screenshots. |
| HOME + Y | Toggle RetroArch's FPS counter (follows Over the game switch). |
| HOME + X | Open RetroArch's own menu. |
| HOME + START, twice | Quit RetroArch and save Continue state (double-tap prevents accidents). With **Quick quit** On, one press is enough. |

HOME still opens the pause menu and HOME + SELECT opens [Recent games](playing.md#recent-games). **Change slot** and
**Zoom** aren't available in RetroArch; check Pause menu → Options (Runs on) → **Shortcuts** mid-game for the exact
active list.

On ROCKNIX, pocket-ui writes only hotkey lines to `retroarch.cfg` and sets `system.autohotkeys=0` (using your pad's HOME
key, or SELECT if it has none). In pocket-ui for Android and pocket-ui beta for dArkOS, RetroArch keeps its own keys,
including its two-press quit.

## Speed, rumble, fan

Pause menu → Options → **Speed, rumble, fan** (**Speed & rumble** on handhelds without a fan of ours: H700, Rockchip,
RG Rotate (pre-alpha, at your own risk), TrimUI Brick and pocket-ui for Android; bold values are defaults):

| Setting | Choices | What it does |
|---|---|---|
| **Fast-forward speed** | 2x, 3x, **4x**, 8x, As fast as possible | Fast-forward multiplier (mutes audio, displays "FF 4x"). |
| **Fast-forward button** | **HOME + R2**, R2, L2, L3, R3, Select + R2, Off | What starts fast-forward. See [Fast-forward and rewind buttons](#fast-forward-and-rewind-buttons). |
| **Fast-forward mode** | **Toggle**, Hold | **Toggle**: press once for on, again for off. **Hold**: fast only while you hold the button. |
| **Rewind** | **Off**, On | Buffers the last minute so holding the Rewind button rewinds smoothly ("REWIND", muted; costs extra CPU/battery). |
| **Rewind button** | **HOME + L2**, L2, L3, R3, Select + L2, Off | What you hold to rewind. |
| **Earlier states** | Off, **On** | Auto-snapshots every 5 minutes (last 30 min) plus session start for pause menu **Earlier** ([Earlier](pause-menu-saves.md#earlier)). **Defaults Off on N64, PSP, DS, Dreamcast and Saturn** (8 to 40 MB states). Capped at 100 MB/game and 1 GB total. |
| **Over the game** | **Off**, FPS, FPS + sensors, Pixel Path (with Pixel Path in the pause menu) | Live overlay: **FPS** ("60 FPS   CPU 23%"), **FPS + sensors** (adds temp, fan, battery; [details](pause-menu.md#the-fps-line-and-sensors)), or **Pixel Path** ([details](pause-menu.md#pixel-path-over-the-game)). Defaults to Settings → System → Advanced → [Over the game](settings-playing.md#over-the-game). |
| **Rumble** | Off, Low, **Medium**, High | Vibration intensity for rumble-capable games. With [Game rumble](settings-sound.md#game-rumble) Off, no game rumbles and the row's line says so. |
| **Performance** | Battery, **Auto**, Max | **Auto** *(formerly Balanced)* scales dynamically; **Battery** caps CPU around half speed for light 2D; **Max** locks top clocks. |
| **Fan** | Very quiet, **Quiet**, Auto, Cool | Game cooling curve (smooth with [Smooth fan](performance.md#smooth-fan) On; hidden on fanless H700 and TrimUI Brick). |
| **Run-ahead** | **Off**, 1 frame, 2 frames | Cuts 1 to 2 frames of internal game latency on supported 8/16-bit and handheld cores (NES, FDS, SNES, GB/GBC/GBA, Mega Drive, Master System, Game Gear, SG-1000, PC Engine, SuperGrafx, Atari 2600, WonderSwan, Virtual Boy). See [Run-ahead](#run-ahead). |

### Fast-forward and rewind buttons

In pocket-core games you can put fast-forward and rewind on a single button instead of a HOME combo, per console or per
game ([Keep for](#keep-for)). That helps with a controller that switches off when HOME is held for long, as PlayStation
pads do after about 10 seconds.

- A single button (R2, L2, L3, R3) no longer reaches the game, even if the game uses it. With **Select + R2** or
  **Select + L2**, Select still reaches the game and only the second button is kept from it.
- A Select combination wins over the single button in it: with L2 for fast-forward and Select + L2 for rewind,
  Select + L2 only rewinds.
- **Off** here and **Off** under [Shortcuts](#shortcuts) are the same switch.
- RetroArch games keep HOME + R2 and HOME + L2; only **Off** applies to them.

- Rewind starts Off because it uses extra battery. Loading a state resets the rewind buffer. PlayStation keeps fewer
  moments than lighter consoles, so rewinding looks a little choppier there but runs at the same speed.
- If rewind would slow a game down on your handheld, it turns itself off for that game and tells you. It also says so
  when a game needs too much memory for it (Dreamcast and PSP). Your setting stays on for your other games.
- Performance and Fan reset automatically when you exit, even after a crash.
- Games without overrides inherit Settings → System → Advanced → [Performance & fan](performance.md) (or
  [Quick settings](quick-settings.md#quick-settings)); **Restore defaults** reverts to those baselines.

### Run-ahead

Many classic games inherently take 1 to 2 frames to respond on real hardware. Run-ahead simulates ahead with your inputs to
hide that lag, so jumps and dodges feel snappier without changing gameplay.

- **Recommended starting points:** start with **1 frame**; try **2 frames** only if a game still feels slightly heavy
  (if graphics visibly twitch when pressing a button, step back to 1 frame):

  | Console | Start with |
  |---|---|
  | NES, Game Boy, Game Boy Color, Master System, Game Gear, SG-1000 | 1 frame |
  | SNES, Mega Drive, PC Engine | 1 frame (many games handle 2) |
  | Game Boy Advance | 1 frame (2 frames can overwhelm heavy GBA games like F-Zero: Maximum Velocity on Mini V2 and auto-disable) |
  | Atari 2600, WonderSwan | 1 frame |
  | Famicom Disk System, SuperGrafx, Virtual Boy | 1 frame |

- Runs 2 to 3 internal frames per visible frame, using more CPU/battery ([HOST.md](../HOST.md)).
- Auto-disables cleanly with a message if a core doesn't support it, drops frames or fails deterministic replay.
- Pauses automatically during fast-forward and rewind; saves and cheats always use the real game state. Saved per game
  or console via [Keep for](#keep-for).

## Keep for

Changes save live; **Keep for** decides whether they apply to **This game** or **This console** (toggle with Left/Right
or A; starts on **This console** if the console already has custom settings, else **This game**). **Restore defaults**
(press A twice) wipes both game and console overrides. Games with their own overrides stay independent until you switch
**Keep for** back to **This console** or restore defaults.

## Restart game

Pause menu → Options → **Restart game** starts the game from the beginning. Press A, then A again to confirm (the second
press counts once the question has stood for a moment, so a quick double press only asks); any other button takes the
question back. It does exactly what **Load → From the start** does
([Save slots](pause-menu-saves.md#save-slots-where-i-quit-and-before-load)): in-game saves and the cartridge clock stay,
and so does the moment saved by your last quit until the next **Save & quit** replaces it. One exception: after you
changed an emulator option that needs a restart, the game starts again as a new process. The moment you were on is saved
as **Where I quit** first, and the one from your last quit moves to **Previous quit**.

Up from the first row of Options jumps straight to Restart game. It is there for games played by pocket-ui's own player,
not in Kids Mode.

## Runs on

On ROCKNIX, if an emulator or its core is missing, the game stays on the shelf and tells you what to install.
You can choose a different emulator here.

Choose which emulator runs a game or console. The ways to this page:

- **Every platform (pocket-ui OS, TrimUI Brick, pocket-ui for Android):** Settings › Playing ›
  [Emulators](settings-playing.md#emulators), every console in one list; A on a console opens its Runs on. This is the
  main way.
- **A whole console, from the shelf:** X on the console opens its console page, then **START** (its hint bar says
  **START Runs on**). In the Cabinet, which has no console to select: X on a game, **X More** › **Console page**, then START.
- **One game:** X on the game opens its card, **START** (**Game options**), then **Runs on**.
- **In a running game (pocket-ui OS and TrimUI Brick):** Pause → Options → **Runs on**; for a game in RetroArch or a
  standalone emulator, Pause → **Options** opens this page straight away. PS2, GameCube, Wii and 3DS games: use the card's
  START instead.
- **pocket-ui for Android:** the pause menu has no Runs on; the emulator is chosen before the game starts, in one of the
  ways above.

The top row shows the active emulator (e.g. `pocket-core · mGBA` or `RetroArch · gpSP`), starting with **Default (…)**
followed by pocket-core and every working ROCKNIX emulator for that console:

- **pocket-core:** instant Continue, eight visual save slots, live Options, shortcuts, run-ahead, fast switcher and
  RetroAchievements.
- **RetroArch:** single auto-save on Quit, slower start, without pocket-ui's slots, Options or achievements.
- **Standalone:** ARMSX2, Dolphin and Azahar keep pocket-ui Save/Load/Options/Continue; PPSSPP (PSP), DuckStation
  (PlayStation), Mupen64Plus and Gopher64 (N64), Flycast (Dreamcast), melonDS and DSperate (DS), xemu (Xbox) and Supermodel (Model 3) have pocket-ui's
  Options, applied at the next start, and in-game
  saving; others use in-game saving only.

Nothing is kept until **Save changes**. Press B with a change still on screen and pocket-ui asks **Keep your change?**:
**For this console**, **For this game** (on a game's page) or **Leave unchanged**; each one closes the page, and B again
means Leave unchanged.

Save states never cross emulators; switching emulators boots from your in-game save. For Game Boy, Game Boy Color and
Game Boy Advance you can also pick **pocket-core · arqGBA** where it is on your handheld: it keeps its own saved
moments beside the other cores' (nothing is replaced), and the game's start tells you when the other core has moments
for it. On the TrimUI Brick and Smart Pro arqGBA is the Game Boy Advance default, and a game whose newest Continue (or,
without one, newest save slot) came from gpSP or mGBA keeps that core ([arqGBA](systems.md#armgba)).

The choice is stored as ROCKNIX's `<console>.emulator` and `<console>.core` lines in `system.cfg`, so ROCKNIX's own menu
sees it too. If you edit those lines by hand (over Samba or SSH) while pocket-ui runs, it uses them after **Restart
pocket-ui** (hold SELECT + START on the shelf); a choice made here or in ROCKNIX's own menu counts at once.

When RetroArch is picked, extra rows appear (applied on next launch): **Aspect ratio** (Core provided, 4:3, 3:2, 16:9,
Square pixels, Full screen), **Integer scaling**, **Smoothing**, **Shader** (None plus curated ROCKNIX CRT/LCD presets
like `crt-geom` and `lcd-grid-v2`), **Rewind**, **Run-ahead** (1 to 2 frames) and **Auto save and load** (turning Off
disables Continue). Rewind/run-ahead hide on heavy systems (N64, PSP, Dreamcast, Saturn, 32X). Includes **Shortcuts** in
the pause menu, **D-pad** / **Screen size** for [Phone games](systems.md#phone-games-j2me), and **D-pad** (**Automatic**,
**Left stick**, **D-pad**) for N64 and Dreamcast on RetroArch so stickless handhelds steer smoothly (never overwriting
your own RetroArch remaps; PPSSPP auto-maps D-pad to nub on stickless devices too).

Because emulator changes take effect on next launch, press **Save changes** (**For this console**, **For this game**, or
**Restore defaults**) to commit. Choices sync with ROCKNIX's own Emulator setting (`AUTO` = pocket-core). Filenames with
special characters (`[`, `*`, `$`) save at the console level.

## Game options

Press **START** on a game card or open **Game options** under **Your game** in Details.
**Runs on** comes first. On Android, the other main groups are **Picture** and **Controls**.

| Row | What it holds |
|---|---|
| **Runs on** | Emulator selection ([Runs on](#runs-on); B returns here). |
| **Picture** | Opens [Picture](#picture) settings for this game: Screen scaling, Look (Sharpness & Effect under Custom), Screen frame (+ colour/finish), Screen orientation, Resolution (N64/PSP/Dreamcast/PS1/DS), Mode 7 (SNES) and Widescreen (Dreamcast), previewed once in-game. |
| **Controls** | Button remapping and stick/D-pad options ([Controls](#controls)). |
| **Speed & shortcuts** | Opens [Speed, rumble, fan](#speed-rumble-fan) (Fast-forward speed, Rewind, Earlier states, Over the game, Rumble, Performance, Fan, Run-ahead) and all [Shortcuts](#shortcuts) (Save state, Load state, Change slot, Fast-forward, Rewind, Screenshot, Over the game, Zoom, Quick quit). |
| **ROM patch** | Choose the original game or a [patch](patches-msu1.md) when patches are available. |
| **Resolution** and emulator rows | [Options](options-big.md) for PS2, GameCube, Wii, 3DS and Xbox (applied next launch). |
| **Reset game options** | Clears this game's override so it inherits its console defaults again (shown only when customised). |

Changes save immediately to **this game's** settings, sharing the exact same file as Pause → Options with **Keep for →
This game**.
