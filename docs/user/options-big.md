# Options for PlayStation 2, GameCube, Wii and 3DS

Opening **Options** in the pause menu shows a focused list for the game you're playing. Adjust values with Left/Right
(or A) and press B to go back. Every tweak saves for **this game only**.

| Option | PlayStation 2 | GameCube and Wii |
|---|---|---|
| Resolution | 1x to 3x, in 0.25x steps | 1x, 1.5x, 2x, 2.5x, 3x |
| Renderer | Vulkan, OpenGL | Vulkan, OpenGL |
| Widescreen | Widescreen patch On/Off (where supported) | Widescreen hack On/Off |
| Aspect ratio | 4:3, 16:9, Stretch | Auto, 16:9, 4:3, Stretch |
| Frame skip | - | Off, When slow |
| Show FPS | On/Off | On/Off |
| Performance | Max, Auto, Battery | Max, Auto, Battery |

Nintendo 3DS gets its own options:

| Option | 3DS |
|---|---|
| Resolution | 1x (native 3DS), 2x, 3x |
| Screens | Stacked (top above bottom), Large top (with small bottom screen), Top only |
| Renderer | Vulkan, OpenGL |
| Texture filter | Off, Bicubic, ScaleForce, xBRZ |
| Show FPS | On/Off (small corner counter) |
| Performance | Max, Auto, Battery |

## Xbox (experimental)

Options for Xbox games (running on hakuX in RetroArch). Changes **take effect next time you start the game** (the menu
reminds you) rather than restarting mid-session:

| Option | Xbox |
|---|---|
| Resolution | Original (native 480p), 2x (960p: sharper, heavier on GPU). Defaults to 2x on AYN Odin 2 and other Snapdragon 8 Gen 2 handhelds; Original elsewhere |
| Screen scaling | Aspect (4:3 with black bars, default), Fullscreen (fills screen), Integer (exact pixel multiples) |
| Save states | Off (default), On (experimental). On gives the game Save, Load and Continue where you quit, using the emulator's new save states. A save can take up to a minute. Keep saving in the game too |
| Performance | Max, Auto, Battery (applies immediately) |

Options set here apply to the current game; to set defaults for all Xbox games, use `xbox.pocket_resolution`,
`xbox.pocket_scaling` and `xbox.pocket_states` in ROCKNIX's `system.cfg` (matching pocket-core's Options → Picture → Screen
scaling names; `pocket_states` is `on` or `off`).

## PSP on PPSSPP

Options for PSP games running on PPSSPP on its own (chosen under the game's or the console's **Runs on**). PPSSPP can't take a
change while the game runs, and the game saves inside itself, so changes **take effect the next time you start the game**
(the menu says so). They are kept for this game, and you find the same rows on the game's This game page (START on its card), whose note under the list says they apply at the
next start on PPSSPP (the picture rows above them are pocket-core's):

| Option | PSP |
|---|---|
| Resolution | 1x (the PSP's own 480x272), 2x, 3x, 4x |
| Frame skip | Off, When slow (leaves out up to two pictures when the game falls behind), Skip 1, Skip 2 |
| Screen scaling | Aspect (the PSP's shape, default), Fullscreen (fills the screen), Integer (whole-number steps) |
| Show FPS | On/Off |
| CPU clock | Auto (as the game asks), 222 MHz, 333 MHz (can smooth out a game's own slowdowns) |

Defaults for all PSP games are the same keys without a game in ROCKNIX's `system.cfg`: `psp.internal_resolution`,
`psp.show_fps`, `psp.clock_speed` (ROCKNIX's own) and `psp.pocket_frame_skip`, `psp.pocket_screen_scaling` (pocket-ui's).
A game with PPSSPP's own game-specific settings (made in PPSSPP's menu) keeps those instead. The PSP has no rumble, so
there's no Game rumble row.

## PlayStation, N64 and Dreamcast on their own emulators

Games you set to DuckStation (PlayStation), Mupen64Plus (N64) or Flycast (Dreamcast) under **Runs on** get Options in
the pause menu and on This game too. As with PPSSPP, changes are kept for this game and **take effect the next time you
start it**. Each first value is what ROCKNIX uses when nothing is chosen:

| Option | PlayStation (DuckStation) | N64 (Mupen64Plus) | Dreamcast (Flycast) |
|---|---|---|---|
| Renderer / Video plugin | Software, OpenGL | Rice, GLideN64, Glide64mk2 | - |
| Resolution | 1x to 5x (OpenGL only) | Screen, 1x to 4x (GLideN64 only) | 1x, 1.5x, 2x, 2.5x, 3x, 0.5x |
| Aspect ratio / Widescreen | 4:3, 16:9, Stretch | 4:3, Fullscreen | Widescreen Off, On, Super wide |
| Frame skip | - | - | Off, Normal, Max |
| Show FPS | On/Off | On/Off | On/Off |

Defaults for all games of a console are the same keys without a game in ROCKNIX's `system.cfg` (`psx.`, `n64.`,
`dreamcast.` followed by `graphics_backend`, `internal_resolution`, `aspect_ratio`, `video_plugin`, `game_aspect_ratio`,
`auto_frame_skipping`, `show_fps`). A game with its own settings in the emulator's menu keeps those instead.

On a handheld with 1 GB of memory (the RG35XX family, R36S, Brick and the like) the PlayStation page keeps **Renderer**
on Software and **Resolution** on 1x: OpenGL there builds its shaders at a game's first start with almost no memory left
and can freeze the handheld for minutes. A game already set to OpenGL shows it; one press switches it back.
pocket-ui also tells DuckStation that its welcome wizard is done, so a game starts straight away the first time.
**Show FPS** shows Off for any value the emulator doesn't turn on (an older 0 or 1, say), just as the game plays it.

## DS, Gopher64 and xemu

The same goes for melonDS and DSperate on its own (DS), Gopher64 (N64), xemu (Xbox, when chosen instead of hakuX) and
Supermodel (Sega Model 3):

| Emulator | Options (first value: ROCKNIX's default) |
|---|---|
| melonDS | Renderer (Software, OpenGL), Resolution 1x to 5x (OpenGL only), Screen sizes (Even, Top bigger, Bottom bigger, Top only, Bottom only), Layout (Stacked, Side by side, Hybrid; without a choice it shows what your card plays: Side by side from ROCKNIX 20261101 on, Stacked before), Swap screens |
| DSperate | Frame skip (Off, 1 to 3), Integer scaling (Off, Letterbox, Crop), Smooth scaling, Anti-aliasing |
| Gopher64 | Resolution 1x to 4x, Integer scaling, Widescreen (stretched to 16:9), CRT filter, N64 overclock |
| xemu | Resolution 1x to 4x, Aspect ratio (Native, 4:3, 16:9), Screen fit (Integer, Scale, Stretch, Center), Show FPS |
| Supermodel | Renderer (Legacy, New), Widescreen (Off, On, With backgrounds), Stretch, CPU clock (Auto: ROCKNIX's speed for the game, 33 to 166 MHz) |

Supermodel's Options go into its own settings file (`Config/Supermodel.ini`), under the game's ROM set name: they work for
zips named like the set (`scud.zip`, `daytona2.zip`), starting from the very first launch (pocket-ui sets up Supermodel's
folder before it starts).

On 3DS, **Top only** hides the bottom screen; games that need touch controls require one of the two-screen layouts.

**Performance** controls how hard your handheld pushes while playing, taking effect right away:

- **Max:** runs the big CPU cores and GPU at top clock speeds for the smoothest frame rates, warmer device and shorter battery
  life.
- **Auto** *(called Balanced before October 2026)*: follows ROCKNIX's system profile for that console. Where ROCKNIX
  already sets PS2, GameCube or 3DS to "performance", Auto runs at full speed too, so Auto and Max feel identical.
- **Battery:** caps top speeds lower, which is fine for lighter titles, though demanding 3D games will slow down.

**Game rumble** *(PlayStation 2, GameCube and Wii)* switches rumble for every game, at once: Off stops the shaking in
this game and all others, whatever a game's own Rumble choice says. It is the same switch as Settings → Controls →
**Game rumble**. Azahar (3DS) and Xbox games rumble on their own, and the PSP has no rumble, so the row isn't there.

If you haven't set a per-game choice here, the game follows **Games: performance** (Settings → System → Advanced → Performance &
fan, or Quick settings' **Performance** row; see [Quick settings](quick-settings.md#quick-settings)): Battery stays
Battery, while Auto and Max both run at Max since these heavy systems need full power. Changing Performance in Quick
settings updates immediately unless the game has its own override here (Quick settings notes "this game: Auto"). When
you exit the game, clocks return to normal.

Changes take effect as soon as you return to the game (Continue, B or HOME). The footer tells you whether a restart is
needed:

- **"Applies as soon as you go back to the game."** Takes effect live without interrupting play. That covers every PS2
  option, Performance on GameCube/Wii/3DS, plus Resolution, Show FPS and Auto/Stretch on GameCube and Wii (Dolphin
  flashes a brief message, and GameCube games or Wii games using a GameCube pad see a momentary button tap just like
  Save/Load).
- **"Applies when you go back to the game: it restarts where you are."** pocket-ui shows "Applying…", saves your spot,
  restarts the emulator and drops you right back where you were. Used for Renderer, Widescreen, Frame skip and 16:9/4:3
  on GameCube/Wii, every non-Performance option on 3DS, and any PS2 option you previously overrode inside ARMSX2's own
  menu. On Wii with ROCKNIX's "custom" Wii controller profile, every option restarts cleanly so pocket-ui never injects
  a button press.

If saving fails before a restart, pocket-ui keeps your session alive and tells you: "Couldn't save the game, so the new
options apply at its next start." Changes made right after **Save** or **Load** that need a restart also wait for the
next launch.

**Advanced…** *(PlayStation 2 only)* opens ARMSX2's full native menu over the game. Press B or pick "Resume Game" to
return, or exit there to return cleanly to the shelf. Dolphin (GameCube/Wii) and Azahar (3DS) don't expose an in-game
menu on this device.

**More…** *(GameCube and Wii)* opens a second page of ROCKNIX's Dolphin tweaks for this game (press B to go back; all
changes apply via quick save-and-restart):

| Row | Choices | What it does |
|---|---|---|
| Button layout (GameCube) | A right, A bottom, Custom | A right (default) matches the Pocket's printed right button; A bottom moves GameCube A to the bottom button. Custom appears if you created a Dolphin profile |
| Shoulders (GameCube) | Triggers, Bumpers | Triggers maps L/R to L2/R2 and Z to R1; Bumpers maps L/R to L1/R1 and Z to R2 |
| Controller (Wii) | Sideways, Upright, Nunchuk, Classic, Custom | Sets Wii Remote orientation or Classic Controller mode |
| Rumble | On, Off | Toggles controller vibration |
| Shaders | Skip until ready, Pause to compile, Hybrid ubershaders, Ubershaders only | Controls shader stutter. Skip until ready (default) avoids stutters with occasional brief pop-in; Pause to compile stutters on new effects; Ubershaders prevent stutter but are heavy on handheld GPUs |
| Shaders at start | On, Off | Pre-compiles known shaders on launch: slightly longer load, smoother gameplay |
| VSync | Off, On | Eliminates screen tearing at the cost of a little input lag (tested with Off) |
| CPU clock | 100%, 125%, 150%, 200%, 75% | Overclocking fixes in-game slowdown at higher CPU cost; underclocking can help heavy titles but may cause glitches |
| Sync GPU thread | Off, On | Fixes crashes or graphical bugs in a handful of games at a speed cost |
| EFB reads by CPU, EFB copies, XFB copies, Texture cache | Accurate, Fast | Speed vs accuracy trade-off. Fast runs quicker but can break maps, aiming, videos or textures in some games |

GameCube games default to A on the right button (preserving any layout you already set in ROCKNIX). Wii games using a
GameCube controller always use ROCKNIX's "A bottom" layout per ROCKNIX's Wii launch script.
