# What each platform has

One table of what a player can use on ROCKNIX / Linux handhelds versus Android (0.11.0), taken directly from the code (`device::ANDROID_HIDES`, `option_table::ANDROID_PLAYER_SETTINGS`, `option_table::ANDROID_VALUES`, and `pause_options`). Every remaining difference is guarded by `android_linux_parity_ledger_accounts_for_every_hidden_item_and_excluded_value` so no new Linux feature can be silently dropped on Android.

## Main shelves, system and hardware

| Feature | ROCKNIX / Linux handhelds | Android | Why they differ |
|---|---|---|---|
| Shelf, Cabinet, Easy, Split | yes | yes | Same shared painters (`ScaledFrame`, `Paint::Native`) |
| Companion (Look › Cozy extras) | Off, Cat, Jack Russell, Maltese | Off, Cat, Jack Russell, Maltese | Both use the same choice for Firefly shelves, Desk charge mode, the lower desk and the year in review. Off hides only the pet; Decorations hides it with the other decorations without resetting the choice. |
| Game card | Y for status and rating, START for Game options | Same for emulated games | Runs on comes first. Android apps launch directly. PortMaster ports open performance settings. ROM patch appears for supported games with patches. |
| Artwork & match in Details | Look up artwork again where available, Wrong game? Choose another | Also Choose cover… and Reset to automatic for a custom cover | Android has a local picture picker. Linux users can set covers in the web companion. |
| Insert animations, Continue, Case stickers, Memory card, Game connections, Achievements (including per-game trophy browser & offline cache) | yes | yes | Shared across both editions |
| Unified 11 themes across Barlow and Retro (including `Pea`, `OLED Black` and `Firefly`) | yes | yes | Shared `palette::Colours` list across Barlow, Retro, Linux and Android |
| Organize multi-disc games (`.m3u` generator under Settings › Help & tools) | yes | yes (direct writable folders; read-only SAF folders explain All files access) | Non-destructive `.m3u` creation works on all writable local folders; read-only Android SAF mirrors cannot be written directly without All files access. Only whole sets with all their tracks are grouped, an existing file is never replaced, and the first disc's saves are copied to the playlist's name. A set with saves on a later disc, a missing disc or track, or other games in its folder is left as it is, with the reason shown |
| TV plays the game (`tv_plays_game`) | yes | no | Cabinet TV live demo runs a second Linux pocket-core process; Android's player is a separate Activity |
| Kids mode (`kids`) | yes | no | Android's player has no exit lock |
| Game check | yes | yes (no "hide a twin" fix) | Android scans user folders directly |
| On start (`on_start`, `last_game`) | yes | no | Linux boot-into-last-game autostart only |
| Second SD card and Cartridge mode (`cartridge`) | yes | no | Android has single app storage and OS power management |
| Storage (`storage`) | yes (card sizes, clean-ups, Hidden games under Settings › System › Storage) | no (Hidden games sits directly under Settings › Games › Hidden games) | Android owns app storage and clean-ups; exposing Hidden games in Games avoids burying it behind Storage |
| Lower screen (`lower_screen`) | yes (RG DS Plus: Game info, Achievements, Off) | yes (when a second display is connected: Game info, Achievements, Off) | Linux uses the RG DS Plus second-panel driver (`lower_screen`); Android uses its own secondary display presentation, sharing the same console desk, lower achievements panel with automatic console-desk fallback, and dual-screen split for DS cores and GBA DS (`gba_ds`) |
| Radios, sleep, battery, time, night light, screen colour (`radios`, `sleep`, `battery`, `time`, `night_light`, `screen_colour`) | yes | no | Owned by Android system settings |
| Performance & fan (`perf_fan`, `performance`, `fan`) | yes | no | Android owns the CPU governor and cooling |
| LEDs, UI haptics, button test, Controller setup (`leds`, `haptics`, `test_buttons`, `controllers`) | yes (including external controller Pause menu choices such as `Select + Start`, `L2`, `R2`, `L3`, `R3` for pads without a Home button) | no (game rumble stays on via Android motor/pad; physical BACK and controller HOME keys open Quick settings and Pause) | Linux sysfs and `/dev/input` hardware controls; Android owns system haptics and `InputDevice` roster |
| Settings › Connections & Linux services: Wi-Fi, Bluetooth, Web companion (including live upload progress), Remote access (SSH), Tailscale, Syncthing, PC streaming, tools, gamelists, card backup (`sync`, `tailscale`, `web`, `pc_streaming`, `tools`, `gamelist`, `backup`) | yes (under Settings › Connections & System) | no (empty Connections tab is hidden) | Owned by Android system settings and apps; Android uses Settings › System › Save backup |
| Pocket Sync (Settings › System › Pocket Sync) | yes | yes | Shared across both editions directly under Settings › System |
| Import saves from separate card folders (`import_saves`) | yes | no | Linux SD-card `saves/<system>/` importer; Android uses Settings › System › Save backup |
| Android-only pages (Home app, All apps, Ports & apps, Save backup, Run in background, Settings › System › Android extras) | no | yes | Android app integration |

## In-game pause menu & Picture options

| Feature | ROCKNIX / Linux handhelds | Android player | Why they differ |
|---|---|---|---|
| Pause menu & live Picture preview | yes | yes (handheld list menu, native 2:1 on 720×720 / 640×480) | Same `pause_page` painter and `preview::Live` |
| Screen scaling (`scaling`) | Integer, Integer smaller, Aspect, Fullscreen | Integer, Aspect, Fullscreen | Player has one Integer mode (`integer-smaller` reads as `native`) |
| Looks (`look`, `lcd_colour`, `sharpness`, `effect`) | Clean, Smooth, Soft, Bloom, LCD grid (+ GBA LCD colours), SimpleTex (+ GBA LCD colours), Scanlines, Old TV, Trinitron, Custom | Clean, Smooth, Soft, Bloom, LCD grid (+ GBA LCD colours), SimpleTex (+ GBA LCD colours), Scanlines, Old TV, Trinitron | Player offers preset Looks only (no separate Custom Sharpness/Effect rows; saved Custom (`custom`) reads as its preset Look) |
| Screen frames (`frame`, `frame_colour`, `frame_tv`, `frame_brick`, `frame_pocket`, `frame_clamshell`, `frame_gb`) | All built-in frames including Console, Game Boy model, and Ambient | All built-in frames including Console and Game Boy model | Ambient live border glow is Linux pocket-core's shader only (`ambient` reads as `none`) |
| Screen orientation / TATE (`orientation`) | yes | no | Android player does not rotate picture + D-pad for TATE |
| Play on (`play_on`: Top screen / Lower screen) | no | yes (dual-screen Android handhelds, single-screen systems) | Launches single-screen games directly on the lower display via `setLaunchDisplayId`. The built-in player keeps the upper display dark until it ends; for external emulator apps it is a start preference only (the app may move its window, and the shelf stays usable). Hidden on single-screen Android, Linux, and dual-screen split systems (`nds`, `3ds`, `gba_ds`) |
| 3D Resolution, SNES Mode 7 HD, Dreamcast Widescreen (`resolution`, `mode7`, `dc_widescreen`) | Game options + pause menu | Pause menu › Options › Picture (includes DS 2x to 4x on DSperate, SwanStation 1x to 4x on PlayStation alongside PCSX ReARMed 1x to 2x, 3DS 1x to 4x on Azahar, GameCube / Wii 1x to 4x on Dolphin, and `RETRO_HW_CONTEXT_VULKAN` on API 26+) | Kept in the player's own Picture page by handheld GPU class (`render_scale`, [ANDROID-VULKAN.md](ANDROID-VULKAN.md)) |
| Built-in PlayStation, PICO-8 and DOS cores | PCSX ReARMed, FAKE-08, DOSBox Pure | PCSX ReARMed (default) + SwanStation (optional, GLES3/Vulkan, separate `.cores/swanstation` states), FAKE-08, DOSBox Pure | Selectable under Settings › Playing › Emulators › PlayStation › Runs on; PICO-8 and DOS run directly in the built-in player. FAKE-08 has no save states on either (Continue, Options, Quit). Android reads PICO-8 carts as `.p8` and `.p8.png` only, so a plain picture such as `cover.png` is never a cart there; ROCKNIX's own system list also takes any `.png` in `pico-8` |
| Optional 3DS and GameCube / Wii built-in cores (`azahar`, `dolphin`) | Standalone Azahar and Dolphin | Optional channel download cores (`own:azahar`, `own:dolphin`) beside standalone Azahar and Dolphin apps; 3DS supports dual-screen split (5:3 top, 4:3 cropped bottom with touch remap) | Keeps the base APK slim while letting players choose either the built-in Vulkan/GLES 3.2 player or the standalone app under Runs on |
| Speed, rumble, Earlier states (`ff_speed`, `rewind`, `timeline`, `rumble`) | Game options + pause menu | Pause menu › Options | Kept in the player's own Options pages (not duplicated on Game options) |
| Over the game (`over_game`) | Off, FPS, FPS + sensors, Pixel Path | Off, FPS (in player Options) | Sensors and Pixel Path diagnostic strip are Linux pocket-core only (`pixel_path`, `pixel_path_live`) |
| Nintendo DS microphone | Hold L3 or remap Blow into mic | Hold L3 or remap Blow into mic | DSperate and melonDS DS simulate the sound without microphone access |
| HOME shortcuts (`hk_save`, `hk_load`, `hk_slot`, `hk_ff`, `hk_rewind`, `hk_shot`, `hk_over`, `hk_zoom`) | Configurable per game | No Shortcuts page (BACK opens Quick settings on Home and Pause in games; physical BACK + R2 toggles fast-forward and holding physical BACK + L2 rewinds; on controllers that send HOME, HOME + R2 toggles fast-forward and holding HOME + L2 rewinds) | Android owns the system Home key; physical BACK and controller HOME keys (on controllers that send HOME) drive in-game speed chords |
| Run-ahead (`run_ahead`) | yes (light cores) | no | Android player loop does not run ahead |
| Manual & notes (`game_table`) | yes (pause menu and `/table`) | no | In-game manual, guides and notes reader is Linux pocket-core only |
| Zoom & Save & quit (`zoom_pause`, `remember_quit`, `quit_without_saving`, `moment_in_play`) | Toggleable Zoom, quit choices, in-play photo overlay | Zoom always in Options, single Save & quit, no in-play photo overlay | Android player keeps a simpler single Save & quit flow; in-play photo overlay is pocket-core GL only |

## Add-on and disk systems

| System | ROCKNIX / Linux handhelds | Android built-in player | Notes |
|---|---|---|---|
| Sega 32X (`sega32x`) | RetroArch with ROCKNIX's core; PicoDrive in pocket-core on TrimUI Brick/Smart Pro | PicoDrive (`picodrive`), 4:3 default aspect | Folders `sega32x`, `32x`. Reads `.32x`, `.bin`, `.md`, `.zip`, `.7z`; 6-button Mega Drive / 32X layout on pad and touch |
| PC Engine CD / TurboGrafx-CD (`pcenginecd`) | RetroArch with ROCKNIX's core; Beetle PCE Fast in pocket-core on TrimUI Brick/Smart Pro | Beetle PCE Fast (`mednafen_pce_fast`) | Folders `pcenginecd`, `pcecd`, `tg16cd`, `tgcd`. Reads `.chd`, `.cue`, `.ccd`, `.m3u` with the Pause menu disc switcher; needs `syscard3.pce` in `ROMs/bios` |
| Famicom Disk System (`fds`) | Nestopia in pocket-core; FCEUmm on TrimUI Brick/Smart Pro | Nestopia (`nestopia`) | Reads `.fds`, `.zip`, `.7z`; L1 (touch Side) flips the disk, R1 (touch Disk) ejects it; needs `disksys.rom` in `ROMs/bios` |
