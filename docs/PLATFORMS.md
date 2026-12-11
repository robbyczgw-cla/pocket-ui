# What each platform has

One table of what a player can use on ROCKNIX / Linux handhelds versus Android (0.10.0), taken directly from the code (`device::ANDROID_HIDES`, `option_table::ANDROID_PLAYER_SETTINGS`, `option_table::ANDROID_VALUES`, and `pause_options`). Every remaining difference is guarded by `android_linux_parity_ledger_accounts_for_every_hidden_item_and_excluded_value` so no new Linux feature can be silently dropped on Android.

## Main shelves, system and hardware

| Feature | ROCKNIX / Linux handhelds | Android | Why they differ |
|---|---|---|---|
| Shelf, Cabinet, Easy, Split | yes | yes | Same shared painters (`ScaledFrame`, `Paint::Native`) |
| Insert animations, Continue, Case stickers, Memory card, Game connections, Achievements | yes | yes | Shared across both editions |
| TV plays the game (`tv_plays_game`) | yes | no | Cabinet TV live demo runs a second Linux pocket-core process; Android's player is a separate Activity |
| Kids mode (`kids`) | yes | no | Android's player has no exit lock |
| Game check | yes | yes (no "hide a twin" fix) | Android scans user folders directly |
| On start (`on_start`, `last_game`) | yes | no | Linux boot-into-last-game autostart only |
| Second SD card and Cartridge mode (`cartridge`) | yes | no | Android has single app storage and OS power management |
| Storage | yes (card sizes, clean-ups, Hidden games) | yes (opens Hidden games directly) | Android owns app storage and clean-ups |
| Lower screen (`lower_screen`) | yes (RG DS Plus) | yes (when a second display is connected) | Linux uses the RG DS Plus second-panel driver (`lower_screen`); Android uses its own secondary display presentation, including dual-screen split for DS cores and GBA DS (`gba_ds`) |
| Radios, sleep, battery, time, night light, screen colour (`radios`, `sleep`, `battery`, `time`, `night_light`, `screen_colour`) | yes | no | Owned by Android system settings |
| Performance & fan (`perf_fan`, `performance`, `fan`) | yes | no | Android owns the CPU governor and cooling |
| LEDs, UI haptics, button test (`leds`, `haptics`, `test_buttons`, `controllers`) | yes | no (game rumble stays on via Android motor/pad) | Linux sysfs and `/dev/input` hardware controls; Android owns system haptics and `InputDevice` roster |
| Settings › Connections & Linux services: Wi-Fi, Bluetooth, Web companion, Remote access (SSH), Tailscale, Syncthing, PC streaming, tools, gamelists, card backup (`sync`, `tailscale`, `web`, `pc_streaming`, `tools`, `gamelist`, `backup`) | yes (under Settings › Connections & System) | no (empty Connections tab is hidden) | Owned by Android system settings and apps; Android uses Settings › System › Save backup |
| Pocket Sync (Settings › System › Pocket Sync) | yes | yes | Shared across both editions directly under Settings › System |
| Import saves from separate card folders (`import_saves`) | yes | no | Linux SD-card `saves/<system>/` importer; Android uses Settings › System › Save backup |
| Android-only pages (Home app, All apps, Ports & apps, Save backup, Run in background, Settings › System › Android extras) | no | yes | Android app integration |

## In-game pause menu & Picture options

| Feature | ROCKNIX / Linux handhelds | Android player | Why they differ |
|---|---|---|---|
| Pause menu & live Picture preview | yes | yes (handheld list menu, native 2:1 on 720×720 / 640×480) | Same `pause_page` painter and `preview::Live` |
| Screen scaling (`scaling`) | Integer, Integer smaller, Aspect, Fullscreen | Integer, Aspect, Fullscreen | Player has one Integer mode (`integer-smaller` reads as `native`) |
| Looks (`look`, `lcd_colour`, `sharpness`, `effect`) | Clean, Smooth, Soft, Bloom, LCD grid (+ GBA LCD colours), SimpleTex (+ GBA LCD colours), Scanlines, Old TV, Trinitron, Custom | Clean, Smooth, Soft, Bloom, LCD grid (+ GBA LCD colours), SimpleTex (+ GBA LCD colours), Scanlines, Old TV, Trinitron | Player offers preset Looks only (no separate Custom Sharpness/Effect rows; saved Custom reads as its preset Look) |
| Screen frames (`frame`, `frame_colour`, `frame_tv`, `frame_brick`, `frame_pocket`, `frame_clamshell`, `frame_gb`) | All built-in frames including Console, Game Boy model, and Ambient | All built-in frames including Console and Game Boy model | Ambient live border glow is Linux pocket-core's shader only (`ambient` reads as `none`) |
| Screen orientation / TATE (`orientation`) | yes | no | Android player does not rotate picture + D-pad for TATE |
| 3D Resolution, SNES Mode 7 HD, Dreamcast Widescreen (`resolution`, `mode7`, `dc_widescreen`) | This game + pause menu | Pause menu › Options › Picture | Kept in the player's own Picture page by handheld GPU class |
| Speed, rumble, Earlier states (`ff_speed`, `rewind`, `timeline`, `rumble`) | This game + pause menu | Pause menu › Options | Kept in the player's own Options pages (not duplicated on This game) |
| Over the game (`over_game`) | Off, FPS, FPS + sensors, Pixel Path | Off, FPS (in player Options) | Sensors and Pixel Path diagnostic strip are Linux pocket-core only (`pixel_path`, `pixel_path_live`) |
| HOME shortcuts (`hk_save`, `hk_load`, `hk_slot`, `hk_ff`, `hk_rewind`, `hk_shot`, `hk_over`, `hk_zoom`) | Configurable per game | No Shortcuts page (BACK opens Quick settings on Home and Pause in games; physical BACK + R2 toggles fast-forward and holding physical BACK + L2 rewinds; on controllers that send HOME, HOME + R2 toggles fast-forward and holding HOME + L2 rewinds) | Android owns the system Home key; physical BACK and controller HOME keys (on controllers that send HOME) drive in-game speed chords |
| Run-ahead (`run_ahead`) | yes (light cores) | no | Android player loop does not run ahead |
| Manual & notes (`game_table`) | yes (pause menu and `/table`) | no | In-game manual, guides and notes reader is Linux pocket-core only |
| Zoom & Save & quit (`zoom_pause`, `remember_quit`, `quit_without_saving`, `moment_in_play`) | Toggleable Zoom, quit choices, in-play photo overlay | Zoom always in Options, single Save & quit, no in-play photo overlay | Android player keeps a simpler single Save & quit flow; in-play photo overlay is pocket-core GL only |
