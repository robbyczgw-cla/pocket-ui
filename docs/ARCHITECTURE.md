# pocket-ui architecture

TrimUI PortMaster reuses the Ports shelf/store and guest pause path. Optional bootstrap assets use
`update::payload`; card helpers own the persistent runtime, temporary chroot, controller environment and
native `pocket-fb` display handoff. Runtime extraction and worker bulk copies use the Brick write budget
(2 MiB/s, 256 KiB blocks, per-block fsync, idle I/O); the Python archive policy mirrors it. Extractors
report durable bytes to the installer worker so the UI keeps rendering preparation progress. See [TRIMUI-PORTMASTER.md](TRIMUI-PORTMASTER.md) for the boundary and paths.

Target: Retroid Pocket Mini V2 (SM8250 / Snapdragon 865, Adreno 650) on ROCKNIX `20261001`.

This document describes how pocket-ui is put together today. The reasoning that led here is kept at the end
(section "Background"). For building and running it, see [DEVELOPING.md](DEVELOPING.md).

## Principle: replace one service, keep everything else

pocket-ui does not replace ROCKNIX. It replaces the program that ROCKNIX's `essway` unit starts
(EmulationStation) and leaves everything underneath alone.

```
kernel ─► systemd ─► sway.service ─► essway.service ─► run-pocket-ui.sh ─► pocket-ui
                                         (drop-in)                              │
                                                                                ├─► pocket-core ─► a libretro core
                                                                                └─► runemu.sh ─► RetroArch / standalone emulators
```

- pocket-ui is one Wayland client inside sway's kiosk session. It writes no compositor, input driver or
  emulator code of its own.
- The unit keeps its name `essway`, because ROCKNIX's `runemu.sh` ties game processes to it
  (`StopPropagatedFrom=essway.service`). A drop-in file
  (`deploy/essway-pocket-ui.conf`, installed by `scripts/autostart.sh`) changes only what it starts.
  Remove that one file and ROCKNIX is as before.
- The launcher `deploy/run-pocket-ui.sh` is the unit's process. It restarts pocket-ui after a crash, goes back to an
  older version or to safe mode when that doesn't help, and cleans up what a dead pocket-ui left behind (brightness,
  CPU and fan profiles, a game's processes). While pocket-ui runs it also watches Smooth fan's heartbeat and gives the
  fan back to the kernel if it stops ([FAN-CURVE.md](FAN-CURVE.md#safety)). EmulationStation stays installed as the emergency exit: it comes only
  when the player asks for it, or when pocket-ui cannot start at all ([Rescue path](#rescue-path)). A development
  session can also start the launcher by hand (`scripts/dev.sh`).
- The launcher stands in for ROCKNIX's `start_es.sh`, so it also does what `start_es.sh` and `es_settings` do before
  the UI starts (sound driver, language, time zone files, the quirk variables for systemd, the kill chord's target, and
  on ROCKNIX main the pre-rotation and the reset of a screen scaling a killed game left), each only where the running
  system has it ([UPDATES.md](UPDATES.md#rocknixs-ui-start)).
- The system is read-only (a squashfs). Everything pocket-ui writes is under `/storage`.
- Before sway, from systemd's start, the boot screen `pocket-splash` (its own unit, `deploy/pocket-splash.service`,
  next to the drop-in in `/storage/.config/system.d`) draws on the frame buffer and fades out when sway's unit starts;
  pocket-ui's first picture is the shelf at full brightness. It never holds the boot up and never
  becomes DRM master ([BOOT-SPLASH.md](BOOT-SPLASH.md)).

Update jobs and the quiet notice schedule have typed, process-local phases (`Updates`, `UpdateHintUi`). The update
worker reports observations around the existing installer effects (`src/update/runtime.rs`); a separate read-only
worker classifies existing recovery/known-good markers (`src/update/observation.rs`). `src/app_update_status.rs`
adds these cached fields to the UI's one tmpfs status projection. Observation never chooses recovery or changes
cancellation checks, durable markers, flushes, or rename ordering
([UPDATES.md](UPDATES.md#observing-a-job-without-changing-it), status schema).

## The processes

| Process | Role |
|---|---|
| `pocket-ui` (`src/main.rs`) | The shelf, Settings, first-start setup, the pause menu and quick settings. Reads the gamepad (evdev) and touch screen, draws with software rendering into a Wayland surface |
| `pocket-core` (`src/bin/pocket_core.rs`) | Runs one game: loads a libretro core, draws frames with OpenGL ES, plays sound through PipeWire, reads the pad. See [HOST.md](HOST.md) |
| `runemu.sh` (ROCKNIX) | Starts RetroArch or a standalone emulator for systems pocket-core does not host |
| Standalone emulators | ARMSX2 (PlayStation 2), Dolphin (GameCube and Wii), Azahar (3DS) and others, driven through `src/standalone.rs` and `src/emu_settings.rs` ([BIG-EMULATORS.md](BIG-EMULATORS.md)) |

pocket-ui starts a game in its own process group, so pause, quit and cleanup reach everything the game starts.
While a game runs, pocket-ui stays in the background, ignores the touch screen (the game gets it) and only
reacts to the buttons that open the pause menu. pocket-core and pocket-ui talk through small files and FIFOs in
`/tmp`:

- `/tmp/pocket-ui.in` takes button names for tests (`scripts/dev.sh send`).
- `/tmp/pocket-core.cmd` takes commands for the running game: `pause`, `resume`, `save`, `load`, `slot`, `opt`,
  `ctl`, `osd`, `note`, `autosave`, `shot`, `quit` and more (header of `src/bin/pocket_core.rs`). pocket-core answers on a
  pipe of its own (`POCKET_HANDOFF_FD`): `paused` once it has taken `pause`, `saved` once a hand-over's exit save is
  on the card (`src/fast_switch.rs`).
- `/tmp/pocket-core.error` carries the reason a game could not start, which pocket-ui shows as a card.
- `/tmp/pocket-core-shot.bin` is the paused game's picture behind the pause menu (`shot <seq>`,
  [The pause menu](#the-pause-menu)).
- `/tmp/pocket-core-preview.bin` is the picture for the Picture page's live preview (`preview <w> <h> [<seq>]`,
  [FRAMES.md](FRAMES.md#live-preview-in-the-pause-menu)).
- `/tmp/pocket-core.achievements.json` is the running game's achievements for the pause menu's list
  ([HOST.md](HOST.md#retroachievements-srcachievements)).
- `/tmp/pocket-core.pixelpath.json` is pocket-core's answer to `pixelpath <seq>`, only while the pause menu's Pixel
  Path page is open ([CURATOR.md](CURATOR.md#pixel-path-as-built-featpixel-path-2026-10-23)).
- `/tmp/pocket-core.disc` is what the core's disk control says about a multi-disc game (the disc in the drive, how
  many, the game's path), for the pause menu's Disc row; written after the load, at `pause` when it changed and after
  `disc <n>` (`src/disc.rs`, [HOST.md](HOST.md#how-it-works)).
- `/tmp/pocket-core.save-trouble` says that the game's saves don't reach the card (`full` or `unwritable`, or `unreadable`: its battery save couldn't be read, nothing is written over it): written when
  a write of the battery save or the cartridge clock fails, removed once one gets through and at the start. pocket-ui
  reads it when the pause menu opens (a line, and a question before Quit) and after the game (a notice on the shelf)
  (`src/save_trouble.rs`, `src/app_save_trouble.rs`, [HOST.md](HOST.md#when-a-save-cant-be-written)).

The Linux core's FIFO grammar is decoded by `core_command::Command`; its command words remain
compatible across UI/core versions. `core_status::Snapshot` derives the current play state from the
existing flags and writes `/tmp/pocket-core.status` using the shared v1 `ui_status::Writer`, on
change, by atomic rename on tmpfs without `fsync`. This optional observation carries machine codes,
never game names or paths; the existing save/handoff protocol remains authoritative
(core status fields).

## Start

pocket-ui's first frame should come as fast after a power-on as after a restart. At power-on the page cache is
empty: every file pocket-ui reads (its own program included) comes from the SD card, and reads that run at the same
time wait for each other. So only what the first frame shows is read before it; everything else waits for
`App::after_first_frame` (src/main.rs).

`startup::StartWork` says when that is. The first picture that was really shown (the compositor took it) has the screen to
itself for two frames (`PICTURE_FIRST`, 34 ms at least); then a turn of the event loop runs `after_first_frame`, reads the
moments' marks (`frozen_refresh`) and only then counts the start as settled: the update is confirmed
(`update::watch_health`), the launcher's black screen guard is told (`rescue::note_first_frame`), BaseOS hears it. Without a
picture 2 s after the start (a game On start began at once, a slow compositor) the work runs anyway, and nothing is
confirmed until a picture comes. The looks make cases ahead (`box_warm_tick`, `insert_warm_tick`, `infos_warm_tick`,
`lived_warm_tick`, `cabinet_warm_tick`) only once the start has settled, their pause counted from the first picture or the
last button, whichever is later (`rest_from`). On Android a view that leaves before its picture was followed up starts both
waits over when it is back; the work itself never runs twice.

The steps and their times are logged as `first frame after … (logs …, event loop …, library …, drawn … ms)`
(`src/startup.rs`; how to measure them cold: [LATENCY.md](LATENCY.md#cold-start)).

| Before the first frame | Why |
|---|---|
| The pads and the touch screen: opened first thing in `main`, on a thread (`start_input`); the nodes they look at and don't keep are closed on another (`pad::close_later`: a close takes the kernel 7-45 ms); their events wait in `pad::Early` until the event loop is there. The touch screen is supervised like the pads (`touch::supervise_with`, `touch::linux::supervise`): looked for until it is there (waits of 0.25 s doubling to 30 s, woken by /dev/input changing, a look skipped while the nodes are the same), opened again after a read error with a new parser; one `touch:` log line per change). `MtParser` lets go of a finger whose lift never came (a new tracking id in its slot is a new touch; one silent for `GHOST_AFTER` = 3 s while the screen reports other fingers is dropped), so a lost lift cannot hold every later finger | a press reaches a device's queue only once the device is open: a press as soon as the shelf is there must count ([LATENCY.md](LATENCY.md#first-press-after-a-start)) |
| The event loop (winit: libwayland-client, the connection to sway, libxkbcommon), the window | the frame goes there |
| `settings.json`, the display look and the night light's level by the clock (`Sys::new`: gamma ramps), sounds and haptics switches | look, appearance, screen frames, On start, hidden systems, the first input's sound |
| The type (`Text::new`, a thread) | |
| The game list: `<data>/library-cache.json` (`src/library_cache.rs`, a thread); without a usable cache es_systems.cfg and every ROM folder (`library::load`) | the shelf |
| `recents.json`, `favorites.json`, `library.json`, Curator's switches | Continue, the Favorites row, pinned stickers, the Lens and History rows |
| The RetroAchievements account and tallies (`startup::Later`, a thread; the first frame does not wait) | the badge on the selected case |
| legacy `fallback.json` (retired on load), the fan profile, sleep's settings | a game On start continues at once needs them |
| The font of the home-made labels (`tape_label::prewarm`, a thread; started once it is settled that the Cabinet comes and no game) | the spines of games without box art; let go after the first picture if none needed it, and over before a game, a program or the sleep starts and when the view goes |

| After the first frame | How |
|---|---|
| The ROM folders read again when the list came from the cache | `app_library.rs`: a thread; a different list is swapped in like after Add games when nothing holds a game by its place (no game, game card, console page, menu, search, Curator; the other Settings pages count from the list as they open, so a game shown again in Storage is in Games and From EmulationStation at once), the selection kept on the same game or system; the cache is written only then. An equal list changes nothing. When the start began a game, after it |
| The cache written when the list was read from the folders | a thread (`fsutil::write_atomic`) |
| The state of Settings → Sync, Tailscale, RomM, Web companion, Bluetooth | `startup::Later`: each read on a thread; painting and loop turns leave out what is not there and follow its notice (`UserEvent::LaterReady`); a page opened or a game started earlier (On start uses Sync) reads it at once |
| GameCube and Dolphin defaults in system.cfg | a thread; `launch` runs them first if they haven't run (`emu_settings::apply_start_defaults_once`) |
| `pactl` (the volume), the stick lights, the function keys (`input_sense`), the Wi-Fi watchdog (`nmcli`), Samba's shares, remote access, Store tools, the wait for Wi-Fi | `startup::after_first_frame`: each a thread |
| The quick settings' levels and radios (backlight, `pactl`, rfkill, `systemctl is-active bluetooth`) | their worker, 1.5 s after the start (`Sys::tick`, `WARM_AFTER`), so the panel opens from memory |
| The search index, Curator's index | as before (`find_tick`, `curator_tick`) |
| The templates of the case kinds no frame has needed yet (`media::warm_one`) | one by one on the Cabinet's `cabinet-art` thread, behind every file a frame asked for, never under a game (`App::cabinet_templates_soon`) |
| The libretro core of the game in front (Home's first recent game, the one Continue starts) | `core_prewarm`: only when a shelf frame was shown, never on Android; one thread at the lowest CPU and I/O priority resolves the core as the launch does (`app_emu_choice::inputs_for`, `store::core_path`) and reads the file into the page cache in 256 KB pieces (no `dlopen`, no `mlock`); one core, never FBNeo or ScummVM; on H700 also reads the selected player executable, the existing EGL/Mesa libraries (including the versioned Gallium driver), every library these and the player load in turn (their `DT_NEEDED` lists: libstdc++, X11/xcb, zstd …) and the files EGL reads at its start (glvnd's vendor list, Mesa's drirc), the core at most 35 MiB and the whole set under one 64 MiB cap; aliases are read once, missing or oversized files skipped; stops at the next piece when a game starts or the device sleeps. `POCKETUI_NO_CORE_PREWARM=1` turns it off (the measurement without it) |

The logind inhibitor for the power key (`systemd-inhibit`) is started on a thread at once (`sleep::InhibitorSlot`);
until it is held the power key stays logind's, as when it can't be had.

**The cache** (`library_cache.rs`): the first line is its key (cache format, pocket-ui's version, es_systems.cfg's
path, SHA-256 and size), the second the list as JSON. The format number goes up whenever what a scan produces changes
(2 since 2026-10-24: doubled names told apart, versions off names, discs without their track left out), so an
update never shows an older scan's names. Another key, a file that doesn't parse or no file: the folders
are read before the first frame, as on a first boot. A game the cache lists but whose file is gone (deleted over the
share since the last start) is corrected by the scan after the first frame; starting it before that, or any game
whose file vanished, gives a notice ("… can't start: its file … is no longer there. The list of games is being read
again.") instead of an emulator failing on nothing, and the folders are read again. The scan after the first frame skips
folders whose stamps haven't changed (`library-dir-cache.json`), except one it last found without games: Android
lists a folder it doesn't allow reading as empty, and allowing it leaves the folder's time as it was. Restart pocket-ui removes that file
(`library_cache::forget_dir_scans`), so the next start looks into every folder. `POCKETUI_LIBRARY_CACHE=0`
switches the cache off.

## Launching a game

1. `src/library.rs` reads ROCKNIX's `es_systems.cfg` for the systems, their ROM folders, file types and the
   emulators and cores each system can run with, and lists the games on the card (at start from the cache of the
   last scan, [Start](#start)). `library_systems.rs` reads each damaged entry independently: literal ampersands are accepted, and an unreadable or incomplete system is skipped while the others remain. Game check names the skipped entry and its line; a quiet note after the first frame points there. When none of the list can be read (missing, unreadable, no system in it, every entry damaged) it hands the shelf, Add games and Game check the built-in list (`deploy/brick/es_systems.cfg`, standard folders under `/storage/roms`, `POCKETUI_BUILT_IN_ROMS` moves them for a test), and the note, the empty page and Game check say so; a rescan never swaps it in over games already on screen. The source file is never rewritten. A game whose file is gone doesn't start: pocket-ui says so and reads the list again.
   Names come from the file (`display_name`: tags, a trailing version such as "v1.02" or "4.5.3" and a scene release number in front
   such as "0902 - " left out (`strip_release_number`: four digits, with a leading 0 or no year 1900–2099), ", The" moved to
   the front, underscores in a name without spaces made spaces); games of one system that end up with the same name get back what tells them apart (`tell_apart`:
   their own tags, else the file type, else the folder). A file name with no capital letter is cased for the shelf
   (`title_case`, after `tell_apart`; a gamelist's name is kept as it is; the cache format is 3 for it). Only `Game::name` changes: favourites, recents, play time,
   covers, `library.json` and Curator's matching go by the path or the file name, never by this name. The shown name
   reaches the recent games by path: `Recents::follow_library` (memory only, no disk) sets each entry's name to the
   library's name for that file, at start from the cached list (`library-cache.json` carries the told-apart names), and
   again whenever a list is swapped in (rescan, Add games, upload, starter pack); an entry whose file is no longer in the
   list goes back to the plain name `Recents::load` derives from the file name. So Continue, the SELECT list and the
   switcher, and a game started from them (play log, "now playing"), use the system list's name. Play history takes it
   from Curator's index (`Describe::name`), the web companion's Stats from its library (`without_paths`). A `.cue` or
   `.gdi` whose track file is missing is left out (it can't start), and the files a sheet names are part of its game.
   The text painter (`text.rs`) paints a character the font lacks from the system's Noto Sans CJK when ROCKNIX has it
   (Japanese names; `text_fallback.rs`, memory-mapped, opened once, the names' letters drawn ahead on a thread:
   [DESIGN.md](DESIGN.md#japanese-chinese-and-korean-names)), else in Latin letters (kana, hangul; `latinise.rs`), left out (kanji, a symbol) or "…" (a name of nothing else), decided
   once when the glyph enters its cache.
2. On A, `app_launch::queue_launch` captures the game and picks the emulator (`App::route` → `app_emu_choice::resolve_runner` →
   `emu_choice::resolve`): the player's choice for the game, else for the console, from ROCKNIX's `system.cfg`
   (`<system>["<file>"].emulator/.core`, `<system>.emulator/.core`, the keys EmulationStation writes; read on a thread
   at start, so the launch only looks them up), else the default: pocket-core for a system it hosts
   (`src/hostsys.rs`, only systems marked `verified`), else es_systems.cfg's default. H700 GBA uses bundled ARM64 gpSP, while existing mGBA Continue moments
   keep mGBA (`h700_gba`); explicit choices win. The core travels with each version for OTA rollback. arqGBA is one more
   choice for GB/GBC/GBA where its core is beside the programs (`armgba`), with its moments in `.cores/armgba/`. pocket-core starts as
   `pocket-core <core> <rom> --system <name>`; zip files are fine, `.7z` games go to the next choice down.
   A confirmed failed pocket-core start may retry there once, only before its first game picture and without
   pocket-core moments (`src/fallback.rs`, `fast_switch::FRAME`). BIOS errors, archives refused with advice
   (`src/archive.rs`) and patches that do not apply (`src/softpatch.rs`) do not switch emulators. No switch is quiet
   (`src/swap_note.rs`): a saved choice the resolver passes over (`emu_choice::dropped_choice`) or a platform swap (Saturn
   without BIOS, PICO-8 without the official player, H700 GBA without gpSP, Mode 7 HD without bsnes-hd) gives a line at
   the start, pocket-core's note over the game (`POCKETUI_START_NOTE`) or a shelf notice for other emulators. Saved controls of
   YabaSanshiro or Azahar for another controller than the game gets are set aside first, so ROCKNIX writes fresh ones, with a
   shelf notice (`src/stale_controls.rs`, [STANDALONE-CONTROLS.md](STANDALONE-CONTROLS.md)). Other emulators use
   `/usr/bin/runemu.sh <rom> -P<system> --core=<core> --emulator=<emulator>`, which brings ROCKNIX's per-system
   settings (setsettings.sh: the RetroArch keys of the "Runs on" page), BIOS paths and CPU handling.
   The insertion starts at the button press. `app_launch.rs` checks files,
   waits for a draining game and sway rules, validates the resume state and prepares emulator settings on a worker.
   The UI keeps painting; the result starts exactly the captured route only after the first response frame was
   presented. Missing/empty files retain their notices, a console's first start goes straight to the game, and an early
   button skips the animation/reminder without changing the requested game. Continue from Home uses the same path.
   During a RomM or Java transfer the main frame draws progress last, above the initiating page. B stops the
   transfer before the skip handler sees it. A cancelled launch discards even a ready result from the worker.
3. When the game ends, pocket-ui comes back to the same place in the shelf and adds the play time to
   `recents.json` (written by the card writer thread, `fsutil::write_json_soon`, so the shelf's first frame doesn't
   wait for the card's fsyncs).

While pocket-core starts, the shelf fades into the picture of where the game was left (`src/launch_picture.rs`), so
the start is seen as a continuation. Only a start that goes back to its moment shows it (`launch_picture::Start`): a game
without save states (PC-98, ports), one whose moment is gone or one that starts anew shows none. A Cozy launch with old-TV switch-on skips this preview and fades the insertion
to black before pocket-core draws its line and the game (TV frames, including Continue). A handheld's start lights the console's power light and display first (`insert_rig::Display`, `Scene::power_on`, a muted tone, never white), then the screen goes dark round the lit display (`Scene::veil`, a shorter fade) and pocket-core clears the dark off the picture in 200 ms (`crt_on`, Lcd; the Brick's software picture has no overlay, so there the picture comes in at once). With Handheld switch-on (Cozy extras) pocket-ui adds `POCKET_LCD_PANEL` (`lcd_on::Panel`: dmg, color, agb, sp, psp, gamegear, lynx, ds) and pocket-core draws that display's own switch-on instead (`lcd_on::on`, a few coloured washes folded into one `crt_on::Quad::colored` (`lcd_on::fold`, one pass on the Brick's software picture), 340–600 ms): the Game Boy's olive glass going green, the SP's front light, the PSP's soft fade, the Game Gear's backlight flicker; the way back's `eject::paint_lcd_off_as` paints `lcd_on::off` the same way, and Android's player and its way back do the same. Power lights (`frame_led::Model`, `frame_led::live`, `POCKET_POWER_LIGHTS=0` when off): each handheld frame's light as the original's at the Battery low level, a save's double blink (`frame_led::save_blink_level`), and the Cabinet's handheld's light (`insert_scene::PlainDisplay::led`, `app_cabinet_tv::paint_hand_light`). The explicit
“Where was I?” reminder keeps its preview; after a break of more than two weeks a quiet card on it says when the game was played
last and shows its note, pocket-core standing still at the moment until a button (`src/where_was_i.rs`, `startup::HOLD_STILL`); a stale preview without a matching state adds no hold, and failed picture/resume loads release it. The time from A to the first frame is logged step by step
([dev/start-time.md](dev/start-time.md#start-time)). Settings → Playing → On start can start the last game right at boot
(`src/on_start.rs`). The game's message textures (`overlay.rs`) are cached by text and viewport width:
a first fullscreen resize reflows an unchanged startup note for the real panel; height changes only its anchor.
Without a GPU (the CPU copy on dArkOS, a Brick whose GL probe failed) `soft_hud.rs` blends the same four pieces (FPS, badge,
toast, level bar) into the copied picture; rasters are cached by text and width. Both paths take raster and place from
`overlay::piece_raster`/`piece_at` (and `unlock_raster`/`unlock_at` for the GL card): on panels narrower than the bar and
its margins (640 and 720 wide) the bar is halved and the card's title column narrows, and a test checks every piece at its
longest on every shipped panel.

From the start (the pause menu's Load, last stop, command `restart`): pocket-core calls `retro_reset` and nothing else; no state is written.

Continuing where you left off: pocket-core writes a compressed auto state on every exit (`<game>.pstate.auto.z`,
`src/state_file.rs`: bounded, checksummed DEFLATE; atomic write plus file/directory fsync) and loads it
at the next start (`src/moments.rs`), unless Settings → Playing → Continue where I quit is off, which makes the pause menu's one Quit leave it out
(`quit nosave`, `Core::keep_resume_point`, which moves the older moment out of Auto's name: no start takes it, Load lists it; the decision is `quit_leaves_out_resume` in `src/main.rs` over
`quit::offers_quit_without_saving`, settings.json `forget_where_quit`). RetroArch does the same through its own
setting and saves on every exit either way. PlayStation 2, GameCube, Wii and 3DS save and restore through their emulators' own slots
(`src/states.rs`, `src/standalone.rs`). Other standalone emulators start fresh. The Auto a session's first new one replaces
is kept one step back as Previous quit, and a game that looks stuck keeps its Continue instead of writing a new one
(`src/freeze_guard.rs`, [BIG-EMULATORS.md](BIG-EMULATORS.md), "Previous quit and the freeze guard").

Console boot screen (Settings → Playing, settings.json `boot_screen`, `src/boot_screen.rs`): pocket-core asks before the core loads, because every core takes its BIOS as a load-time option. A start that loads no moment (`boot_screen::starts_fresh`: no `.pstate.auto.z` or taken moment, or `frozen::SKIP_RESUME_ENV`; never the Cabinet TV's hand-over) with the player's BIOS file in the BIOS folder gets the core's options from `boot_screen::plan` over any saved value: Gambatte `gambatte_gb_bootloader` (`gb_bios.bin` or `gbc_bios.bin` by the ROM header's Color flag), mGBA `mgba_use_bios` + `mgba_skip_bios`, gpSP `gpsp_bios` + `gpsp_boot_mode` (`gba_bios.bin`), PCSX ReARMed `pcsx_rearmed_show_bios_bootlogo` (a PlayStation BIOS name), Flycast `flycast_use_real_bios`/`flycast_hle_bios` (`dc/dc_boot.bin`), Yabause/YabaSanshiro `*_force_hle_bios` off and Beetle Saturn (the Saturn names), Genesis Plus GX `genesis_plus_gx_bios` and PicoDrive for the Mega-CD (`bios_CD_E/U/J.bin` by the disc name's region), Beetle PCE `pce_fast_cdbios` (`syscard3.pce`). Files are checked by exact size; without one the start is unchanged and the HUD names the file. A start that runs it with a switch-on waits for the boot screen's first light (`boot_screen::Wait`, at most 2.5 s): the display or TV switches on with the logo, not on the BIOS's black. Android's player does the same from the handheld view's switch (`android_handheld::launch_settings` hands `boot_screen` over) with the private BIOS folder (`document_library::bios_file` copies the boot files too). A moment pocket-core doesn't load (another
core's after Runs on changed, another file's, one the core refuses) goes into a free slot with its picture
(`frozen_phone::set_aside`, shared with Android), never under a name the next Quit removes; a damaged one (checksum)
gives way to the moment before it (`Core::resume`). docs/HOST.md "When a save can't be written".

Exit saves return an explicit outcome: the fast-switch `saved` line is sent only after the required saves succeeded. On failure the normal process-exit path shows the existing notice on the shelf and cancels a pending switch. Load refuses to mutate the core when Before load could not be captured. A failed autosave cannot copy the older Auto into Earlier. In-game shortcut input is suppressed while paused, sleeping or dark, and dark-playing suppresses touch too. Standalone resume progress is bound to its launch id.

## Switching games

A in the game switcher on another game quits the running one the way Quit in the pause menu does and starts the
chosen one when the first has ended. Between two pocket-core games it doesn't wait that long (`src/fast_switch.rs`,
`src/app_fast_switch.rs`): pocket-ui sends `quit handoff`, pocket-core writes its exit save (each file through
`fsutil::write_atomic`: temp file, fsync, rename), puts the CPU, fan and rumble back, and then writes `saved` into a
pipe pocket-ui gave it at the start (`POCKET_HANDOFF_FD`). On that line pocket-ui ends the game for itself and starts
the next one, while the old process tears down its core, GL, window and sound stream next to it; pocket-ui still
reaps it and stops it with SIGTERM and SIGKILL if it hangs, as after any Quit.

What makes this safe:

- **Nothing is read before it is written.** The line comes after the exit save is on the card. A pocket-core that
  crashes or is killed earlier, mid-save included, closes the pipe without it, and pocket-ui waits for the process to
  end as it always did; a save in progress is the old file or the new one, never half of one.
- **Only cores that write nothing on their own at unload** (`fast_switch::may_hand_over`: Gambatte, mGBA, Nestopia,
  Snes9x, Genesis Plus GX but not for the Mega CD, whose backup RAM it writes at unload): their battery save is what
  pocket-core writes, already done. Every other core, RetroArch, the standalone
  emulators and a next game that isn't on pocket-core wait for the process to end, as before.
- **No shared file.** The next game must not have the same ROM, or the same name in the same folder or system
  (`fast_switch::same_saves`); a start of the same game waits for the old process (`wait_for_drained`).
- **Shared system state is handed over, not fought over.** The CPU and fan settings are put back before the line;
  PipeWire's quantum is left at the game value for the next pocket-core game instead of being restored under it;
  pocket-ui skips the `swaymsg` that would put itself in front (it is in front: the switcher) and hands
  `recents.json` and the library's play time to the card writer after the next game has started.
- `POCKETUI_FAST_SWITCH=0` turns the hand-over off.

The pause menu's **Quit** uses the same hand-over for the same cores (`App::quit_to_shelf`): the shelf comes back on
the `saved` line, while the old process tears down its core, GL, window and sound stream next to it, which on the
device takes longer than the save itself. pocket-ui is in front already (the menu), so it sends no `swaymsg`; it puts
PipeWire's quantum back itself (the old process leaves it). A game started while the old process still ends waits
for it unless the two may overlap as in the switcher (`wait_for_drained`: the same game again, RetroArch or a
standalone emulator wait). Any other core still gets `quit` and is waited for.

Both programs log the steps with the same clock: `grep switch-time /var/log/pocket-ui.log` gives
`switch-time <CLOCK_MONOTONIC ms> <program> <step>` for the switcher's A, the quit, the exit save, the hand-over, the
next process's start and its first frame, the old process's teardown (core, window and GL, sound) and end. With
`POCKETUI_TRACE` the same steps go into the latency trace to the microsecond ([LATENCY.md](LATENCY.md#phases-where-the-time-went)).

## The pause menu

HOME opens a menu that pocket-ui draws over the paused game (`QuickMenu`, `MainItem` and `main_items` in
`src/main.rs`). What it offers depends on the emulator:

| Emulator | Menu |
|---|---|
| pocket-core | Continue, Save, Load (8 slots with previews, Auto, Before load), Earlier (rolling states, `src/timeline.rs`, `app_earlier.rs`), Disc (multi-disc games), Options, Achievements (signed in), Zoom (`src/zoom.rs`, `app_zoom.rs`: the menu's own `shot` picture 2x/3x, nothing asked of the game; a main-page row only with Big text or Settings → Playing → Zoom in the pause menu, else a row of Options, or HOME + X when Options → Shortcuts → Zoom is on), Quick settings, Quit (also HOME + START when Options → Shortcuts → Quick quit is on, `app_quick_quit.rs`; in every emulator but dArkOS's own command) |
| pocket-core for ScummVM, PICO-8, TIC-80 (no save states) | Continue, Options, (Zoom, as above), Quick settings, Quit, and the console's line on where saving is |
| ARMSX2, Dolphin, Azahar | Continue, Save, Load (the emulators' own slots, driven by their hotkeys or PINE), Options (`src/emu_settings.rs`), Quick settings, Quit; no Save and Load while ARMSX2 hasn't named the game yet |
| RetroArch | Continue, Save, Load (one state, through RetroArch's network commands), Options ("Runs on"), Quick settings, Quit |
| Others | Continue, Options ("Runs on"), Quick settings, Quit, and the line "This emulator keeps its own saves" |

Save and Load are only there where they do something (`src/pause_saves.rs`): where they couldn't, the menu says in one
line where saving is, beside Continue, Options and Quit, instead of offering rows that close the menu and do nothing.
Save previews reserve two note lines above the hint pill; on shorter native outputs the preview moves up and gives
up height before the save's age or replacement warning can be covered (`tests/text_size.rs`).
Under Save's and Load's picture a slim row of eight blocks in the save medium's plastic (`save_media::paint_row`);
the full save medium is kept on the info page and box back (`src/save_media.rs`, `app_save_media.rs`); a slot's icon is the game's
cover from the picture loader's thread, so the menu reads nothing new when it opens. The info page and the box's back
show the same slots read-only (`game_card::CardSaves`, a few `stat`s when the card opens, pocket-core's games only); a cartridge there is printed with the game's cover like the shelf's (`Slots::label`: the box's back passes its cover so the slots stay plain, the info page and the menu through `Icon::Cover`).
The strip's unlimited-height layout caps its units before multiplication, keeping slots readable even in narrow
preview columns on native 1024×768 outputs.
The cartridge-label cache retains at most four source cover `Rc`s alongside the rendered so an evicted
picture loader allocation cannot be mistaken for another game's cover at the same address. Painting hashes and
copies no cover pixels to identify it.
Cartridge labels without cover art keep their game names untranslated while measuring and wrapping, including
shortened names whose subtitle has been dropped (`media::label_title`).

With Settings → Games → Curator → Pixel Path switched on, Pixel Path comes before Quick settings in pocket-core's menu and
in ARMSX2's, Dolphin's and Azahar's when their settings files could be read (`pixel_standalone`, read on a thread; not in
RetroArch's or the others'). The player's
version of this table is in [user/pause-menu.md](user/pause-menu.md); a test keeps the two in step
([dev/tests.md](dev/tests.md#documentation-checks)).

**Opening it** (`open_menu` in `src/main.rs`, `src/app_menu_open.rs`) is meant to take about a frame:

1. The game stops drawing first. pocket-core gets `pause` and answers `paused` on its hand-over pipe
   (`fast_switch::PAUSED`); pocket-ui waits for that line (at most `control::MENU_PAUSE`, 100 ms; it comes within a
   frame) before it covers the game. A pocket-core covered in the middle of a frame would wait in `eglSwapBuffers`
   for a frame callback a hidden window never gets, and read no command after that, the Quit included. Every other
   emulator but RetroArch is stopped with SIGSTOP; RetroArch pauses when it loses focus.
2. pocket-ui puts its window in front through sway's IPC socket (`SWAYSOCK`, `control.rs`; no `swaymsg` process),
   after looking up the game's window the same way.
3. The menu goes up over black. For pocket-core the picture of the game comes a moment later: pocket-core renders
   its last frame into `/tmp/pocket-core-shot.bin` (`shot <seq>`, `preview::SHOT_FILE`), a helper thread reads it,
   and it is drawn behind the menu (darkened once per picture, not in every frame). Other emulators can't do that:
   they are captured with grim before the window goes up, within the budget of B10 (`control::MENU_HELPERS`).
4. Behind a game sway keeps pocket-ui's window tiled next to it, half the screen wide (after the first Continue).
   Right after it puts itself in front pocket-ui draws only at its full size (`app_menu_open::Raise`): a frame of
   the old size held sway's resize for 200 ms in the virtual device. The full size follows the latest shelf
   frame, including smaller resizes: Wayland's provisional 800×600 startup frame must not remain the target on
   a 640×480 output. During play the temporary half-width tile does not replace it.

pocket-core applies an Options change to the running game at once (over `/tmp/pocket-core.cmd`); settings are stored
per console or per game (`src/options.rs`). The standalone emulators' options are stored per game in their own
files and applied when the game goes on, by a restart where needed. Details: [HOST.md](HOST.md),
[FRAMES.md](FRAMES.md), [BIG-EMULATORS.md](BIG-EMULATORS.md).

**Run-ahead** (`src/run_ahead.rs`) runs inside pocket-core's frame loop: every refresh it runs the real frame, saves
the state, runs one or two frames ahead with the same buttons and shows that picture, then loads the state back. It is
offered only for light 2D systems and switches itself off when a core is too slow, its states are slow or it doesn't
replay exactly ([HOST.md](HOST.md#run-ahead-srcrun_aheadrs-2026-10-23)).

**RetroAchievements** (`src/achievements/`, rcheevos in `vendor/rcheevos` with `src/rc_shim.c`) also run inside
pocket-core: the game is identified and its set loaded on a thread, so the game starts as fast as without an account;
memory is checked on real frames only (never the frames run ahead); unlocks are queued for offline play. pocket-ui owns the account
(Settings → Playing → RetroAchievements) and reads the list for the pause menu from pocket-core
([HOST.md](HOST.md#retroachievements-srcachievements)).

## Rescue path

ROCKNIX stays the system, pocket-ui is the interface, and EmulationStation is only an emergency exit. Nothing falls
back into EmulationStation by itself any more as long as pocket-ui can run (decided 2026-10-23; analysis in the
review notes "ES-REPLACEMENT-GAPS", sections 4 to 6).

**Exit codes.** pocket-ui tells the launcher what to do next; `src/rescue.rs` and the launcher's `CODE_*` lines hold
the same numbers, and a unit test compares them.

| Exit | Meaning | The launcher |
|---|---|---|
| 0 | Start again (the rescue page's Restart, the dialog's Restart pocket-ui, the command FIFO's `quit`, a closed window) | starts pocket-ui normally. Exit 0 before the first picture counts as a failed start |
| 75 | An update was installed (`update::RESTART_CODE`) | starts it again |
| 77 | The player asked for EmulationStation, after the warning (`rescue::OPEN_ES_CODE`) | cleans up, then `exec start_es.sh` (by hand: starts the essway unit) |
| 78 | The rescue page's "Use previous version" (`rescue::PREVIOUS_CODE`) | points `current` at `known-good`, else `previous`, then starts normally |
| anything else, or no picture | A failed start; 126/127 mean the program can't be run at all | the stages below |

**Stages of a failed start.**

1. A freshly installed version with `update-pending`: back to `previous` at once ([UPDATES.md](UPDATES.md)).
2. Restart, up to `POCKETUI_RESTARTS` (3) times, pauses 1, 2, 4 s; a run of `POCKETUI_CRASH_RESET_SECS` (600 s) starts
   the count afresh (not `POCKETUI_STABLE_SECS`: a pocket-ui dying every few minutes would never reach safe mode). Exit 126/127 skips the restarts.
3. The last known good version: a run with a picture that lasts `POCKETUI_STABLE_SECS` makes its release
   `known-good` (a link next to `current`). If `current` is another release, it goes back to `known-good` and
   `rolled-back` names the one that failed. `update.rs` never prunes `known-good`; `dev.sh deploy` copies a known
   good `releases/dev` to `releases/dev-good` before it overwrites it.
4. Safe mode: `pocket-ui --safe` with `POCKETUI_SAFE_REASON`, up to `POCKETUI_SAFE_RESTARTS` (2) restarts.
5. EmulationStation, with the reason in the log and in `/storage/pocket-ui/es-fallback`, which the next pocket-ui
   start shows once (`rescue::take_es_note`). Also at once when pocket-ui is missing or not executable, and when sway
   stops answering after a start without a picture. The es-only mark of `dev.sh stop` still hands over directly.

**A ROCKNIX with KWin.** ROCKNIX releases after 20261202 draw with KWin instead of sway; pocket-ui's window control
(`control.rs`, the in-game menu over a running game) needs sway, so the launcher doesn't run the stages above there.
`kwin_session` (no `POCKETUI_SWAY_BIN`, `/usr/bin/sway`; `POCKETUI_KWIN_BIN` there or a `kwin_wayland` process in
`POCKETUI_PROC`) leads to `kwin_notice`: a wait for `/run/rocknix/kwin-ready` or the Wayland socket (at most
`POCKETUI_SWAY_WAIT`), then one `pocket-ui --safe` with `POCKETUI_UNSUPPORTED=kwin`. That page
(`rescue::Unsupported`, `RescuePage::for_unsupported`) says the version isn't supported yet and that games and saves
are safe, and offers Open ROCKNIX's menu (EmulationStation: exit 77 at once, no warning dialog) and Power off. Exit 77 hands over to
EmulationStation; anything else does too, with the reason in `es-fallback`. When EmulationStation ends, the unit starts
the launcher again and the page comes back. `install.sh` and `os_compat` (`KWIN_FINDING`) refuse such a system with
the same facts.

**Black screen guard.** pocket-ui creates `POCKETUI_FRAME_FILE` (`/tmp/pocket-ui.frame`) once its first picture is on
screen (`rescue::note_first_frame`, on a thread). A run without it after `POCKETUI_FIRST_FRAME_SECS` (45 s) is ended
(SIGTERM, then SIGKILL) and counts as a failed start. Every helper the launcher calls (`swaymsg`, `systemctl`,
`pocket-core --restore-system`, `quantum`) runs under `timeout` (review finding), and the wait for sway at boot is
measured by the clock. The drop-in has no start limit; instead `RestartSteps`/`RestartMaxDelaySec` stretch the pause
before each restart of the unit from 2 s to a minute, so essway never ends up "failed" with only sway on screen.

**Safe mode** (`src/rescue.rs`, `src/app_rescue.rs`) is a separate, small event loop in the same binary, chosen in
`main` before anything else is read: the window, the built-in type, the pads, touch and the command FIFO, and nothing
else. No game list, no picture decoding (covers, frames, previews), no Curator index, achievements, sync, store, Wi-Fi
watchdog, search or cover threads, no theme fonts; only the appearance and whether the look is Easy are read from
`settings.json`. The rescue page
shows the launcher's reason, the last line of `crash.log` and the launcher's last lines, and offers Restart normally
(exit 0), Start with the standard look (only when `settings.json` chose Easy: `rescue::leave_easy` sets `theme` to Shelf,
every other key as it was, then exit 0), Use previous version (78, only when there is one), Reset pocket-ui settings (moves the data folder's contents
except `logs/`, `crash.log`, `share/`, `remote/` to `<data>.rescue-<date>`; games and saves are elsewhere), Open
ROCKNIX's menu… (77, behind the warning) and Power off.

**Charge screen** (`src/charge_screen.rs`, `src/app_charge.rs`, CHARGE-SCREEN.md) is another such small loop,
chosen in `main` right after safe mode when the bootloader started the device only for the charger
(`androidboot.mode=charger` in the device tree's bootargs, the RG556): the battery and its percentage, Wi-Fi held off
through rfkill, the screen dark after 10 s. Power held 2 s leaves `/run/pocket-ui-charge-done` and exits 0, so the
launcher starts pocket-ui again as usual; the charger unplugged switches the device off.

**EmulationStation on request.** SELECT + START held for a second, Escape on a keyboard and the command FIFO's `leave`
open a dialog (Cancel, Restart pocket-ui, Open EmulationStation) instead of leaving; Settings → Help & tools → About has "Open
EmulationStation…" with the same warning: do not use Updates there (on SM8250 a system update rewrites the ABL
bootloader Android needs) or Factory reset (it deletes pocket-ui). Before exit 77 pocket-ui sets `updates.enabled=0`
in `system.cfg`, so EmulationStation doesn't offer that update by itself.

## ROCKNIX's system.cfg

`/storage/.config/system/configs/system.cfg` is shared with ROCKNIX's scripts: `runemu.sh` writes `cooling.profile`
at the start and end of a standalone game while pocket-ui may be saving the pause menu's options. Every write from
pocket-ui goes through `src/system_cfg.rs`, which takes ROCKNIX's lock `/tmp/.system.cfg.lock` exactly as its
`wait_lock` does (create-exclusive with `noclobber` semantics, the process id inside, removed only while it is ours),
reads, changes and writes the file atomically while it holds it, waits at most 10 s, and removes a lock whose process
has ended. `system_cfg::set` is ROCKNIX's `set_setting` (all `key=` lines out, `key=value` appended, `default`
removes). A unit test runs ROCKNIX's own `set_setting` in bash against pocket-ui's writers at the same time and loses
nothing.

ROCKNIX main (after 20261001) takes the same lock with `flock` instead (`exec {fd}>>lock; flock -x`, the file stays).
`system_cfg` reads which one the running system's `wait_lock` uses from `/etc/profile.d/001-functions` once
(`LockStyle::of_device`) and takes the lock the same way; a second test runs ROCKNIX main's `set_setting` against it.
Both styles, the lock's path, `set_setting`'s steps and every other promise pocket-ui relies on in ROCKNIX are listed in
[ROCKNIX-CONTRACT.md](ROCKNIX-CONTRACT.md) and checked on an image, a source tree or a running device by
`scripts/rocknix-contract.sh`.

The Wi-Fi watchdog also keeps `wifi.key` from going empty: EmulationStation's "connect to a saved network" writes it
empty, and its next `wifictl connect` would rebuild the NetworkManager profile without a key. At pocket-ui's start the
watchdog copies the profile's key back into `system.cfg` when they differ (`wifi::key_to_restore`).

## Where the other features live

| Feature | Where | Notes |
|---|---|---|
| Search and the letter jump | `src/search.rs`, `search_page.rs`, `letters.rs`, `app_search.rs` | The index is built on a thread after the library loads; each keystroke filters it on the UI thread within a frame ([DESIGN.md](DESIGN.md#finding-a-game-srcapp_searchrs-srcsearchrs-srcsearch_pagers-srclettersrs)) |
| Library directory scanning | `src/library.rs` (`scan_entries`, `scan_files`) | Each directory is read once; files and one level of game folders share the resulting entry list. `DirEntry::file_type` reuses filesystem type information, with its standard metadata fallback; symlinks are followed explicitly. Disc-sheet validation, folder naming and hidden/litter rules stay the same. No new cache or index |
| Fitted box art, screenshots and title screens | `src/app_pictures.rs`, `picture_loader.rs`, `App::cover` | PNG/JPEG decoding and box-filter scaling run on the `pictures` worker. The worker takes the newest queued request first, retaining older requests for other consumers. Live frames redraw on arrival only for image keys requested by the last painted frame (including gallery thumbnails); the shared fitted-image cache keeps 16 entries, rather than every game and size encountered while scrolling. Snapshot mode uses the identical decoder synchronously. Case artwork uses the separate cache below |
| The big game name (Shelf, Cabinet, Split, Easy) | `src/title_block.rs`, painted by `app_cabinet.rs` (`paint_shelf_words`, `paint_cabinet_title`), `main.rs` (`paint_split`), `app_kids.rs` (`kids_shelf_name_at`, Easy), `game_info.rs` and `game_card.rs` (Details headers) | Pure layout from `Text` measurements, no new work on the UI thread beyond what the name's fit already did: a main title and a smaller subtitle at " - " / ": ", up to three lines, the type a step smaller before "…"; callers keep the room for the most lines free so what is under the name does not move; Details uses `layout_in` to measure the baselines inside its existing title band, preserving cover, year and facts ([DESIGN.md](DESIGN.md#a-games-big-name-srctitle_blockrs)) |
| The games' cases (Cabinet and Shelf looks) | `src/media.rs` (templates in `assets/media`), `cabinet.rs`, `cabinet_art.rs`, `app_cabinet.rs` | Box art is read on the `cabinet-art` thread (a cover's colours, a cover cut for a case's front), asked for the first time a case needs it; the newest cover asked for goes first, a move takes back the covers no frame wants any more, and the colours of the last move's spines go before older ones (`Reader`); frames only copy pictures made once and kept: a spine per game (the Shelf look's per game and scale), the front of the case that is out (the Shelf look's per game and size), the board and the props per size; the cartridge, card or printed disc inside a case (`media::Game`, `media::disc_pic`; the disc templates decoded on the `cabinet-art` thread) is made from that front's cover, once per box opened and in the launch animation's first frame ([DESIGN.md](DESIGN.md#media-srcmediars-assetsmedia)). A game with no cover file at all gets `media::homemade`'s look (`Look::tape`): `src/tape_label.rs` puts a strip of tape (`assets/media/tape/tape.png`) with its name in Caveat Brush on its spine, front and cartridge, or writes on its CD-R and insert; made with the case, so nothing per frame |
| Shelf by series (Settings › Look › Layout › Order: By series) | `src/series_shelf.rs`, `series_facts.rs`, `series_page.rs`, `series_look.rs` (a series' cover of its games' cases), `app_series.rs`, `app_series_look.rs`, `connections.rs` (`Index::arranged`, `series_shelves`) | Arranged with Connections' index on Curator's thread (a few ms for 5,000 games, `speed_for_5000_games`); Home's rebuild only filters the arrangement for hidden systems and Shelf space (one pass) and swaps `Item::System` for `Item::Series`. Until the index is there, and in Easy and Kids Mode, Home stays by console, so it is never empty. A series' cover stack is made once per series and size on a thread of its own and kept. The Split panel's series facts are made once per selected series, not per frame; the series card is built when X opens it. Series names are taught to the text painter (`i18n::learn_names`) so the tables never translate them; the stories are looked up like every other line ([SERIES-SHELF.md](SERIES-SHELF.md)) |
| Curator | `src/curator/` (pure logic), `curator_page.rs`, `app_curator.rs`, `curatordb.rs`, `romfacts.rs`, `connections.rs`, `app_connections.rs` | The index is built on a thread after the shelf's first frame and never while a game runs; Connections' index (a card's developer, series, genre leading to the player's games) and Rediscover's games are made on the same thread with it, so a card only looks its facts up; Home's rows say "Getting ready…" until then. A new Connections index also refreshes the open card's facts and links from its original offline facts plus the current in-memory gamelist, replacing previously inferred series and retaining selection only on a still-linked identical fact. Sort orders (`curator/sort.rs`) only sort the list START or a smart shelf shows, after the Lens has picked it; the weighted draw behind the day's pick (`curator/surprise.rs`) is one draw over the index on the UI thread when its entry or Right on its card is pressed (about 0.1 ms for 5,000 games). What Home's Curator row offers (`curator/today.rs`: the day's pick and the games waiting) comes with each index from its thread; Home's panels (`home_panel.rs`, `app_home_panel.rs`) fit an artless tile's console name one size smaller or in the existing narrow face, then use a common short name if needed; they paint covers from the image cache only and ask the picture loader's thread for the rest ([CURATOR.md](CURATOR.md), CURATOR-DATA.md) |
| Play history | `src/play_log.rs`, `play_history.rs`, `history_page.rs`, `app_history.rs`, `year_shelf.rs`, `app_year.rs` | The UI thread only sends a game's start and end (and sleep's pause and wake, from `sleep.rs`) into a channel; the `play-log` thread (low priority, started after the first frame) appends to `play-log.bin` and syncs, a start a few seconds later so it never meets the game's loading. History and the Year in review ("Your year on pocket-ui": cards on a shelf, two posters) are counted on a thread per request; the page shows its title at once. The review never opens by itself; from 15 December to 15 January it has a row on Home. `play_history::stats_json` is the web companion's read API ([HISTORY.md](HISTORY.md)) |
| Console pages and Credits & links | `src/consoles.rs`, `console_page.rs`, `console_credits.rs`, `credits_page.rs`, `app_console.rs`; `assets/data/consoles.json`, `console-credits.json` | Both files are compiled in and parsed once; X on a page resolves its links against the library (a few hundred µs, the games by the makers from Curator's catalog, never a gamedb lookup on the UI thread; "Getting ready…" until the catalog is built). Data pipeline: [dev/consoles.md](dev/consoles.md#console-credits) |
| Screen effects and sharpness (pocket-core); the Look row over them | `src/video.rs`, `look.rs`, `shaders/video.frag`, `picture_fx.rs` | One fragment pass in pocket-core's draw, a compiled variant per sharpness × effect (made when the menu changes them, never per frame); the CRT's glow reads mipmaps made by the GPU when a new picture came. No other work on pocket-core's loop; the constants live in `picture_fx` with a CPU reference, tested against the GPU on a headless GL (`tests/picture_shaders.rs`) ([HOST.md](HOST.md#picture-effects-2026-10-24)) |
| Pixel Path | `src/pixel_path.rs`, `pixel_path_page.rs`, `app_pixel_path.rs`, `App::write_pixel_path` in pocket-core | Asked for four times a second over the command FIFO, only while its page is open ([CURATOR.md](CURATOR.md#pixel-path-as-built-featpixel-path-2026-10-23)) |
| Pixel Path for PS2, GameCube, Wii and 3DS | `src/pixel_standalone.rs`, `app_pixel_path.rs` | The emulator's settings files, read on a thread 10 s after the start and when the pause menu opens; the menu only looks at the last reading ([CURATOR.md](CURATOR.md#pixel-path-for-ps2-gamecube-wii-and-3ds-featpixel-path-standalone-2026-10-24)) |
| Over the game (Off, FPS, FPS + sensors, Pixel Path) | `src/over_game.rs`, `overlay.rs` (`soft_hud.rs` on the CPU copy), `osd_sensors.rs`, `extras.rs`, `App::update_strip` in pocket-core; the Settings row in `main.rs` | One level: Options per game over per console over Settings → Playing (`settings.json`'s `over_game`, read by `GameSettings::load`); HOME + Y moves it on for the session. Off draws nothing, starts no reader and builds no report ([HOST.md](HOST.md), "Extras") |
| Pixel Path over the game | `src/pixel_live.rs`, the strip piece of `overlay.rs`, `App::update_strip` in pocket-core | Over the game's Pixel Path level: pocket-core builds the same report itself twice a second (the FPS counter's half-second), only while the level is on; no FIFO, no file, nothing per frame but the one quad ([CURATOR.md](CURATOR.md#pixel-path-over-the-game-featpixel-path-live-2026-10-23)) |
| Identity-bound controller layouts | `src/pad.rs`, `src/pad_linux_decode.rs`, `src/pad_bindings.rs`, `src/pad_bridge.rs`, `src/pad_chords.rs`, `src/app_controllers.rs` | evdev → measured built-in layouts or SDL positional controls → identity-bound `controllers.json` permutation → menu roles or game `ctl.*`; trigger axes become hysteretic buttons. Captured input fixtures run through these paths in the default gate and the private Brick feature, including menu roles and shortcuts. Retired readers wake through eventfd, release held input and disconnect even if the old fd is silent; evdev is polled without grabbing. ROCKNIX SDL guests receive separate uinput seats. See the [module list](dev/layout.md#repository-layout) and [development notes](dev/brick-bluetooth.md#identity-bound-linux-controller-layouts) |
| Test buttons (Settings → Help & tools) | `src/button_test.rs`, `src/app_test_buttons.rs` | Per-controller lights, trigger travel and sticks from the events before they are merged; the physical button is found by undoing the controller's layout and the Button layout; every pad event but volume and power belongs to the page while it is open; leaving is a 2 s hold of HOME (or B + START). See [development notes](dev/brick-bluetooth.md#identity-bound-linux-controller-layouts) |
| Controllers and players (couch co-op) | `src/pad.rs` (`Mux`, `Controller`), `players.rs`, `players_page.rs`, `app_players.rs`, `rumble.rs` | Every device is read on its own and merged: pocket-ui acts on the merged pad (`PadState::merge`), pocket-core gives each libretro port 0-3 the controller in that seat (`players::Inputs`), each player's rumble goes to their own controller. The seats live in pocket-core (`/tmp/pocket-core.players.json`), the order chosen on the Players page in `players.json` ([HOST.md](HOST.md#players-couch-co-op-srcplayersrs)) |
| Font style | `src/font_style.rs`, `Text::sync` in `src/text.rs` | Barlow or Retro (Departure Mono, or Pixelify Sans: `RetroLetters`, a second atomic followed the same way); one atomic holds the style, each `Text` compares it at its next glyph and only on a change swaps its faces (parsed once per process, on first use) and clears its glyph cache; alternative faces are scaled to Barlow's capital height so layouts built on Barlow keep their baselines; a store theme's own fonts and safe mode are not touched ([DESIGN.md](DESIGN.md#font-styles-srcfont_stylers)) |
| Button layout | `src/button_layout.rs`, `button_layout_model.rs`, the pad closure in `main` | Which physical face button plays A, B, X, Y in pocket-ui's menus (Nintendo as printed, or Xbox); applied once, on the pad threads, before the UI thread sees an event, so all screens (and a Bluetooth controller) follow it; games, touch, the FIFO and safe mode are untouched ([DEVELOPING.md](DEVELOPING.md)) |
| Colours, Font (Settings → Look), Buttons (Settings → Playing) | Settings rows that switch in place (`Opens::Colours`, `Opens::Font` in `main.rs`), the Buttons page `src/app_buttons.rs` (Button layout and Button symbols, the face buttons' picture), `src/button_prompts.rs`, `palette::Colours`, `src/font_style.rs`; the look previews are painted again when `app_look::style_mark` changes | Colours: `pal()` mixes the dark and light palette of the `Scheme` in use (an atomic checked per call, so a change shows in the next frame on every thread); the Cabinet's wood (`cabinet_art::wood`, cached per page colour, which differs per scheme), plates and slot light read `palette::scheme()`. Saved in settings.json's `"colours"`, Cocoa when unset (migrating legacy `"warm"` and `"retro_colours"`). Button symbols: one atomic read by `kit::key_cap` (every hint key) and the manual's controls picture; the PlayStation shapes are private-use characters `Text` rasterises itself (`button_prompts::raster`). Saved in settings.json's `"prompts"`, the device's default when unset |
| Idle menu scheduling | `src/main.rs` (`about_to_wait`), `frame_pace.rs`, `marquee.rs`, `picture_cycle.rs` | `ControlFlow::Wait` / `WaitUntil` block until input, worker news or the earliest real deadline. Long names and Split previews make one pass and settle; clock/battery frames never restart them. Toasts and sync confirmations wait through their still lifetime. Static notices request no animation frames. Moving frames use a 16.667 ms budget from paint start (`frame_pace::after_paint`), so painting is not followed by another full refresh wait; late frames can redraw immediately. One more frame follows the last frame painted while something moved (`frame_pace::Settle`), so animations always end on their final picture, also when a slow screen's last in-between frame came after their end. Menu audio is warmed for two seconds of browsing, then closes. See IDLE.md |
| Motion | `src/motion.rs`, `app_motion.rs` | Glides, page transitions and fades, Full / Reduced / Off; a press always acts at once, an animation never delays it ([DESIGN.md](DESIGN.md#motion-srcmotionrs-srcapp_motionrs)) |
| Screen frames and the power light | `src/bezel.rs`, `frames.rs`, `frames_more.rs`, `frames_tv.rs`, `frames_v2.rs`, `frame_led.rs`, `frame_cache.rs`, `ambient.rs` | Drawn in pocket-core at the output size, cached on the GPU and in RAM between starts (`frame_cache`); at a game's start prepared on a thread and faded in, never in the way of the first frame; only the power light is painted live ([FRAMES.md](FRAMES.md)) |
| Earlier: pocket-core's rolling states | `src/timeline.rs`, `app_earlier.rs`, `src/bin/pocket_core.rs` (`timeline_play`, `timeline_quiet`) | In pocket-core only the serialize runs on the emulation thread, and only between two refreshes when it is measured to fit a quarter of one (else a second into the pause menu, or the sleep's resume state copied); the `earlier-writer` thread encodes the picture, writes the file and keeps the caps (100 MB a game, 1 GB in all). The pause menu only `stat`s nine known names when it opens ([HOST.md](HOST.md#earlier-rolling-states-srctimeliners-2026-10-25)) |
| Which device; wide and short screens | `src/device.rs`, `app_column.rs` | The device tree's `compatible` and `model`, read once on the first use (the inhibitor's thread, normally): Mini V2, the experimental Pocket 5, Flip 2 and Mini V1, or unknown with the Mini V2's numbers ([DEVICES.md](DEVICES.md)). On a screen at least 1600 px wide the pages of rows and text paint into a column buffer that is copied into the frame's middle (one row-by-row copy per frame, nothing at 1240 or 1280 px); everything else lays out from the canvas size |
| TV mode (Android TV, Google TV) | `src/tv_mode.rs`, `app_tv.rs`, `native_surface.rs`, `android/handheld/app_android.rs`, `Tv.java` | One flag for the process, set from Android's television mode at the view's start; nothing runs in the background. The page is laid out on the safe area's inner 90 % and centred by the surface; a remote's held OK opens a sheet of the hint bar's other buttons ([ANDROID-TV.md](ANDROID-TV.md)) |
| Display out (a TV through USB-C) | `src/display_out.rs`, `app_display_out.rs`, `app_touch.rs` | One thread (`display-out`) asleep on sway's IPC socket (`SUBSCRIBE ["output"]`), started after the first frame; a panel-only Pocket costs one `GET_OUTPUTS` and sends nothing to sway. A change becomes one `UserEvent::Display` (the UI stores it, drops touches while on the TV, and shows a note on the shelf); the sway commands that repair what ROCKNIX left out run on that thread ([DISPLAY-OUT.md](DISPLAY-OUT.md)) |
| Two screens (the RG DS Plus): the console deck below the shelf | `src/second_screen.rs`, `console_deck.rs`, `app_second_screen.rs`, `app_console_deck.rs`, `control.rs` (`game_on_both_screens`), `hostsys.rs` (`spans_both_screens`) | One controller thread (`second-screen`) owns output detection, window placement and power writes; a second winit window (`pocket-ui-second`) paints the deck 180 ms after the selection rests, from the shelf start's own pictures, and the start plays there on A (no hold above). In a game the lower panel is off (`bl_power` 4), DS games keep both for DraStic ([DUAL-SCREEN.md](DUAL-SCREEN.md)) |
| Two screens on Android: the console deck on the second display | `src/second_display.rs`, `android/handheld/app_android_second.rs`, `SecondDisplay.java`, `app_second_screen.rs` (`Pane`, `second_make`), `native_surface.rs` (`from_window`) | Java lists the displays and shows a not-focusable `Presentation`; Rust picks the display and its place (`second_display::pick`) and paints the same deck into the Presentation's surface. The game's Activity waits for the start below, then the deck is dismissed so the emulator has both displays ([ANDROID-DUAL-SCREEN.md](ANDROID-DUAL-SCREEN.md)) |
| Sleep, the power key, the low-battery guard, switch off after sleeping, Settings → System → Sleep & power, the RK817 battery reading reset | `src/sleep.rs`, `powerkey.rs`, `power_menu.rs`, `low_battery.rs`, `auto_off.rs`, `sleep_settings.rs`, `fuel_gauge.rs` | A worker thread saves and suspends; the wake turns the game and the screen (its own thread) on as soon as the system is back and leaves the volume and the quantum to after ROCKNIX's wake hooks ([SLEEP.md](SLEEP.md#waking-timeline-instant-on-2026-10-24)). Suspends other than the power key's and a clamshell lid's, and RTC re-suspends, explicitly respect logind sleep inhibitors; the default data directory’s no-autosuspend marker also protects redirected test data. Backlight recovery shares `POCKETUI_DARK_FILE` with launcher cleanup; probes use private notes, and a dark panel with no usable note comes back at a dim level scaled to its hardware range. Failed suspends are retried with longer waits; at a confirmed 2 % or less on battery (5 % on the RG Rotate, `low_battery::limits_for`) the game is saved and the device switched off, provided the battery voltage does not contradict that reading ([SLEEP.md](SLEEP.md)). After 15 min, 30 min, 1, 3 or 8 h asleep on battery the RTC alarm (`rtc.rs`: `rtc0`, or the H700's `rtc1`) wakes the worker with the screen dark and the device is switched off the same way, unless the power key was pressed or a clamshell's lid opened meanwhile ([SLEEP.md](SLEEP.md#l3-switch-off-after-sleeping-2026-10-25)). The power button's short press can turn only the screen off with the game running (pocket-core told `screen off`: no drawing, no buttons; no sleep by the timers), and the power menu's Restart pocket-ui saves like Restart and then ends pocket-ui with exit code 0 for the launcher to start it again ([SLEEP.md](SLEEP.md#screen-off-with-the-game-running-2026-10-26)). On RK817 devices Settings → System → Battery's X resets the chip's saved level and learned capacity (ROCKNIX's `factoryreset rk817-fuelgauge`, written over `/dev/i2c-N`) and switches off through Power off, so the next cold start takes the level from the voltage (DEVICE-TESTS.md) |
| Status corner (time, Wi-Fi, battery at the top right) | `src/status_corner.rs`, `app_status_corner.rs` | Home (every look), the game card, console pages, the search and Curator's pages paint the same corner from memory: no file is read on the UI thread (the battery used to be read from sysfs in every frame). Wi-Fi (`/sys/class/net/wlan0/operstate` is `up`) and the battery (capacity and the charging state from `battery::read_charge`) come from the `status-corner` thread, which checks sysfs every 3 s only while the corner is on screen and parks otherwise (asleep, in a game without the pause menu or the quick settings over it); a change wakes the UI with one event. Settings, its pages, the pause menu's pages and the quick settings show the same corner in a pill (`status_corner::Pill`), from the same memory. The time is `localtime_r`, at most once a second; a frame with the corner sets one wake-up just after the next minute, none while asleep or in a game. While covers, pictures or descriptions load in the background a still dot of `status_corner::SIGN_RADIUS` stands left of the corner (`App::background_work_sign`), never their count; "Saves synced" is the one note in words |
| Sound, volume, brightness and the status corner in Android's handheld view (`android/handheld`) | `src/platform/mod.rs` (`audio_backend`), `src/platform/android_audio.rs`, `src/audio_route.rs` (`current`), `src/android_controls.rs`, `src/system_ctl.rs` (`AutoHw`), `src/status_corner.rs`, `src/phone_corner.rs` (the Activity's line), `PocketBase` (`volumeLevels`, `setVolumeIndex`, `brightnessState`, `setBrightness`, `statusCorner`) | The Linux app's UI sounds (`ui_sound`) go out through the Mobile view's AAudio stream (`android_audio`, the same code, the same buffers: PulseAudio and PipeWire don't exist there); where the sound goes is Android's answer (`audio_route::current` → `platform::is_speaker`), and the mute check reads Android's media volume and audio focus (`sink_volume`). The Quick settings' Volume row is the media volume (`AudioManager`, STREAM_MUSIC: the device's own volume keys move it too; `android_controls::index_for` makes a 5 % step move at least one of Android's few steps), Brightness is this app's window (`screenBrightness`, no permission), kept for the next start and passed to the player the shelf starts (`launchPath`'s `brightness` extra); Android's own brightness is never changed. Where Android doesn't answer (no Activity, no volume steps) the row is not shown, never a pretend level. The status corner reads the same line as the Mobile view's (`statusCorner`): the time in the system's 12/24-hour choice ("13:28", "1:28 PM"), the battery with "charging" in the player's language; no Wi-Fi symbol (Android's own status bar has it). |
| Settings row values ("Home >", "Shelf · Dark >") | `src/settings_values.rs`, `app_settings_groups.rs` | A category's list paints its values from memory. Look, Add games, Performance & fan ("Auto · Quiet"), Battery, Updates and About are the App's own state; the Wi-Fi network's name (`nmcli … --rescan no`), Remote access (`systemctl is-active sshd`), the time zone and the paired PCs are read on the `settings-values` thread when a list with one of them is painted, at most every 5 s, and wake the UI with one event when they changed; "connected" is wlan0's `operstate` read afresh there (`status_corner::wifi_now`: the corner's own thread sleeps on the Wi-Fi page), and a change of the network in use or the address in the shared `net_state`, or of the corner's Wi-Fi, reads them again at once (`settings_values::watch`, `stale`) instead of after the minute's repaint; Bluetooth's switch (system.cfg) the same way on a thread of its own (`kept::Kept`, every 2 s; the Bluetooth page sets it when it saw the switch). Until they are in, the row shows ">" alone |
| Values read on a thread (`kept`) | `src/kept.rs`; Settings → About (`ABOUT` in `src/main.rs`), `app_bluetooth.rs`, `wifi::ip` | A value the UI shows but must not read itself: the About page's free space (statvfs on the card) and address (`ip`), every 5 s while it is shown, "…" until the first read; `wifi::ip` answers from memory and has the address looked at again on a thread when it is older than 3 s (the watchdog and the threads that need it fresh use `ip_now`) |
| Touch in setup and Settings | `setup.rs`, `app_touch.rs`, `touch_ui.rs`, `keyboard.rs` | Each step hands off its painted rows, swipe pitch, keys and hints as one map. The page column moves the whole map with the picture. Lists use the same direction and confirm events as the pad. Setup resolves a grid tile or the row under a value before the app acts. |
| Pages that open before their answer is in (Settings → Games → Add games, the first start's time zone step, Settings → System → Advanced → Time) | `setup.rs` (`go_to_games`, `enter_zone`, `look_zone`, `SetupEvent::GameCounts` / `Zone` / `ZoneOffsets`), `quick.rs` (`open_time`, `load_zones`, `load_offsets`, `poll_all`) | Nothing walks a folder, runs a process or reads a zone file on the UI thread, when the page opens or in a frame. Add games opens with the counts the shelf knows (`ShelfSystem::games`) and a thread counts every ROM folder, then the numbers swap in and the selection stays on its tile. The same thread (`count_catalog`) lists the folders of `roms` that are no system's (`library::stray_folders`, with the folder their games probably belong in) and the disc games left out for a missing file (`library::look_at_folder`); the page names them under its title (`unread_lines`). The time zone step opens with "Looking at your time zone…" while a thread runs `iw reg get`, reads the zoneinfo tree and tables and the offsets of the zones it shows; the lists' offsets come the same way, blank until they are in. The Time page opens with "…" for the zone and its offset (`Polled::timezone`, `zone_offset`, read by `poll_all` while the page is open), and a line under Search… while the zone list (`Polled::zones`, read once) is not in; a city list's offsets are read by the worker (`want_offsets`). Date and time set by hand (`manual_time`) is set by the same worker (`Hw::set_clock`, job `set-clock`; the row says "Setting…" until it answers, `quick::tests::setting_the_clock_never_runs_on_the_ui_thread`). Tests: `quick::tests::the_time_page_never_looks_at_the_system_on_the_ui_thread`, `setup::tests::the_zone_step_opens_at_once_and_never_looks_at_the_system_on_the_ui_thread` (both with `system_ctl::spy::Spy`, which records every look made on the test's thread) and `…the_games_step_opens_with_the_known_counts_and_counts_the_folders_on_a_thread` |
| Wi-Fi watchdog | `wifi::watchdog` (`src/wifi.rs`) | A thread started with pocket-ui: repairs a saved profile that lost its key from ROCKNIX's `system.cfg` once, and writes the profile's key back into `system.cfg` when EmulationStation emptied it ([system.cfg](#rocknixs-systemcfg)), then checks the address every 15 s (kept for `wifi::ip`, so the UI has it from the first moments) and, while Wi-Fi is switched on, reconnects a dropped network after 30 s, 1 min, 2 min, then every 5 min, but only to a saved network the radio really heard since the drop (`iw dev wlan0 scan dump`, `wifi::heard_within`; nmcli and iwd go on listing an access point that went away until the next scan, and a try at it fails with "Secrets were required" and makes iwd shun it when it comes back), and at once when one is heard again (it asks for a scan at each look for the first 10 min offline); a saved connect the player started that fails that way while the network isn't heard says out of range instead of asking for the password (`wifi::gone`); scans and reconnects use the shared `net_state` lane, with fresh device-state checks and a boot/resume settle window (`wifi_activation.rs`); a connection already active or activating for the requested SSID is reused |
| The shared Wi-Fi picture: radio, connection, last scan | `src/net_state.rs` (`NetState`); read by `quick.rs` (`Sys::wire_net`) and `setup.rs` (`Setup::apply_snapshot`) | One worker thread (`net-state`) does everything that changes the radio or the connection (switch, scan, connect, forget, country), one at a time; a generation drops the looks and scans that began before a change; both surfaces are told after every change and read the snapshot from memory. The Wi-Fi page also looks at the radio every 4 s on a thread of its own while it is up (`Setup::keep_radio_watch`, ends with the page); the radio switch and `wifi::scan_checked` (40 s timeout) run only on these threads ([SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md#quick-settings-home-on-the-shelf)) |
| Sync | `src/sync.rs`, `sync_page.rs`, `app_sync.rs` | While any game runs, the battery-save and save-state folders (and the standalone emulator's) are paused in Syncthing, and resumed when it ends; folders recorded as owned by a pocket-ui that stopped are resumed at the next start, retrying failed resumes after the existing five-second discovery wait; unowned pauses stay paused until the player chooses X Resume on that row of the Sync page (SYNC-OWNERSHIP.md, [user/sync.md](user/sync.md), [SECURITY-HARDENING.md](SECURITY-HARDENING.md)) |
| Pocket-to-Pocket sync | `src/pocket_sync.rs`, `pocket_sync/net.rs`, `pocket_sync_page.rs`, `app_pocket_sync.rs` | Settings → System → Pocket Sync ([SYNC-OWN.md](SYNC-OWN.md)). The switch is one small file read at the start; with it on, the service (TCP 47811, `net::serve`) and the answer to "who is there?" (UDP 47812) start 3 s after pocket-ui on threads of their own and stop when it ends. After every game, once the service is up, and after a wake, one thread syncs with every paired Pocket in turn (never while a game runs, never twice at once) and the shelf gets one line (`pocket_sync_page::shelf_line`). Pairing, a sync and looking for Pockets nearby each run on a short thread and report back with `UserEvent::PocketSync`; nothing runs on the UI thread but reading the paired list. While a game runs the service writes nothing (`busy`, from `App::running` each loop turn). A question it puts beside a save is shown by the look for saves with two versions, which with Pockets on looks through the saves even with Syncthing off |
| Saves with two versions | `src/sync_conflicts.rs`, `sync_conflict_page.rs`, `app_sync_conflicts.rs` | One `sync-conflicts` thread (started after the first frame) looks for Syncthing's `.sync-conflict-` copies in the folders of the shares that are on: 20 s after the start, after every game (at once and 30 s later), when Settings → Sync opens and every 5 minutes, never while a game runs; names only (directory entries, a few levels deep, at most 40,000 per folder), a `stat` only for a copy found. It reports a changed result as an event; the UI thread ties the copies to games (same folder and name, a state's name, a memory card to every game of its system) and paints the card's row, the one-time shelf notice and the page from that list. Keeping a version runs on a thread of its own: the version in use is copied to `/storage/roms/sync-backups/<date>` and flushed before the chosen copy is renamed over it, the other copies are moved there (copied and removed across file systems); the folder is in the saves folder's `.stignore`. The copies told about are kept in `sync-conflicts.json` ([user/sync.md](user/sync.md#two-versions-of-a-save)) |
| Automatic battery-save history | `src/save_history.rs`, `save_history_page.rs`, `app_save_history.rs` | On Linux/ROCKNIX/Brick, `libretro::Core` captures the immutable pre-session battery save (`.srm`/`.sav` + `.rtc`) before the first overwrite of a session and at most once every 15 minutes of active save changes, off the game thread via `HistoryWorker` (`write_atomic_bulk`, Brick `IdleIo` + `Pacer`). On `pocket-core` exit, any pending or in-flight capture is handed off to a spool on the card (`<history root>/.spool`, each pending capture written whole and one `syncfs` for all in `Drop`, after Fast Switch's hand-over; the tmpfs spool when the card refuses one) instead of waiting for the capture itself; `pocket-ui` drains it, and the older tmpfs spool (`/tmp/pocket-ui-save-history-spool`) of earlier versions, asynchronously on startup and after each game; a capture drained twice (from both spools after a failed `syncfs`, or kept for retry after its entry was written) is kept once (same time, reason, name and bytes). Files live in `/storage/roms/backup/pocket-ui-history` (or `<POCKET_CORE_SAVE_DIR>/backup/pocket-ui-history` on Brick/dArkOS), excluded from Syncthing, Pocket Sync, `backup_saves`, Library scan, Web Companion and Storage clean-ups, capped at 10 per game and 64 MB total (oldest pruned first). Restoring from Game Card → Details → Older saves backs up the current active save as `BeforeRestore` first, uses a crash-recoverable journal (`.restore-tx.json`), parks active auto-states (both NDS cores) to unique `.parked-*` names without deleting them, and serializes with `pocket_sync::net::Store::run_local_restore` ([user/storage.md](user/storage.md#older-saves)) |
| Library data | `src/library_sync.rs`, `app_library_sync.rs` | One `library-sync` thread (low priority, started after the first frame) merges the curation with the other devices' through the Syncthing folder `<data>/library-sync/<device>/`, each device writing only its own folder: 15 s after the start, after every game (at once and 30 s later), when Settings → Sync opens or a row is switched, and when a `stat` once a minute finds a changed file; never while a game runs. A pass reads `library.json`, `favorites.json`, `curator.json` and the play log, stamps what changed since the own folder's state with its file's mtime, merges every device's values field by field (last writer wins, tombstones for removals; play history a de-duplicated union) and sends the changes as an event. The UI thread applies them with the stores' own types (skipping any the player changed meanwhile) and saves once; only then does the thread write the own folder. Other devices' sessions reach the pages through `play_log::set_extra`, never the own `play-log.bin` ([SYNC-CURATION.md](SYNC-CURATION.md)) |
| "Game options" page (START or Your game in Details) | `src/this_game_page.rs`, `app_this_game.rs` | Runs on first, a ROM patch picker when available, and the pause menu's own rows (`options::GROUPS`, `emu_menu`, `emu_settings`) for a game that is not running; every change is written at once as the game's own settings (`game-settings/<system>/<game>.json`, system.cfg), the files pocket-core and the pause menu read ([options.md](user/options.md#game-options)) |
| Console button names (Android player: touch buttons, pause sheet's Controls) | `src/controls_card.rs`, `android/player/src/play_cards.rs` | which handheld button is which console button: `controls::Mapping` (the player's `ctl.*` remaps) over the console's names, from the table in `controls_card.rs` (read from the cores' input descriptors, extras such as turbo left out unless used) or the core's names filtered to plain button names (`plain_name`, never a raw core string). The shelf's controls card (a console's first start, the game card's Controls row, the pause menu's Controls card) went in 0.5 |
| Emulator choice ("Runs on") | `src/emu_choice.rs`, `emu_choice_page.rs`, `app_emu_choice.rs`, `app_emulators.rs` (Settings › Games › Emulators: each console's resolved emulator from the cache, A opens its Runs on with `Opener::Settings`) | system.cfg's emulator and core keys read on a thread at start and resolved per launch (a map lookup); launch preparation checks the selected external player, and the read-only release probe uses the same resolver. The page reads system.cfg when it opens and writes on a thread under ROCKNIX's lock ([HOST.md](HOST.md#choosing-the-emulator-runs-on)) |
| RetroArch's HOME shortcuts | `src/ra_hotkeys.rs`, `shortcut_list.rs`, `app_shortcut_list.rs` | before each RetroArch start: the hotkey lines of `retroarch.cfg` from the pad's autoconfig and Options → Shortcuts (a few KB read and written), `system.autohotkeys=0`, the quit's button and the pad's START kept in `<data>/retroarch-quit.cfg` when they change; the pause menu's list is made when it opens ([HOST.md](HOST.md#what-pocket-ui-does)) |
| Settings: categories | `SETTINGS_GROUPS` and `SETTINGS` (`src/main.rs`), `app_settings_groups.rs` | START opens the first category's list (`first_row`; Connections, or Look in Android's handheld view), the seven categories (Connections, Look, Controls & sound, Playing, Games, System, Help & tools; the tree of 2026-11-13, every row in one category, no row that opens a list of rows) as symbols at the top with L1/R1 (`App::paint_settings_header`: one line beside the widest status pill when every category's short name (`tab_label`) fits there, else every name over a slim line of symbols, one layout for all categories, tests/settings_tabbar_stable.rs; each symbol a tap, L1/R1 nav-probe hints); L1/R1 go round the categories; Up on a category's first row puts the focus on the symbols (`SettingsPage::Tabs(row)`, `@where` "settings:Tabs <category>"), where Left/Right (and L1/R1) switch the category live and Down or A go back into its rows; B closes Settings. The grouping is data: each category's rows in `SETTINGS_GROUPS`, and `SETTINGS`, the rows one after another, is built from it at compile time. `SettingsPage::List(row)` counts in `SETTINGS`, so a page's way back (`List(settings_row(NAME))`, also after a deep link) lands in its own category. Opening Settings reads nothing; a category's list works out the values of its own rows only |
| Settings → Playing → Performance & fan | `src/perf_fan.rs`, `perf_fan_page.rs`, `app_perf_fan.rs`, `power.rs` | Game defaults under the per-console and per-game Options; the fan outside games ([HOST.md](HOST.md#settings--performance--fan-srcperf_fanrs-srcperf_fan_pagers-srcapp_perf_fanrs)) |
| Quick settings' levels and radios | `src/quick.rs`, `quick_paint.rs`, `system_ctl.rs` (`Worker`) | One worker reads the backlight, volume and mute (`pactl`) and Bluetooth (`systemctl`) and asks `net_state` for the Wi-Fi radio (rfkill and `nmcli radio`, the one picture Settings → Wi-Fi shares): 1.5 s after the start, at every open and every 2 s while open; the panel, its power menu and the OSD paint only that memory ("…" before the first answer), a step before it is taken by the worker ([SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md#quick-settings-home-on-the-shelf)) |
| Quick settings' Performance and Fan | `src/quick_profiles.rs`, `quick.rs`, `quick_paint.rs`, `app_quick_profiles.rs` | The same choices as Settings → Playing → Performance & fan; nothing read on open (the choices, the pause menu's own settings and the port store are in memory, the device's cpufreq and fan probed once on a thread); a change saved and applied to the paused game on a worker thread through the existing paths (pocket-core's FIFO `set`, `standalone::set_performance`, Smooth fan's plan) ([SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md#performance-and-fan)) |
| A running port's pause menu | `src/standalone.rs` (`guest`, `quit_port`), `pause_saves.rs` (`Saver::Port`), `app_port_perf.rs` (`port_perf_in_menu`) | HOME → the generic menu; Options is the port's Performance & fan (`Page::PortPerf`); Quit: window close, SIGTERM then SIGKILL to this start’s private session, checking PID and start time; helpers in other groups of that session are included, other launches are untouched, ≤ 6 s |
| Installed port pictures and versions | `src/ports.rs` | One worker reads directory metadata every second and scans `port.json` only after the parent directory changes or `forget` invalidates an install, update or removal. Readers keep the last finished `Arc` snapshot with a nonblocking publication check; neither directory metadata nor the scan runs on the UI thread. An invalidation during a scan causes another pass before publication. `start_index` registers the event-loop wake before starting the worker; each published revision clears the UI's art caches and refreshes update notes. |
| A port's Performance & fan | `src/port_perf.rs`, `port_perf_page.rs`, `app_port_perf.rs`, `power.rs` (`set_port`) | Every port's choice and note in memory (`port_perf::Store`, read on a thread at the start, written by the card writer); the performance applied on the session's thread once runemu.sh has started the port's own process (also after a launcher's `exec`), holding the CPU's lease (`power::Lease`) until that thread has put it back, so the next game never notes a port's caps; two minutes of a `/proc` look every 10 s for a core kept busy, then nothing ([HOST.md](HOST.md#portmaster-ports-performance-and-fan-srcport_perfrs)) |
| Battery per game | `src/battery_games.rs`, `battery_history.rs` (`set_game`, `game_left`, `game_card`) | Read and fed by the battery sampler's thread (once a minute; history and ledger buffered in memory and flushed every ten minutes, on light sleep by a worker, before suspend/power-off on their workers, and synchronously at normal exit; read with no lock held, "Loading…" until then; a stretch with a sleep change in it counts for no game); the pause menu's line and the card's come from memory when they open (microseconds, no file or sysfs read on the UI thread) ([SLEEP.md](SLEEP.md)) |
| Night light | `src/night_light.rs`, `display.rs` (`Look::night`), `app_night_light.rs`, `quick.rs` (`Sys::set_night`) | One thread (`night-light`) asleep in `poll(2)` on a `CLOCK_REALTIME` timerfd for the next switch time (cancelled when the clock is set, fires on resume) and a socket for pokes (new choices, wake from sleep, a new time zone): no polling timer, nothing per frame. A switch fades the white point over 1.5 s in 15 steps, each one `UserEvent::Night` that `Sys::set_night` turns into the same `apply_look` as the temperature keys: the compositor's ramps (Gamma, every game) or the Soft tint (pocket-ui's frames, pocket-core's `look` command) ([SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md#night-light), [user/night-light.md](user/night-light.md)) |
| Smooth fan | `src/fan_curve.rs`, `app_perf_fan.rs`, `deploy/run-pocket-ui.sh` (`fan_handback`, `watch_fan`) | pocket-ui drives the fan's PWM along a curve on its own thread (a dozen sysfs reads every 0.5-1 s, nothing on the UI thread), with the six `active` trips of the fan's zone parked at a backstop; `hot`/`critical` trips and the CPU/GPU cooling stay the kernel's. Handed back to the kernel for sleep, power off, Smooth fan off, ROCKNIX's custom profile and a fight with the kernel; by the launcher when pocket-ui ends or the curve's heartbeat stops ([FAN-CURVE.md](FAN-CURVE.md)) |
| Starter pack (free games for an empty card) | `src/starter.rs`, `app_starter.rs`, `assets/starter-pack.json` | The list is compiled in and parsed once. Nothing is read or written on the UI thread: the page's scan (which folders, which games are there) and each download (the Store's curl, SHA-256 before anything is placed, one atomic write) run on threads of their own and report back as `UserEvent::Starter`; a game added makes `library_rescan` read the folders again, so the shelf fills by itself. Home paints the hint instead of an empty shelf while no system has a game ([STARTER-PACK.md](STARTER-PACK.md)) |
| Pocket Media (the player's own films and music) | `src/app_media.rs`, `src/pocket_media/` | Each platform registers one `Backend` (`backend.rs`) at the start; without one that is `available` nothing of it shows (`POCKETUI_POCKET_MEDIA_TEST=1`: for tests). Whether there is a tile comes from settings.json, which the start reads anyway; no other file is opened before the page is. `media_open` is the one way in (tile, starter screen) and asks Kids Mode there. The folders (`Videos`, `Music`, `library.rs`) and the saved places (`progress.rs`) are read on threads and come back as `UserEvent::Media`. `library.rs` also keeps both folders out of every list of games, on Linux and in Android's picked folder. The desk (`desk.rs`) turns keys into commands for a `Player`: the host on Linux, the media activity on Android. A player answers with `Signal`s; until its `Closed` nothing else starts, no saved place is read and the menus make no sound (`ui_sound::hold`). `MediaUi` keeps all that without a window, which is how the tests drive it. When Android takes the right to a folder back, its titles go as soon as the app is in front again (`media_front`, `Files::may_read`) or a file can't be opened for that reason, and A chooses a folder. A game or Kids Mode starting, or HOME, ends what plays (`media_leave`, `media_tick`) |
| Pocket Media's player on Linux | `src/app_media_linux.rs`, `src/pocket_media_host/`, `src/pocket_media_worker/` | Three processes: pocket-ui, the host `pocket-core --media` (window, sound, clock, looks) and the jailed `--media-worker` that alone reads the file with the engine. The TrimUI's stock kernel is built without seccomp: there the worker runs without its system call filter and with room for 8 threads instead of 24, and the app still checks every other layer before it hands over work (`pocket_media_worker::jail`). A TrimUI asks for pictures above 1024x576 within 640x480 (`pocket_media_host::engine`): its cores can't convert them at the screen's width in time, and the graphics chip scales them up. Only once the display server has agreed to draw the film's pictures: without the GPU it scales by whole numbers, and a small picture would stay small. When the engine refuses a file, the worker looks for the names of AV1 and DTS in it (`pocket_media_worker::codec`, at most 8 MB), so that the message can say what is missing; the name of H.265 counts only for an engine without that decoder, which it says by giving no answer to `ffi::PM_ASK_HEVC`. An engine with the decoder opens H.265 only for a worker that has asked, and refuses a picture beyond its own limit with `ffi::PM_ERR_SIZE`, which reads as too large for the device. H.265 is decoded in software, so the host also refuses it with more pixels than 1280×720 on all but the Snapdragon handhelds (`engine::keeps_up`). The host's group ends with the player. Under sway the host's window lies over pocket-ui's: pocket-ui steps in front for the menus it shows itself and takes the screen back after the film. It looks in sway's tree for which window really is in front (`control::FilmStack`), so a switch sway turns down is asked for again, and a window of the host that appears over a menu is put behind it. Nothing sent to the host blocks (`wire::Packets::send`): what its socket has no room for waits in a short list and goes out in order, where only what a held key repeats gives way to a newer one. A host for which too much waits counts as hung; one that doesn't end when told is ended after eight seconds. A silent codec's clock may stand at zero volume (`codec-silent`); a write that waits for it is no hang: film or music goes on by the system's clock, the sound it passes is thrown away as a game's is, and it is heard again as soon as the volume comes up (`audio::media`). A host that still waits in such a write can't close its output, so sleep ends it, with its place saved. `pocket_media_host::quiet` is the one way to silence: a closing lid, sleep, headphones that go away and switching off all call `quiet::now`, which fades the sound out, pauses and has the place saved. A host that doesn't answer in 300 ms is ended. One whose driver is well and only plays out what is on its way to Bluetooth headphones says how long that takes, and gets that time too (a second at most). Silent, it closes its sound output, and sleep waits for that and for the place (1.5 s at most, then a host whose output is still open is ended): no stream of ours is open while the device sleeps. Only a deliberate Play after that starts again, so a lid that opens never does. `sleep::Ctx::media_hold` keeps the screen on while a film plays, `Ctx::music` lets music go on behind a dark screen (`Sleep::music_dark`) |
| Add-ons (Settings → System → Add-ons) | `src/app_addons.rs`, `src/addons/` | One thread per job, one job at a time, awake while it runs (`sleep_ctx`). Opening the page only reads the card. A list that was fetched counts from then on, also when nothing is installed after it (`Here::look`). What the page shows after a job is read from the card again (`Here::there`), and the tile (`settings.json`) follows that. The channel depends only on the version pocket-ui was built as (`catalog::list_url`): test builds read `addons-channel-beta`, releases `addons-channel` |
| Settings → Games → Game check | `src/game_check.rs`, `game_check_page.rs`, `app_game_check.rs` | Runs on its own thread at nice 10 with a 1 ms breath every 64 files, stopped when the page is left or a game starts. Takes the shelf's lists from the App, so what counts as a game has one truth; `hostsys`, `systems_grid`, `library` and `archive` keep their checks, and only `KNOWN_BIOS` is new. Hashes only known BIOS files; one game in several versions (`twins`) is found by name, by the checksums `rom_id` already cached and by the names they gave, and the version with the player's saves, states, play time or star is never offered for hiding (`game_check::Versions`, filled by `app_game_check::versions_of`). `library_rescanned` and `finish_setup` call `game_check_games_added`: every way games arrive ends in a list read again, so a new one (like "From your phone") needs nothing more |
| Settings → Help & tools → Tools | `src/tools.rs`, `tools_page.rs`, `app_tools.rs` | ROCKNIX's tools (`/storage/.config/modules`) and the Store's, started like PC streaming as an app; risky ones ask twice, system-changing ones are never listed ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#tools)) |
| Settings → Connections → Wi-Fi: saved networks, hidden network, country | `src/wifi.rs`, `setup.rs` | nmcli on threads; ROCKNIX's `wifi.*` settings kept in step through one marked `set_setting` call ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#wi-fi)); a typed password the network refuses takes its profile (and iwd's mirrored `.psk`) with it, and only an `activated` profile counts as connected ([SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md#quick-settings-home-on-the-shelf)) |
| Settings → Connections → Wi-Fi on a network with a sign-in page (hotel, train) | `src/net_check.rs`, `portal_page.rs`, `setup.rs` | The scan's thread asks `net_check` once; while the page or its sheet shows a sign-in, a thread of its own asks again every 15 s and ends with an answer that isn't a sign-in or when the page closes (it holds a `Weak` of the page's token). The sheet paints from memory only. "Sign in…" (`portal_form.rs`) loads and sends on threads of its own through `portal::Session` (curl, a cookie jar in a private RAM folder that goes with the page) and `html_form` (one pass over the page); a press only hands a copy of the form over ([PORTAL-SIGNIN.md](PORTAL-SIGNIN.md)) |
| Settings → Connections → PC streaming | `src/moonlight.rs`, `moonlight_page.rs`, `app_moonlight.rs` | Pairing with Moonlight's own PIN read from its output, paired PCs, the PC's games written like ROCKNIX's menu ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#pc-streaming)) |
| Settings → Connections → Tailscale / Remote access (SSH) | `src/app_settings_groups.rs`, `app_tailscale.rs`, `setup.rs` | Every network service is a row of Connections, the first category: Wi-Fi, Bluetooth, Tailscale, Remote access, Sync, Web companion, PC streaming. The same device visibility rules apply. |
| Web companion | `src/web/` (upload readers notify the page through `transfer.rs`), `web_page.rs`, `app_web.rs` | Off by default: no thread, no socket. On, a supervisor and three workers at the lowest CPU and I/O priority listen on the Tailscale interface and the Wi-Fi's private IPv4 address (`SO_BINDTODEVICE`, port 80; on the Wi-Fi every browser pairs with the code). The App only stores into shared state per loop turn (comparisons; whether a game runs, Now playing, Curator's index) and applies the browsers' edits as `UserEvent::Web`, each with the function a button press uses; an upload's new library is read on the server's thread and swapped in on Home. While a game runs only Now playing and a rate-limited screenshot are answered ([WEB-COMPANION.md](WEB-COMPANION.md), [user/web-companion.md](user/web-companion.md)) |
| Report download on phone | `report_share.rs`, `app_report.rs` (`Sheet::Phone`) | Nothing runs until Y on the saved report; then one listener thread (200 ms poll) and one low-priority thread per request (at most four), bound to the address of the Wi-Fi interface (`wifi::interface_name`) on a kernel-chosen port, only when that address is RFC 1918 (not 100.64/10, link-local or public); connections from other than RFC 1918 peers are closed unanswered. It serves only the zip bytes kept in memory from `report::write_kept` at `GET`/`HEAD /<128-bit code>/<file name>`: no file is opened per request, every other path is `404`. A `GET` reserves one of the 3 downloads (compare-and-swap) before its first byte, so phones at the same time never get more; the lifetime is checked for every accepted connection too, and the listener joins every request thread before it ends. The address lines are painted with `Text::draw_private`, so the code shows in no `POCKETUI_VISIBLE_TEXT` or other record. Power-off and restart call `report_share::sleeping`; `App::press` and every frame stop it once its page is gone. A 4 KiB head within 5 s, 15 s per write; B, leaving the About page (the one-second tick of `UserEvent::SettingsValues`), sleep, 120 s, 20 s after the first whole download, the 3 downloads used up or 30 wrong requests close the socket ([troubleshooting.md](user/troubleshooting.md#report-a-problem)) |
| Send from your phone | `phone_upload.rs`, `phone_upload_page.rs`, `setup.rs` (`Step::Phone`) | Nothing runs until Add games → Y opens the page; then one listener thread (250 ms poll) and one low-priority thread per request (at most six), bound to the Wi-Fi address and interface on a kernel-chosen port, a fresh 8-letter code in the path. Closing the page, sleep (CLOCK_BOOTTIME jumps ahead of CLOCK_MONOTONIC), 10 min idle or 30 wrong codes close the socket and cut uploads; files arrive in 8 MB pieces, one request each (`start`/`part`, `web::files::Partial`; Chrome on Android can't send a large file in one), written in 256 KB chunks. The UI thread only reads the status mutex when it paints; `SetupEvent::Phone` asks for a frame ([PHONE-UPLOAD.md](PHONE-UPLOAD.md)) |
| RomM | `romm.rs`, `romm_net.rs`, `romm_page.rs`, `romm_shelf.rs`, `romm_installs.rs`, `app_romm.rs`, `app_romm_installs.rs`, `library.rs` (`load_with`), `app_launch.rs` (`prepare`) | Nothing at start but reading `<data>/romm/` on a `Later` thread; the list's read 40 s after the first frame (paired, online, no game), and on pairing or Refresh, each on a thread of its own, covers after it. The scan adds the server's games at their future paths from `catalog.json` (read once per change of the file). A start of one that isn't on the card downloads it in the launch's preparation worker, beside the start's scene; the UI thread reads its atomics when it paints the bar. Save sync (`romm_saves.rs`, `md5.rs`): in the same worker right before the start (at most 5 s), and on a thread after the game ([ROMM.md](ROMM.md#saves)). Installs from RomM's web page: a sleeping ticker thread sends a tick every 50 s; the UI thread only checks memory and hands a pass to a thread of its own ([ROMM.md](ROMM.md#install-from-romm)) |
| ScreenScraper | `screenscraper.rs`, `app_screenscraper.rs` | A thread of its own per run (`App::auto_screenscraper`), after the cover download on the same rules: online, no game, `covers::claim`; `run_until` blocks (requests one at a time, paced by the account's limits, stopped by a game's start through `background_io::paused`), in passes: spines, backs and labels, box art, title screens and screenshots. The sign-in check is a thread too, and so
is a card's read of the game's facts (`App::screenscraper_card_facts`, `screenscraper_facts`). The spine photos are read and stood up on the cabinet's reader thread (`Kind::Spine`) ([SCREENSCRAPER.md](SCREENSCRAPER.md)) |
| Real manuals | `manual_pdf.rs`, `screenscraper_manual.rs`, `manual_view.rs`, `app_manual.rs` | Nothing until a card opens: the system's index read once on a thread for the Details row; the download (one request) and the PDF's pages written out on a thread when the player opens it; each page decoded on a thread of its own (this one first, three kept); the UI thread only paints |
| ScreenScraper | `screenscraper.rs`, `app_screenscraper.rs` | A thread of its own per run (`App::auto_screenscraper`), after the cover download on the same rules: online, no game, `covers::claim`; `run_until` blocks (requests one at a time, paced by the account's limits, stopped by a game's start through `background_io::paused`), in passes: spines, backs and labels, box art. The sign-in check is a thread too. The spine photos are read and stood up on the cabinet's reader thread (`Kind::Spine`) ([SCREENSCRAPER.md](SCREENSCRAPER.md)) |
| Real labels and box backs | `real_label.rs`, `app_cabinet.rs` (`real_label`, `real_back`), `game_box.rs` | The `real-labels` thread starts on the first label a frame asks for and makes one at a time, paused while a game runs (`background_io::job`), at most `real_label::KEEP` kept, a frame asked for when one is made (`UserEvent::RealLabel`), all made again after a ScreenScraper run (`covers_changed`); a box's real back is read on the picture thread (`picture_loader`), nothing looked up in the frame. A frame never reads or decodes either ([DESIGN.md](DESIGN.md#media-srcmediars-assetsmedia)) |
| Settings → System → Backup & reset | `src/backup.rs`, `backup_saves.rs`, `backup_page.rs`, `app_backup.rs` | pocket-ui's own files to `/storage/roms/backup/pocket-ui/<date>`, pocket-ui starts again after a restore or reset; saves and states to `/storage/roms/backup/pocket-ui-saves/<date>`, counted and copied on threads, a restore keeps what is newer ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#backup--reset)) |
| Settings → System → Storage, the low-space notice | `src/storage.rs`, `storage_page.rs`, `app_storage.rs` | The card is walked like `du` on a thread every time the page opens (`storage::measure_on_open`: not when the last walk is under 10 s old and nothing changed; the last numbers are kept in memory and shown at once with a quiet "Updating…", "Counting…" only until the first walk is in) and again after a game or a delete; the clean-ups (automatic states of games not played for some months, the picture cache, logs of earlier starts, old backups) run on a thread and check every path again before deleting (`storage::clean`); saves are on no list. The free space is a statvfs on a thread after the first frame and after every game; under 1 GB a notice on the shelf once, remembered in `storage.json` until there was 1.5 GB again. The SD card check row (`card_health`) is read on a thread each time the page opens: `/proc/mounts` (read-only?), `/sys/fs/ext4/<device>/errors_count` and `dmesg` for `EXT4-fs error`, `Remounting filesystem read-only` and `I/O error` on the card; read-only, no repair. Nothing is read on the UI thread ([user/storage.md](user/storage.md)) |
| Games recognised by their checksum (cartridges) or their serial (PlayStation 1/2); the card's "Look up artwork again" | `src/rom_id.rs`, `disc_serial.rs`, `archive.rs` (`rom_crc`), `app_identify.rs`; used by `covers.rs` (`pick`), `game_pictures.rs`, `gamedb.rs` (`resolve_rom`), `curator/mod.rs`, `auto_texts.rs`, `web/api.rs` | One thread at the lowest CPU and I/O priority (`web::lower_priority`), started where the automatic covers start (3 s after the first frame, a changed game list, Wi-Fi up, after a game it stopped); the covers and descriptions wait for it and are asked for under its names. Cartridge systems only: a zip's CRC-32 from its directory (one or two small reads at the end of the file, nothing unpacked), a loose file up to 64 MB read in 64 KiB chunks (plus the CRC without a copier header or in N64 big-endian order). Cached by path, size and mtime in `<data>/identify/checksums.tsv`, written every 50 files; a start request stops the worker before its next file operation. It keeps completed checksums and leaves a partially read file for the next pass. The No-Intro DAT of a system is fetched from libretro-database once when online (and after 180 days), parsed to `<data>/identify/<list>.tsv`. The UI thread only keeps the names (`Identify::names`, a map); Curator's catalog thread, the cover thread and the web companion read them from the card (`rom_id::known`: two small files, no game file). A PlayStation 1/2 disc has no checksum (images are hundreds of MB) but carries its serial in its file system's `SYSTEM.CNF` (`BOOT`/`BOOT2`, "SLES_556.73"): `disc_serial` reads it with a few sector reads (the image's layout, the volume descriptor, the root directory, that one file; `.iso`, `.bin`, the `.cue`/`.m3u` that names them, MODE2/2352 included, a `.chd` (`chd.rs`, a few hunks), `.cso` and `.pbp`, opened by `disc_image.rs`; the serials of PSP, Saturn, Sega CD, Dreamcast and GameCube/Wii discs are cached the same way for ScreenScraper, `screenscraper_disc.rs`), caches it in `<data>/identify/discs.tsv` and names it from libretro-database's Redump list (`<data>/identify/<list>.serials.tsv`), fetched like the No-Intro ones. The shelf shows that name without its region tags (`library::load_with`; a gamelist's name comes first), with "(Disc 2)" kept. A changed or removed recognized name, including a manual cartridge lookup, keeps a shelf-rescan request across stopped identification runs; an unchanged resumed result still completes that refresh, and an already busy scan defers the request instead of dropping it. A game named for the first time leaves the `.missing` lists, so its pictures are asked for again. Arcade sets (`arcade_names.rs`) have no checksum that counts: the set's file name ("sf2ce") is looked up in libretro-database's FBNeo list (fetched by the same run, `<data>/identify/FBNeo - Arcade Games.sets.tsv`), the picture look-ups use that title as it is (`rom_id::known_for_pictures`), the shelf as people say it (`arcade_names::shelf_titles` in `library::load_with`: "Street Fighter II': Champion Edition", the whole title for two sets of one folder that would read the same; a gamelist's or RomM's name comes first; a newly fetched list asks for a shelf rescan, `Identified::arcade_titles_new`); ScreenScraper asks them by set name only, with guards against spending the day's unknown games ([SCREENSCRAPER.md](SCREENSCRAPER.md#a-games-question)). Look up artwork again: on a thread with the cover claim, `rom_id::forget` (its pictures, `.missing` lines and checksum), a run for that game (the list fetched if missing), then `game_pictures::run_until` for it; the card's toast says how it went (`rom_id::Again`) (CURATOR-DATA.md, [user/library.md](user/library.md#artwork--match)) | The next pass after a game starts with the file just played if its name is still unknown. A stopped pass keeps the current shelf names until a complete pass can refresh them.
| EmulationStation gamelists (names, the card's description and facts, covers, the favorites and ratings offer) | `src/gamelist.rs`, `gamelist_page.rs`, `app_gamelist.rs`, `layouts.rs`; the names in `library.rs` (`load_with`; folders of another card are read as the system they mean: `foreign_folders`) | `gamelist.xml` of each system is read, never written: from the ROM folder, ES's `gamelists` folders and ES-DE's. A tolerant scanner, not an XML parser: a bare `&`, a cut-off file, Latin-1 or UTF-16 still give every complete game before the damage; over 32 MB is skipped. It runs on the scan's threads (`library::load_shown`, which is what the cache's start, the rescan, Add games and the web companion call) and on one `gamelist` thread after the first frame (`App::gamelist_refresh`: at the start, after each rescan and Add games, and when the page opens); each file is parsed once per change (path, mtime, size, ROM folder) and kept in memory and in `<data>/gamelist-cache.json`, which is written on a thread of its own and never needed for the first frame. The names are in the game list itself (so in `library-cache.json`, the search, Recent and Favorites): `gamelist::better_name` replaces a cryptic file name ("sf2ce") only, never a name that already reads as one. The card (`fill_card`), the covers (`gamelist_cover`, a lookup once per game, only for a game with no box art of its own and a picture of at most 1 MB; boxes before mixes before screenshots, and the picture folders beside the games listed once on the thread, `layouts::art_dirs`: [OTHER-LAYOUTS.md](OTHER-LAYOUTS.md); a game with a box on the card is left out of the box art download, which waits for the first read: `covers_wait_for_gamelists`) and the page read the `Index` the thread sent (`UserEvent::Gamelist`). Without a gamelist all of it is a few `stat`s per system on that thread |
| Screenshots gallery (Settings → Screen & sound → Screenshots, the game card's "Screenshots (N)" row) | `src/gallery.rs`, `app_gallery.rs`, `game_card.rs` (`RowKind::Screenshots`), `screenshot.rs` (the files it writes), `picture_loader.rs` | The folder `/storage/roms/screenshots/<system>/<game> <date> <time>[ (n)].png` is read on one `gallery` thread (`App::gallery_refresh`: after the first frame, after every game, when the page or the card's row opens) into `gallery::Index` in memory: the card's row and the Settings row read a count from it and touch no file. The name is read from the end, so "Game" never lists "Game 2"; other files are not listed, links are ignored. The pictures go through the shelf's picture loader thread (`App::request_picture`, `picture_loader::load_fitted`) into two caches of their own (`gallery::PictureCache`: 24 thumbnails and 3 full-size pictures, the oldest let go, at most 6 and 3 requests out at a time so a fast scroll never queues what is long off screen); the full view reads the 24-byte PNG header on the UI thread (as the card's pictures do) to show a small picture at a whole multiple of its size. Delete is one `unlink` after the second A; Y copies the file to `game_pictures::path(Kind::Snap, …)` on a thread (`gallery::use_on_shelf`, written atomically). The page opens over the card (`gallery_over_card`) or as `SettingsPage::Screenshots` ([user/playing.md](user/playing.md#looking-at-your-screenshots)). Its first row (every game's list only; `Gallery::make`, reached with Up from the first screenshot, the only row of an empty page) makes the picture of the player's shelf (`share_shelf.rs`, `app_share_shelf.rs`): the App gathers the cases it already knows how to draw (`Entry`: medium, the colours `case_look` gives, the cover cut to the label, the stickers, the trophy and plant of `room_earned`), `share_shelf::compose` lays them out (`plan`: the largest scale at which up to 20 cases fit, wrapped into boards of one width, bottoms in line) and paints them with the shelf painters on the page's wall into one fixed 1440 × 1440 picture, so one image suits Reddit, Discord and a chat. The painting is on the UI thread (the palette and the fonts live there; one press, no animation); the PNG is encoded and written atomically (`fsutil::write_atomic`) on a `share-shelf` thread to `<screenshots>/shelf/pocket-ui shelf <time>.png`, where the gallery lists it as the game "pocket-ui shelf" and `/api/library` (`shelfPictures`) and `/api/shot?shelf=1&at=` hand it to the phone page. `pick` keeps what says most when there are more than 20 games; `with_deco` leaves the bookend, trophy, framed "100 %" and plant out when they would stand alone on a board or make the cases smaller. ROCKNIX's es_systems.cfg has a system `imageviewer` ("Screenshots") on the same folder with `.png` among its extensions; the library leaves it out (`library::NOT_GAMES`), so the pictures are never games on the shelf |
| Game details | `src/game_card/details.rs`, `app_card.rs` | Every look opens the five sections with `Card::show_details`. Section entries keep their action kind across library refreshes. The header projects the shelf case with the box renderer. SELECT and the header touch target open a local box. Snapshot with `details:<system>:<name>[:<keys>]`. |
| First game tips | `src/app_shelf_tips.rs`, `shelf.rs`, `app_card.rs`, `app_this_game.rs` | A new installation remembers the next tip through setup. Only an unfinished sequence writes `first_game_tip`. Existing settings and play history keep it off. The hint bar highlights X on a game, then Y and START on its card. The status picker keeps its own controls. Starting a game, skipping or reaching game options clears the tips. |
| Keepsake card (Completed) | `src/completed_card.rs`, `app_completed_card.rs`, `game_card.rs`, `app_card.rs` | `Out::SetStatus` opens it over the card when the status changes to Completed (`completed_card::opens_on`), never for a game that already was; X in the status picker of a completed game (`Out::Keepsake`) shows it again. It lives on `OpenCard::keepsake`, takes every button in `card_input` until A or B, and replaces the card's touch targets with its own. Facts come from memory only: the card's data and `library.json`'s seconds, the play log's newest change to Completed (`play_log::view`), the kept RetroAchievements tally (`App::achievements_badge`). Snapshot with `curator:card:<system>:<name>:<keys>` (`X` presses X as the app takes it), `POCKETUI_SNAPSHOT_KEEPSAKE=1` prints its facts. |
| The info page (Info > Overview) | `src/game_info.rs`, `game_card.rs`, `app_card.rs` | One screen from `CardData` as the box's back reads it (`game_box::about`); `CardData::broken` is painted as a complete Problem explanation outside the facts in all three card surfaces (the box front gets an overlay label), keeping Connections indices intact; the app fits the cover into `game_info::cover_room`. `--snapshot info:<look>:<system>:<name>[:<keys>]`; the system/year metadata tries the next distinct Retro size and an existing console alias where its catalog is available before trimming a long system name, always reserving the year; `paint_your` fits quiet values and uses the compact unrated-game action only when needed. `console_page::paint_facts` tries one smaller Brick fact line before dropping a row; credits and noted keyboards use `Text::fit_sizes`, short Pixel Path rows fit their second grade line and reserve the footer, and Performance readings measure label widths in either column arrangement. |
| The Cabinet's missing pictures, made by several threads | `src/shelf_bake.rs` (`Job`, `PaintEnv`, `all`), `app_cabinet.rs` (`plan_shelves`, `make_missing`) | A frame first works out what its shelves show (`plan_shelves`: every decision, each picture once), has all that is missing made at once (back walls, boards, spines with stickers, film and wear, the console or the handheld's shadow) and only then paints. For much work, as in the first picture or after a new theme, up to three helper threads (two with 1 GB) share the jobs with the UI thread inside that call; a move along the shelf starts none. A helper paints with the UI thread's values: whatever a painter reads from a `thread_local!` belongs in `PaintEnv`. Spines with a real photo and a lamp's light on its wall stay on the UI thread. `POCKETUI_SHELF_HELPERS=0` makes everything on one thread, with the same pixels |
| Case stickers (Completed, 100 %, Favourite, Playing now, Game of the year) | `src/case_stickers.rs` (kinds, `CaseStickers` in `library_meta::GameMeta::case`, painting), `app_case_stickers.rs` (`stuck_front`, `bare_front`), `shelf_bake.rs` (`dressed`: a spine's), `app_curator.rs` (the card's Stickers sheet), `library_sync.rs` (field `case`) | Put on from the card's Stickers sheet (its first five rows; Left/Right on Game of the year change the year, `curator_page::Sheet::adjust`) and applied in memory at once. `set_case_stickers_soon` queues `library.json` on the existing card writer without a UI-thread SD flush; checked completion reports write failures through `app_curator::Event` even after the sheet closes. Coalesced checked writes resolve older callbacks as `Superseded`, keep only the latest callback, and deliver its final I/O result; a subsequent unchecked write retains that callback. Snapshot and application exits settle pending writes. A case's pictures are made with them where the bare ones are made (`stand_front`, `shown_pics`, `spine_pic`, `stand_pic`): the stickers are part of `CaseKey`, so putting one on makes that case's pictures again and no frame paints one. A case-artwork revision in `LibraryMeta` changes after sticker edits, sync batch mutations or loading metadata anew; the Shelf transfers it to its existing artwork generation so both cached standing spines and row tiles refresh without changing lists. In the game box, when the sheet closes, each sticker put on lands on the case and each one taken off lifts away (`sticker_press`: the curve and the drawing of the moving sticker; `app_case_stickers::Press`, started by the sheet's Back against the stickers on it when it opened, which first takes a card turned from the box to its page back to the box (`App::card_back_to_box`, `Card::from_box`), ended by any button in `App::press` and `App::card_input`; the front under them is `case_stickers::on_front_but`, made once per press); only with `playful::on`. The cartridge inside takes its label from the front without them (`bare_front`); each bare source is retained while its decorated front is externally owned by a bounded front cache, the box or the launch animation, and released on pruning once those owners drop |
| Open cases (the games with a moment to continue; no switch since 0.1.12) | `src/frozen.rs` (`Mark` in a recent game's entry, `scan`, `at_launch`), `src/app_frozen.rs` (a thread after the start and each game, the launch's note, the spinner), `app_cabinet.rs` (`paint_ajar_game`), `media.rs` (`ajar_spine`); Android: `src/frozen_phone.rs`, [ANDROID-MVP.md](ANDROID-MVP.md#frozen-games-018) | Only packaging: the state, the normal `launch` and its resume stay as they are. A frozen game's launch skips the Cozy hold; `POCKET_SKIP_RESUME` and `standalone::skip_next_resume` leave out a state made for another file; pocket-core puts it into a free slot (`frozen_phone::set_aside_all`) |
| Companion | `room_props::Pet`, `settings::Settings::companion` | The app passes the selected pet to the Firefly shelf, console desk, charging clock and year in review. Shelf pictures are cached by pet and breath. Decorations controls visibility independently of the saved choice. `Pet::Off` (saved as `"off"`) hides only the pet: `Pet::visible` returns None, other props stay, and a caller that paints the choice directly gets a clear sprite. |
| Cozy extras (Settings → Look → Cozy extras, with Playful cases and Old-TV switch-on; Controls & sound's Case sounds, `Extra::home`) | `src/cozy_extras.rs` (`Extra`, `Extra::PAGE_ROWS`, `Extras` in `settings::Settings::extras`, the atomic `on`), `app_cozy_extras.rs` (the page, `App::switch_extra` for every row that switches one) | Each little touch reads its own switch where it is drawn or heard: `ui_sound::play_after` (`is_case_sound`), the launch env (`POCKET_LAUNCH_CRT`, `POCKET_LAUNCH_CRT_SILENT`), `paint_cabinet_tv`, `showcase::enabled` (TV plays the game: starts **off**, `Extras::tv_plays_game`; off, `showcase_step` starts no second player and `switch_extra` ends a running one), `case_stickers_of`, `app_shrink_wrap::sealed` (`App::play_evidence` combines recorded use, saves/states/RTC/memory cards and known progress; `play_evidence::Files` indexes each folder once on the startup library worker and refresh workers; the same evidence feeds labels and Curator's Played/Just Play/Today decisions. Sealed new games: the film made into a case's pictures where they are made, `sealed` in `CaseKey`; `shrink_wrap` shares up to 16 MiB of glare masks by outline, rim width, glare strength and the 19 band positions, so evicting a cover does not repeat the glare calculation; torn off at the first start, `GameMeta::unwrapped`; `game_box::BackPixels` caches the finished back including film until its content, pictures, scroll, type, palette or panel changes), `app_cabinet::printed_disc`, `app_connections::fill_connections`, the Curator list's Rediscover row, `app_case_knows::case_progress`/`case_art` (Progress from saves: off, they answer None before the reader thread is made, so the line on the box's back, beside Continue and on Where was I? is gone and no save or ROM is read), the playful animations (`playful::on`, read in `app_cabinet.rs` and `game_box.rs`; its start follows Animations until switched: `Extras::playful_animations` is None then). A switch is used at once (stickers and discs: `cases_look_changed` makes the cases' pictures again) and saved with the other settings; Reset settings starts from `Extras::default()` |
| The TV on the cabinet (Cabinet look) | `src/cabinet_tv.rs` (the template, the CRT look, `source`, the `cabinet-tv` thread `Loader`), `app_cabinet_tv.rs` (size, place, crossfade), `app_cabinet.rs` (`paint_cabinet` calls it before the cases out; `paint_out` keeps the case left of it) | The UI thread asks for the selected game's screen at the glass's size; the thread finds the picture (screenshot, the resume preview or kept frame, the cover, else the console), decodes it and puts the CRT look on it; only the newest wish is made when several wait. The last 12 screens are kept. Frames go on while one is being made or a crossfade (220 ms) runs (`CabinetUi::animating`); at rest the TV with its screen is one kept picture |
| Light by time of day and decorations (Shelf look, Cabinet) | `src/room_light.rs` (the day's light, the tint), `room_deco.rs` (milestones from `library_meta`, placing), `app_room_extras.rs` (reading them, the minute wake-up, the lamp's glow, the framed "100 %"), `app_cabinet.rs` (`paint_prop`, `paint_shelf_props`, the wood's caches) | No work per frame: the clock is read at most every 20 s, the library when its case stickers changed or every 20 s; a change of light or milestones makes the tinted wood and the Shelf look's tiles again once. While a Shelf or the Cabinet shows, one wake-up a minute (none with Motion off) asks for a frame only when something changed; its deadline is independent of the optional light cache, so Decorations alone never rescans the library per input or animation frame |
| Shelf props (Cozy extras → Shelf props, on; nothing shows until the player adds pictures) | `src/shelf_props.rs` (`<roms>/pocket-ui/shelf-props` first inside every configured games folder via `current_dirs`, including direct-storage Android ROMs roots, plus `/storage/pocket-ui/shelf-props` on Linux for SSH users, with silent fallback to `<roms>/shelf-props` beside `bios` and `<data>/shelf-props`; duplicate filenames keep the highest-priority folder's copy; symlinked `pocket-ui` or `shelf-props` folders and files refused with `O_NOFOLLOW` and pinned FD enumeration, bounded descriptor reads capped at 1 MiB, up to 8 PNG files, each at most 256 x 256 pixels, decoded with strict `png::Limits` and ignored text/iCCP chunks; the clear border trimmed so a prop stands on the board; whole-number scaling, `fit`; two per shelf, `for_shelf`), `app_room_extras.rs` (`App::shelf_user_props`, the pictures kept per size and read generation; `Room::key` makes the shelves' pictures again when a read changed the set), `app_cabinet.rs` (after the earned decorations in `prop_plan` and `paint_shelf_props`, placed by `room_deco::place`) | Read once on a thread after the first frame and again when the extra is switched on (`shelf_props::load_for_data_dir`, `UserEvent::ShelfProps`); never on the UI thread. Drawn into the cached shelf pictures, so no cost per frame |
| Trophies (Cozy extras → Trophies, off at the start) | `src/trophies.rs` (a cup per game from the kept RetroAchievements tallies: bronze, silver, gold; `Kept` reads a console's tally folder again only when it changed, and everything every 5 min; the consoles' plaques; a new cup's arrival painted on the cup's own pixel grid), `room_deco.rs` (`Earned::cups`), `room_props.rs` (`deco_for`: a console's cups after its bookend in the Shelf look, in place of the trophy and the framed "100 %"), `cabinet.rs` (`ShelfKey::Trophies`, `Shelf::sized`, `Cabinet::with_trophies`), `app_trophies.rs` (the Trophies shelf's items, cups and plaques, the arrival once per new or better cup, kept in `achievements/trophies-seen`) | The cups are read with the room's milestones (every 20 s, `App::room_earned`); a changed cup makes the Cabinet's shelves again. No frames at rest: the arrival animates for 2 s, then nothing; measured on the Brick: the Trophies shelf's own paint 0.33 ms (p50), an arrival frame 0.12 ms |
| Evening TV glow (Cabinet) | `src/tv_glow.rs` (darkness from the clock, the room dimmed, the glow as strips), `app_room_extras.rs` (`tv_dark`, `tv_lit`), `app_cabinet_tv.rs` (painted under the TV in `paint_cabinet_tv`) | After dark (`tv_glow::darkness`, with the room's lamp, quantised to eighths) while the cabinet's TV is on: the room's light a little dimmer (`tv_glow::dimmed`, part of the room's key, so the wood is tinted once) and the TV's warm light mixed onto the board, shelves and cases round it in at most 25 vertical strips (`Canvas::shade_rows`, each pixel once, at most `tv_glow::MAX` of 255), kept until the TV moves or the darkness steps; half on the light page; off: the picture without it. `tests/ritual_tv.rs` |
| The game box (SELECT in Game details) | `src/game_box.rs`, `game_card.rs`, `app_card.rs`, `app_cabinet.rs` | Left and Right turn the box. Up and Down scroll its back. B or SELECT closes the box without changing any settings. The front is the case's front made as the Shelf look makes its fronts (`stand_front` at the box's height), for a cartridge a cardboard box with the cover; the back's frame is a nine-slice PixelLab template (`assets/media/back`). While it turns, each face is painted to a scratch canvas and drawn in perspective, column by column, with the box's edge in its spine colour coming round between the faces (never a line; `tests/box_turn.rs`), so a turn is ~17 frames of one face; at rest one face is painted as any page. `--snapshot box:<system>:<name>[:<keys>]` (`r` turns, `d` scrolls; `POCKETUI_SNAPSHOT_FLIP_MS`) |
| 3D Box (SELECT / Manual & media › 3D Box) | `src/game_card/inspect.rs`, `box_spin.rs`, `app_box_spin.rs` (`paint_inspect`, `inspect_touch`), `app_card.rs` | Unified rotatable 3D box on the main screen of every handheld: `Mode::Inspect` holds the turn (`box_spin::Spin`) and optional 1-button fullscreen back reading view (`Y` = Full back via `BoxView`); left and right held turn it (`Spin::keys`, `KEY_SPEED`) and let go it runs out (`KEY_FRICTION_S`), up and down held tilt it, L1 and R1 step through front, spine and back, A shows the back or the front, Y toggles the fullscreen readable back (scrollable with D-pad/L1/R1/touch, R2 zoom on real box backs), B returns to the caller (`InspectOrigin`). Both screens use the scan directly as the back texture when available. Only generated backs depend on progress and screenshot pixels. With a scan and save progress, L2 opens a separate Save card in the reader, leaving the texture intact. A finger turns the 3D box as on the lower screen; a touch on the hint bar stays the bar's. Frames only while it moves (`about_to_wait`, `Spin::wake`). Moving on a panel larger than 640x480 it is mapped at half detail inside its sides (`box_spin::Detail::Half`), the frame it rests in whole. `--snapshot spin:<system>:<name>[:<moves>]` plays keys and touches (`App::spin_snapshot_moves`; tests/spin_the_box.rs), POCKETUI_BENCH_FRAMES times its frames |
| The case knows where you are (Progress from saves, a line read from the game's own battery save on the box's back, the card, beside Continue and on "Where was I?") | `src/case_knows.rs` (releases by ROM CRC or a DS game's header code, the saves' layouts and checks), `case_knows_read.rs` (which save, the cache `identify/case-knows.tsv`, the `case-knows` thread, the line in the interface's language), `app_case_knows.rs` (asked when painted, `UserEvent::CaseKnows`, stale at a game's end) | Asked by `App::case_line` from `describe` (Continue's meta line), `paint_card` (`CardData::progress`) and `where_was_i_at_launch`; the thread answers at the lowest priority and reads no ROM through while a game runs; nothing until the answer, nothing for a save that isn't sure. [CASE-KNOWS.md](CASE-KNOWS.md); `POCKETUI_SNAPSHOT_PROGRESS` |
| Launch animation (Settings → Look → Game start animation: Cozy / Quick, `settings::Animations`, default by look) | `src/app_cabinet.rs` (`launch_animation`, `paint_insert`), `cabinet.rs` (`insert_at`, `INSERT`, `IN_AT`), `ui_sound.rs` (`Sound::Insert`, `going_in`, `play_after`, `close_when_done`) | Called by `App::launch` just before the game's process is started (Cabinet and Shelf looks, only when the case is on screen): in Quick nothing waits for it; in Cozy (`cabinet::INSERT_COZY`, the case's and the medium's sounds, `motion::set_cozy` slows the other timed animations) a pocket-core game gets `POCKET_LAUNCH_HOLD_UNTIL` (`startup::HOLD_UNTIL`) and draws nothing, silently, until the fade has run or a button is pressed (`pocket_core.rs` `hold`). Its sounds are queued at A, each with how long to wait (`ui_sound::play_after`); the sound thread then closes its output once it has played, without giving back the quantum it lowered for a pocket-core game (pocket-core sets the same one; giving it back late could undo pocket-core's). Any button over the starting game skips it. Then, with Motion Full (`POCKET_LAUNCH_CRT`), pocket-core plays the old-TV power-on over the game's first 300 ms (`crt_on`: the picture squeezed into the lit part by `Renderer::set_squeeze`, `crt_on::picture`, the rest drawn by `Overlay::draw_solid` inside the picture's rectangle; a handheld's game gets `POCKET_LAUNCH_CRT=lcd`, its display lighting up without the tube or its sound; no wait, the game already runs; a button cuts it; hook name `crt-on`, where pocket-core plays `Sound::CrtOn` into the game's sound through its chime, at the UI sounds' volume). `--snapshot cabinet:<keys>:<ms>:<ms since A>`, `shelf:<system>:shelf:games:<row>` with `POCKETUI_SNAPSHOT_LAUNCH_MS` |
| Way back after Quit (Animations: Cozy, Motion Full) | `src/eject.rs`, `src/app_cabinet.rs` (`begin_eject`, `eject_tick`, `paint_eject`, `eject_input`, `skip_eject`) | `game_exited` keeps the pause menu's picture of a Quit (the whole screen as it showed the game, screen frame and black borders included, painted unchanged as the first picture so nothing jumps) and, once the shelf is made again and stands on the game, starts it: that picture switches off like an old TV (to a line and a dot that glows on, with Old-TV switch-off; it starts as dark as the pause menu showed it, `eject::PAUSE_FADE`, `paint_tv_off_from`, so the menu's going is never a flash) or a handheld's display goes dark, black lifts off the live shelf and the launch animation plays backwards (`insert` with its clock set back, the case following where the shelf paints it, a lid or tray opening first), then the case stands open as Continue waits. Cabinet, Shelf, Easy and Kids Mode use this same path. Nothing waits for it: the shelf takes input from its first frame; input cancellation precedes L2/R2 gesture handling. The case sound occurs after the medium is back inside; on the way out, the case's opening sounds when the case visibly opens (`insert_scene::cues`, tested on the painted frames). `tests/eject.rs`; `POCKETUI_SNAPSHOT_EJECT_*`. Android's handheld view runs this same code; the player is another process and leaves its last picture and where it stood in `last-picture.json` at Save & quit (`eject::LastPicture`, read in `src/android_handheld/files.rs`). |
| Save you can see (Animations: Cozy, Motion Full) | `src/save_fill.rs`, `src/app_save_media.rs` (`begin_save_fill`, `skip_save_fill`, `save_fill_tick`, `paint_save_fill_over`), `main.rs` (`menu_input`, `user_event`) | A on Save in pocket-core's own pause menu (slots; not RetroArch's one save nor a standalone emulator) sends `save <slot>` at once, as before, then keeps the menu up for `save_fill::LEN` (540 ms): the preview shows the new save (`menu.saved`) and stays as it is, a copy of that picture flies from it and shrinks straight into its slot's block (`save_fill::paint`; no frame has a black or dimmed preview, `the_preview_never_goes_black_or_dim_while_a_copy_flies`), the slot lifts and glows as it lands, and the `CardIn` click (queued at the press, due when the picture lands, quiet) plays. The menu's `saving` marks it; the game is resumed by `about_to_wait` when it has run, or by any button or touch (`user_event`, the press is used up, the queued click is dropped with `ui_sound::forget_waiting`). Nothing about it waits for the write. Android's player shows the same picture in the Handheld view's pause menu (`player.rs` `save_fill_tick`, `end_save_fill`; Cozy and Full from the view's settings) with the same `save_fill::paint`. Tests in `save_fill.rs` |
| A start that failed (Animations: Cozy, Motion Full) | `src/start_failed.rs`, `src/eject.rs` (`Way::failed`, `Failed`), `src/app_cabinet.rs` (`begin_failed_start`, `Ejecting::failed`, `eject_input`), `main.rs` (`game_exited`), `app_launch.rs` (`launch_poll`) | `game_exited` (a run that never started) and `launch_poll` (a missing or empty file) hand the way back the time the launch had run: inside the scene the medium comes back out from there, no black; later black lifts first. The case returns to the shelf, which `begin_failed_start` puts back on the game. The notice waits in `Ejecting::failed` and is shown, reworded by `start_failed::sentence`, when the way back is over or ended; the error sound is queued for that moment. A press that ends it is used up (`eject_input`), the power and volume keys go on. Cabinet and Shelf looks only (Easy has `big_shelf::failure`, Kids Mode its safe screen); elsewhere the notice stays as it was. Android: the launcher's start failure isn't wired to this yet. `eject.rs` tests, `start_failed.rs` tests |
| Hide or delete a game (the game card's last two rows, Delete from the card and Hide from the shelf; the web companion's Delete) | `src/game_files.rs`, `game_card.rs` (`RowKind::Delete`, `RowKind::Hide`, `Mode::Delete`), `web/api.rs` (`/api/game/delete`), `library_meta.rs` (`hidden`), `library.rs` (`without_hidden`, `load_shown`), `app_storage.rs` | Hidden is a flag in `library.json`. Every list is made from the game list without hidden games: `library_cache::start`/`rescan` and the web companion read it through `library::load_shown`, and hiding takes the game out of the list on screen at once (the same swap as a rescan, `library_rescanned`); the search, Curator, Favorites and the console pages are made from that list. The recent games (Home, the switcher, On start, the Look previews) skip hidden paths (`App::recent_visible`). Play history keeps counting the game. Delete works out the files on a thread (`game_files::plan`: a sheet's tracks, a playlist's discs, a folder game's folder; saves and states found by name) and deletes on a thread after the second A, never a system's folder (`game_files::delete`); saves and states only when asked ([user/library.md](user/library.md#hide-or-delete-a-game)). The system folder's `gamelist.xml` loses the game's entry and the media only it names (`gamelist::without_games`, written whole and renamed); Shelf space frees its place. Offered only where the game's folder can be written (`game_files::can_delete`: access + statvfs; not dArkOS's read-only view, not Android), refused while a game runs or in Kids mode (`App::delete_refused`) |
| Pick several games (Cozy extras on a game's card; the shelf marks games, START changes them together) | `src/app_pick.rs`, `game_card/details.rs` (`Action::PickSeveral`, offered while `CardData::pick_several`), `app_curator.rs` (`Page::Pick`, the sheet over the shelf), `library_meta.rs` (`set_status_many`, `set_hidden_many`, `add_sticker_many`), `favorites.rs` (`set` + `save_now`) | The marks are paths in memory (`App::pick`), never written. A press goes to `App::pick_press` before the look's own: A marks the game in front, B ends picking, START opens the sheet and disarms Settings' START tap, X, Y and R3 do nothing; the moves and SELECT go on to the shelf. Each look paints a tick where it painted a marked game (its touch rows; the Cabinet's drawn cases), the top line says "3 selected". Every action writes once for all games, puts everything back when the card refuses the write, and ends picking; a status sets no keepsake card. Hiding takes all games out of the list on screen in one swap (`App::games_left_the_list`). No delete for several games ([user/library.md](user/library.md#change-several-games-at-once)) |
| Speed guard | `src/trace.rs`, `app_trace.rs`, `scripts/latency.sh` | Trace lines from both programs, a benchmark with baselines ([LATENCY.md](LATENCY.md)) |
| The manual | `src/manual.rs` | `docs/user/*.md` compiled in, laid out per page, width, text size and language when it is first opened |
| Feature registry, How you like to play profiles, Tour (six basics and reading choice), "New in this version" | `src/features.rs`, `feature_previews.rs`, `setup.rs` (`Step::Play`, `Step::Cards`), `app_tour.rs` | One list (`features::FEATURES`) of every optional feature: its switch over a copy of the App's settings (`Switches`), what Simple and Enthusiast set, the version it came in, its card. A profile or card only changes that copy; `App::adopt_switches` uses and saves each switch as its Settings page does, so there is no state of the tour's own beyond `seen_version` and `tour_later` in settings.json. The Tour is separate: `features::BASICS`, six explained cards without a switch, then the registry’s Big text card with its settings choice. A card's preview is painted when the card is first shown and kept while the cards are open; at a normal start only `features::unseen` (two version strings) runs, after the first frame ([dev/tour.md](dev/tour.md#adding-a-feature-to-the-tour)) |

## Data on the device

| Path | Contents |
|---|---|
| `/storage/pocket-ui/` | `releases/<version>/` (binaries; same-version replacements use `<version>-install-N` without overwriting existing releases), `current`, `previous` and `known-good` links, the launcher, `es-fallback` (why the launcher opened EmulationStation by itself). Flat installs are copied and synced before their boot paths become links. [UPDATES.md](UPDATES.md), [Rescue path](#rescue-path) |
| `/storage/.config/pocket-ui/` | `settings.json`, `recents.json`, `favorites.json`, `library.json` (status, ratings, notes, stickers), `curator.json` (switches, smart shelves and their order), `search.json`, `performance.json`, `game-settings/`, `slots/`, `fallback.json`, `covers/`, `snaps/` and `titles/` (the collection's screenshots and title screens, `game_pictures.rs`), `identify/` (the games' checksums by path, size and mtime, and the No-Intro lists fetched for them, `rom_id.rs`; the discs' serials and the Redump lists, `disc_serial.rs`), `wikipedia/`, `store/`, `display.json`, `battery-history.bin`, `battery-games.json` (the battery per game), `port-cpu.json` (which ports keep a core busy), `play-log.bin` (play history, [HISTORY.md](HISTORY.md)), `crash.log`, `last-game.json` and `started-boot` (On start), `players.json` (remembered identities and player order), `controllers.json` (each controller's layout), `library-cache.json` (the game list of the last scan, for the first frame: [Start](#start)), `gamelist-cache.json` (what the EmulationStation gamelists said, per file and its size and mtime: not read before the first frame), `storage.json` (whether the low-space notice was shown), `web.json` and `web/browsers.json` (the web companion's switches; the paired browsers' token hashes and the CSRF key, folder 0700), fonts and frames added from the Store |
| `/storage/.config/pocket-ui/library-sync/<device>/` | Settings → Sync → Library data: each device's `library.json` (its curation, every value with time and device) and `history.json` (every session it knows), the Syncthing folder "Pocket library data"; a device writes only its own folder ([SYNC-CURATION.md](SYNC-CURATION.md)) |
| `/storage/roms/backup/pocket-ui/<date>/` | Backups of pocket-ui's settings and library notes, Settings → System → Backup & reset ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#backup--reset)) |
| `/storage/roms/backup/pocket-ui-saves/<date>/` | Backups of saves and states, the same page ([SYSTEM-PAGES.md](SYSTEM-PAGES.md#saves)) |
| `/storage/.config/pocket-ui/retroachievements.json`, `achievements/`, `retroachievements-rocknix.sha256` | The RetroAchievements sign-in key (0600, never the password), and per game the tally, the set kept for offline play, badges and unlocks waiting to be sent; the SHA-256 of each token handed to ROCKNIX's emulators until a sign-out took it back ([HOST.md](HOST.md#retroachievements-srcachievements)) |
| `/storage/roms/pocket-ui/` | Tidy PC/Mac-visible non-ROM folder on the games partition: `updates/` (offline update zips, primary search location in `src/update/card.rs`), `reports/` (Settings → Help & tools → About → Report a problem: `report-<date>-<time>.zip` with versions, logs, settings and emulators for a bug report, private details replaced first, symlink-pinned creation in `src/report.rs`, written on a thread of its own by `app_report.rs`; [troubleshooting.md](user/troubleshooting.md#report-a-problem)), and `shelf-props/` (player PNG figurines, primary location in `src/shelf_props.rs`). Legacy root locations remain supported as silent fallbacks |
| `/storage/roms/<system>/` | Games, and battery saves (`.srm`, `.sav`) and cartridge clocks (`.rtc`) in the format RetroArch uses |
| `/storage/roms/savestates/<system>/` | Save states and their previews, named after the game's file name alone. Two games of a system with one file name share them: a start loads the moment only if that game wrote it last (`frozen::shared_moment_is_own`), says so otherwise (`frozen::SHARED`), and deleting one takes no states (`game_files::Places::shared`). Other emulators and frontends live with the same |
| `/var/log/pocket-ui.log` | The log (in RAM). pocket-core writes into it too |
| `/storage/.config/pocket-ui/logs/` | The same log, `kernel.log`, `sensors.log`, `net.log` (the journal of NetworkManager, iwd and tailscaled from one `journalctl -f` child, plus the names of the saved connections and of iwd's known networks at the start and on change, never file contents, secrets blanked: `src/net_log.rs`) and `shutdown.log` (written by pocket-ui itself at each power off or restart: the RTC alarm's disarm and readback, the command and its end, fsynced per entry, 128 KB per boot, `src/shutdown_log.rs`) on the card, three boots, 5 MB per file, fsynced every few seconds: written by `pocket-logd` (`pocket-core --log-daemon`, started by the launcher), `src/logs.rs`. A boot without `clean-exit` is reported in `crash.log` at the next start. The logger writes it when it is stopped; pocket-ui writes it too, fsynced, right before every power off or restart command (`auto_off::disarm_before_power_off`, the switch-off after sleeping included; a failed command removes it) and on dArkOS when it leaves for EmulationStation: dArkOS and the Brick's own card start no logger (`logs::mark_clean`) |

## Display

The Mini V2's panel is 1080 x 1240 portrait; sway rotates it to **1240 x 1080 landscape** (about 8:7). The whole
UI is drawn at the window's size, which is that on the panel. Games keep their own aspect ratio, scaled by a whole
number where possible ([HOST.md](HOST.md)). The panel is AMOLED, so the UI background is true black.

On a TV through USB-C (DisplayPort alt mode) the window is the TV's mode, 1920 x 1080 in TV mode: the pages lay out
wider at the same type size, pocket-core scales games to 1080 lines. ROCKNIX moves the workspace and darkens the
panel; pocket-ui's `display-out` thread follows sway's output events and repairs what ROCKNIX left out
([DISPLAY-OUT.md](DISPLAY-OUT.md)).

## Other parts

| Topic | Document |
|---|---|
| Volume, brightness, quick settings, time zone, the date and time set by hand, Bluetooth pairing | [SYSTEM-CONTROLS.md](SYSTEM-CONTROLS.md) |
| Sleep and the power key | [SLEEP.md](SLEEP.md) |
| Playing on a TV through USB-C | [DISPLAY-OUT.md](DISPLAY-OUT.md) |
| Updates and the bootloader guard | [UPDATES.md](UPDATES.md) |
| The Store | [STORE.md](STORE.md) |
| Tools, Wi-Fi's saved networks and country, PC streaming pairing, Backup & reset | [SYSTEM-PAGES.md](SYSTEM-PAGES.md) |
| File sharing and SSH | [SECURITY-HARDENING.md](SECURITY-HARDENING.md) |
| The web companion: protocol, endpoints, threat model | [WEB-COMPANION.md](WEB-COMPANION.md) |
| Starting from the SD card next to Android | [INSTALL-DUAL-BOOT.md](INSTALL-DUAL-BOOT.md) |
| Look of the shelf | [DESIGN.md](DESIGN.md) |
| RetroAchievements (rcheevos in pocket-core) | [HOST.md](HOST.md#retroachievements-srcachievements) |

## Background

### Why not port the community Brick launcher

The community launcher of the TrimUI Brick (a fork of an older minimal launcher, C + SDL2 + GLES2) is the user-experience reference: one flat list, few settings,
instant resume, a small menu, game-time tracking. It was not ported, for three reasons:

- That launcher runs games only through its own libretro frontend. The standalone emulators ROCKNIX ships for the
  Snapdragon 865 (Dolphin, PPSSPP, Flycast, ARMSX2 and others) cannot run under it.
- ROCKNIX already has one launch interface for all of its emulators (`runemu.sh`). Building on it gives low-end and
  high-end systems one interface.
- That launcher is licensed under PolyForm Noncommercial 1.0. Writing the interface from the ideas, with no code or
  assets taken over, keeps the licence of this project open.

### What ROCKNIX already provides

Checked against the ROCKNIX source and the 20261001 image.

| Layer | ROCKNIX component |
|---|---|
| Display | Mainline DRM (`msm`, freedreno), panel `ch13726a,rpminiv2` |
| GPU API | Mesa freedreno (OpenGL ES) and turnip (Vulkan) |
| Compositor | sway (wlroots), kiosk configuration |
| Input | libinput and InputPlumber, which turns the gamepad into virtual devices |
| Frontend | `essway.service` runs `/usr/bin/start_es.sh`, which starts EmulationStation |
| Game launch | `/usr/bin/runemu.sh <rom> -P<platform> --core=<core> --emulator=<emulator>`, in a `systemd-run --scope` under `games.slice` |
| Per-system settings | `get_setting` and `setsettings.sh` write RetroArch's append config at each launch |

### Language and drawing

pocket-ui is written in Rust and cross-built from a computer. It draws its own interface (hand-drawn, with a
pre-rasterised font) into a Wayland surface through `winit` and `softbuffer`; pocket-core uses OpenGL ES through
`glutin`. Input is read straight from evdev. There is no widget toolkit. The cold start target is a first frame in
well under 300 ms; since the start work moved off the UI thread, pocket-ui's own first frame comes about 10 ms after
`main` in the virtual device and about 40 ms on the Mini V2 ([dev/start-time.md](dev/start-time.md#start-time)).

The interface's words are English in the code and German, Spanish, Brazilian Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese or Japanese on request (Settings → System → Language, `src/i18n.rs`): the text
painter (`src/text.rs`) looks each string up by its English wording in a table compiled into both programs
(`assets/i18n/de.tsv`, `es.tsv`, `pt.tsv`, `fr.tsv`, `it.tsv`, `ko.tsv`, `zh.tsv`, `vi.tsv`, `ja.tsv`) and paints the translation, so the pages themselves know nothing of it. The choice is one field
of `settings.json`; until it is made, the system language EmulationStation set (`system.language`, which the launcher
passes on as `LANG`) decides. What `Text::fit` and `Text::wrap` give back is translated already and is painted as it is (`i18n::Cache::is_translated`): a second look-up of it would run every pattern of the table over it. See [dev/translations.md](dev/translations.md#translations). `App::set_language` also drops Cabinet/Shelf spines, fronts, row/tile pictures and look previews. Manual layout keys include the language; box backs and Easy information already do. `tests/sealed_saves.rs` compares warm language changes against cold renders.

Game/system name components explicitly use `Text::literal`, `card_name`/`draw_name` and
`title_block::name_layout`/`name_layout_in`. A title line carries its literal identity through
measurement and drawing, so wrapped/truncated fragments never enter word-level translation.
This also covers metadata names encountered before library loading has learned them.

The text size works the same way (Settings → Look → Text size, `src/type_scale.rs`): the pages ask for the
design's sizes and the text painter paints, measures, fits and wraps each at the size of the setting, with its glyph
cache keyed by the size painted; the pages take their row heights and line steps from the same module, so a page with
Medium or Large text has taller rows and fewer of them. Normal is the design to the pixel. The value is per thread (the UI
thread paints), one field of `settings.json`; safe mode reads that field alone, and pocket-core does not scale its
overlay. Long Settings lists such as Sleep & power use the shared footer and a window of whole rows, so increasing the text size scrolls the list before a row reaches the hint bar. Sleep & power reserves up to eight footer lines on a short Brick screen for its screen-off note and selected explanation. See [DESIGN.md](DESIGN.md#text-size).


SM8550 experimental device profiles (`device.rs`: Pocket 6/TOP-DPAD, Nova and the Odin 2 family, [DEVICES.md](DEVICES.md))
reuse the existing layouts. `sleep_settings` normalises their buttons/timers and `sleep` keeps every path at
screen off, with an optional dark-time power-off and no RTC alarm. `power::set_fan`, `fan_curve::Engine` and
`hand_back`, plus launcher recovery, leave SM8550 PWM and thermal trips to ROCKNIX. CPU policies are discovered.

Odin 2 Mini/Portal use Xbox menu defaults (saved choices win); safe mode follows the device labels.
`pad::linux` also reads InputPlumber keyboard HOME/BACK aliases; paddle support is not claimed with the plain ds5 target.

### Small-panel UI frames

With `POCKETUI_PAINT=scaled` (and in safe mode) `frame::Presenter::draw_scaled` paints into `scaled_layout::ScaledFrame`'s reusable logical buffer on outputs up to
720 px tall and narrower than 1024 (1280×720 is native), then area-reduces into the physical softbuffer surface. Native large frames paint directly into the
surface. Only existing redraw requests invoke this work. Layout measurements, animation buffers and touch HitMaps
use logical dimensions (`App::screen_size`); normalised touch events are mapped into that same space. Snapshots and
safe mode share the scaler. Core video and core pointer coordinates remain physical. Details: [DESIGN.md](DESIGN.md#small-panel-presentation).
A 640x480, 720x480 or 720x720 panel is painted without the logical buffer (the default; `POCKETUI_PAINT=scaled` and safe mode
keep the logical buffer and its reduction): the `Canvas` keeps the logical coordinates and divides by 2 as it paints into the
surface (`gfx::Canvas::screen`; [dev/native-paint.md](dev/native-paint.md)).

## Android feasibility branch (2026-10-28)

The separate [Android spike](../android/README.md) shares the CPU Canvas, fonts, palette, image decoding, i18n and
shelf item model through source inclusion. Its NativeActivity entry and small Java bridge own the Android window
lifecycle, legacy ROM-folder selection and RetroArch intents. It does not start `src/main.rs`, ROCKNIX services or
pocket-core. `TextSize` is isolated in `src/text_size.rs` and re-exported through settings without a desktop API change.
The locale fallback skips system.cfg on Android; the Android entry sets the actual language from Java's Locale.

The `src/platform/` seam owns OS I/O at the existing call boundaries. Cover/picture/ROM metadata transport calls
`platform::http`; the Linux adapter retains the previous curl process arguments, timeouts and fallback.

## Android launcher and in-app player

Linux and Android share signed update data and verification in `update/channel.rs` and
`signed_data.rs`, and Settings update actions in `update_page.rs`. Android's handheld view requests
that channel off the UI thread (`android/handheld/app_android.rs`); `UpdateInstaller.java` streams through a Wi-Fi Network, verifies the
APK identity/current signers and owns PackageInstaller sessions and result callbacks. Android closes
the app after installation; the user opens it again. A version-matched cache marker supplies the
one-time “Updated to …” confirmation, without a background activity launch or extra permissions.
The Android UI routes Play and Just Play through the same update guard: channel lookups never block
a launch; only an active APK download, validation, permission or installation redirects to Updates.
The channel and release preparation are documented in [UPDATE-CHANNEL.md](UPDATE-CHANNEL.md#android-apk-channel).

pocket-ui for Android has one view: `HandheldActivity` (`android/handheld`, libpocket_handheld.so) runs the Linux app
(`src/main.rs` with `linux_modules.rs`, the `handheld` feature) over `PocketBase`, the Java side's Android I/O that the
Rust side calls by name (`platform::android::strings`); the old launcher name `.PocketActivity` is an alias of it in the
manifest. Until 0.9 a second, touch-first view (the Mobile view, `android/src`, libpocket_android.so) stood beside it;
it was removed. `src/lib.rs` selects `linux_modules.rs`, or `android_modules.rs` for the player's library
(android/player, no `handheld` feature). The Android entry depends on the normal shared
library; `platform/` supplies Android SAF/JNI, HTTPS/system queries and AAudio. `library_names.rs` and
`look_settings.rs` hold shared pure rules/values, re-exported by Linux. `button_layout_model.rs` likewise holds the printed layout used by both targets; Linux `button_layout.rs` re-exports its type and owns physical menu remapping and device defaults. The complete composition, supported subset,
intent table and build/emulator scripts are documented in [ANDROID-MVP.md](ANDROID-MVP.md) and
[the Android build guide](../android/README.md). The older feasibility section above records the original spike.

`platform/android_audio_timing.rs` validates scheduled sound lead independently of the backend:
confirmed local Fast outputs fall back to Written−Read when a presentation estimate contradicts
their small buffer and actual queue. The software handoff is counted once. `AudioRoute.java`
matches the opened stream's device ID; Bluetooth/USB/unknown routes keep their presentation delay.
Raw timestamp traces remain diagnostic data. See the acoustic cue procedure in the Android guide.

`PlayerActivity` runs in a private `:player` process with a separate native library (no winit). It owns an EGL/GLES 3 surface and keeps all `libretro::Core` calls on its GL thread. It shares Linux's SRAM/RTC, slot/resume and option code. `android/player/src/player_video.rs` retains the bootstrap picture until a newer core picture arrives, preferring the picture after resume; `player_graphics.rs` composites the native-size image and touch overlay. `audio.rs` is the common queue/resampler/rate controller; `platform/` selects ALSA/Pulse or AAudio. Android feeds AAudio's data callback through `platform/android_pcm.rs`, a bounded atomic stereo handoff; the callback never locks or waits. The native launcher copies classic SAF cartridges on a worker into private files keyed by document identity, then starts the private player Activity. Heavy cores use an isolated shared EGL context. The compositor samples their GPU textures with GLES fences, and reads pixels on demand for paused or saved pictures. GLES 3.1 is requested for YabaSanshiro. The 17-core bundle includes Flycast and YabaSanshiro as experimental systems. SAF BIOS discovery and atomic private installation are shared by PlayStation, Saturn and Dreamcast; disc dependencies are staged on the content worker. Platform-specific screenshot hints also come from `platform/`, preserving the Linux button instructions. The player runs Linux's low-battery guard on its own thread (`player_battery.rs`: 5 % warns in the pill, 2 % saves and goes back to the shelf, [SLEEP.md](SLEEP.md)). A game from the Handheld view that can't start goes back at once and the shelf says why in its notice (`save_trouble::report_start_failed`, `player-start-error`); the Handheld view's "Read your games" is a sheet of its own (`app_android_files.rs`), and the app's start shows pocket-splash's picture ([BOOT-SPLASH.md](BOOT-SPLASH.md#on-android)). Android details and its remaining limits are in the linked guide.

`android/player/src/player_touch.rs` paints the actual player pad from `play_cards`' console tables; host tests execute that painter so its visible buttons and hit areas cannot diverge from the console's button names.



The optional Brick standalone profile routes its additional software systems through
`brick_profile::additional_core`; the route is compiled only with `brick` and enabled only for the
standalone Brick. Its pinned cross-builds, card folders and loader checks are described in
[TRIMUI-BRICK-CORES.md](TRIMUI-BRICK-CORES.md).

The private `brick` feature also owns the streaming extractor (`untar/brick.rs`) and card
installer (`update/brick.rs`). Standard builds keep the original implementations and embedded
assets; see compile-time isolation for ownership and verification.
### Android player refresh

Both player targets apply `state_policy` through `Core::apply_state_policy`: `core_states_vary` for
the bounded raw-state reader exceptions, `core_pads_short_states` (Flycast, PPSSPP) for cores whose
reported state size is an upper bound. Android Easy remains a presentation over the existing selection
and launch path. Just Play uses the shared Curator policy, with session history and
case stickers refreshed from Android preferences; it offers bundled players only.
The Android GLES compositor and Linux player share the Picture shader.

Android 0.2 adds `android/player/src/play_cards.rs` (Android pad/touch labels over the shared
controls-card model, a bounded continuous crop of a frozen frame, scrollable card text).
`src/android_player_tests.rs` compiles it and the player's painters into the host library tests.
`play_cards::experimental` also owns the Android qualification label for N64, PSP and DS;
the player's Controls card shows it without changing core selection or saves.
`where_was_i` is shared with Android; its Linux-only play-log lookup stays at the caller
boundary. `type_scale` accepts a separate system font factor. The player retains the
shared HoldToggle state machine and clears it on pause, load or controller change; per-game
choices stay private to Android. Java owns gesture recognition, insets and InputManager
notifications; all core work stays on the GL thread. [Android 0.2](ANDROID-MVP.md#android-02)
records the preferences and lifecycle boundaries.
`AppDrawer.java` lists Android's MAIN/LAUNCHER apps for the handheld view's Android games (visibility by a `<queries>`
intent, no QUERY_ALL_PACKAGES; `android_games`, [Android apps](ANDROID-MVP.md#android-apps)).

### Exit save receipt

After its exit save pocket-core reads the battery save and the auto state back from the card (`fsutil::verify_on_card`;
the state's temporary file before it replaces the one before, `fsutil::write_verified`) and leaves one line in `/tmp/pocket-core.exit` (`exit_receipt`): its process group, saved or
failed (with why), and whether it kept the game. pocket-ui's power off sends `quit confirm` and switches off only with a
`saved` receipt; a failed save keeps the game paused and the pause menu asks, a game gone without a receipt keeps the
handheld on with a note ([SLEEP.md](SLEEP.md)). `quit relaunch` asks the same before the game starts again with core options that
only a start applies (`core_reload`): it also keeps the game when there is no moment to come back to (Hardcore, a core without
save states). Empty battery, heat and the switch-off after sleeping still go on.

### PPSSPP exit-save timeout

`exit_guard::Progress` covers the whole player lifetime, before core loading through teardown. The FIFO reader
records Pause/Quit independently; SIGTERM is observed by the watcher. An unhandled request expires after 2 s (PPSSPP) or
5 s (other cores) while frames run, after 20 s while the main thread is busy starting, loading or saving a state;
once the exit has begun, only its own limits apply. PPSSPP without progress ends after 25 seconds, other cores after 120 seconds. A frame waiting for the display (`Progress::display`, the swap) is no stall: with the output switched off (SM8550 screen off, light sleep) it waits until the output is on again, and the clocks start again after it. The terminal callback retains existing
moments, repairs a successfully loaded crash retry with a no-clobber rename, and exits without core destructors;
a one-second hard stop also bounds recovery I/O. Continue still takes its input before the core loads it: a load that
crashes or hangs counts against the moment like a crash (tried once more, then Load only), never a crash at every start.
`emu_choice::game_default` routes Jeanne d'Arc to standalone PPSSPP below explicit runner choices: ROCKNIX's
libretro/system-FFmpeg build hangs in movie demuxing on this title. See [HOST.md](HOST.md#stalled-player-recovery).

`exit_guard::CoreCalls` additionally times serialization during a PPSSPP exit save only. After 20 seconds,
its watcher holds the call-completion lock, puts a moment this session captured itself under Continue's name and
exits with `_exit`; a late serialization cannot proceed into file writes. Disk writes are outside
this serialization timer; the whole-session progress guard above still bounds a stall. Standalone emulators retain their existing limits.
`moments::Rescue::promote` considers only what this session's core handed over (`moments::Captures`: slots, Before load,
Earlier), newest first, read through the file that was open since the capture and compared with its checksum. A refused,
kept or foreign moment is never one of them, whatever its name or time. One attempt to save has one permit
(`moments::Desk`), taken at the last moment by the writer or by the watcher, so a watcher never acts inside a running
publication. A promoted copy keeps its source's time. It is an older recovery point, not a capture of the quit moment.
`Core::resume` still checks battery-save contents.

What happens to a session's moments (`src/moments.rs`, both players): the mark `<auto>.held` is on the card before Auto
gets the name `.taken`, and that before a core sees the state; without the mark nothing is loaded and the launcher asks
(`Outcome::Unprotected`). A new Auto is written under a private name (`.pui-...`), read back and renamed to a name that is
free. An older moment is emptied only when this process proved its content and the newer one's, with both synced; every
other file goes to a `.kept<n>` name. Previous quit is read before the core's first frame, so that a later change of the
file is noticed. A game's moments have one lock for all processes (`moments::outside::lock`, `flock` on a file below
`<data>/copy-busy`): the player takes it before its first look and holds it until its process ends, also when the launcher is
started again meanwhile. It is one lock per game, whichever core, patch or spelling of the name (`outside::lock_key`), and it
covers the battery save as well: everything that writes, replaces or deletes a game's saves or states takes it first (RomM,
Pocket Sync, the save history and its replay after a power cut, saves backups and migration bundles, uploads, sync
conflicts, "Delete from the card", the storage clean-up, the cap of the Earlier states). A memory card of a whole console has none.
Whatever comes from elsewhere looks first, downloads beside its place, takes the lock, and goes in only when what lies there
is what the look, or the player's choice, saw (`outside::Lay`, `outside::bring_with`). Except for RomM, which makes it Previous quit, the Continue that
lay there goes to a kept name first: a power cut between the two moves leaves it there, where Load lists it. `src/resume_gate.rs` answers whether a core has booted far enough to be handed a moment or asked for one.

`game_profiles::resolve` (compiled from `assets/data/game-profiles/*.toml` into `src/game_profiles_data.rs`) fills
device-tier and per-game compatibility recommendations for known N64 headers/titles and PSP serials/filenames on both
Linux and Android; explicit user `opt.*` choices always win, while curated profiles override imported RetroArch
underlay options and survive Restore defaults.
On Android the Dreamcast values also go in under the pinned Flycast's own `reicast_*` names (`OptionLayers::for_android`).
`assets/data/host-paced-options.tsv` names the options that change the pace the player keeps itself, with their neutral
values: `core_options::retroarch_ignored` drops them from RetroArch's files, and the generator refuses any other value in
a tier and any value in a game's profile. A player's own choice still counts.
The generator also refuses an N64 Low rule that turns framebuffer emulation off without
setting 320x240 (GLideN64 ignores the native resolution factor then and draws at 640x480).
Readbacks are skipped by default for Wild Arms XF and Crisis Core; this workaround still needs
on-device correctness checks. Android's native player does not use the pocket-core watcher; its pinned PPSSPP 2.0.2
drains its graphics commands itself when it pauses. A ROCKNIX core of an older version keeps its own pause protocol; a
pocket-ui update alone cannot change it.

The Brick's F1/F2 are global system shortcuts (`brick-keys.json`), outside the controller permutation and the game's
16-button RetroPad mapping. Controls directs players to Lights & buttons; pressing an F key during Controller setup
ends capture with that explanation and preserves the layout. See [F-key assignment scope](TRIMUI-BRICK-HW.md#f1f2-assignment-scope).
The mute-slider choice is in the same settings directory: the launcher exports that path for both volume restore and
the hardware watcher, migrating a legacy top-level choice only when the current settings file is absent.

### Standalone Brick Bluetooth

With the `brick` feature and standalone profile, `RealHw` controls `brick-bluetooth` through the
card's systemctl stand-in. The existing Bluetooth worker/page uses the firmware BlueZ client via
`brick-bluetoothctl`; a persistent default agent serves pairing, and key data is archived on the
card rather than in firmware. Default ROCKNIX behavior is unchanged. Details and the controller-only
audio limitation: [TRIMUI-BRICK-BLUETOOTH.md](TRIMUI-BRICK-BLUETOOTH.md).

Slow pocket-core loads signal the UI after three seconds (`startup::LoadWatch`); `app_loading` paints “Loading the game…” until the load finishes. The due timer requests a frame before advancing its next wake.

A phone game's (J2ME) first start on ROCKNIX loads Java before RetroArch starts (`j2me_java`): `queue_launch` decides it from two file looks (the ROCKNIX script is there, `/storage/jdk/bin/java` is not), the launch worker downloads (curl, the Store's limits), checks Azul's SHA-256, unpacks with `tar` and renames the finished folder into place; `app_loading` paints its progress at once and B stops it (`java_press`). A failure or stop ends the start as a failed one with the reason in the notice. ROCKNIX's `freej2me.sh` then finds the folder filled and skips its own download.


## Audio observations

`Audio::set_frame_timing` shares a cadence minimum between writer prefill/resume and the producer's rate
controller: time-paced sources such as PAL 50 Hz on a 60 Hz display use at least the longer 48 ms queue.
Startup and resume use `restart_frames`: the effective target plus one regular delivery. The writer's
after-push threshold then matches the controller's before-push reference, including the longer PAL/cycle
path (68 ms after a PAL push for the requested 48 ms target). Queue diagnostics retain all drops,
separate losses before first playback from later losses, and expose minimum playing fill and startup wait time.
The producer feeds a large opening packet in bounded pieces and waits for writer progress instead of discarding
its prefix during stream linking. This continues through the first playing pop until the selected route
and current reserve fit, including a 48-to-20-ms startup route change. Device silence is primed immediately before real PCM, after the queue is ready.
Two paced writes distinguish steady output from an initial blocking link followed by fast buffer filling.
The Brick marks playback inactive while its PCM stream is held closed. A wake preserves queued PCM and
uses the same bounded producer backpressure until the replacement stream has primed and resumed with a fade.
Its native PCM finishes the pause fade and stops its hardware clock while the menu is open, then resumes
from the prepared stream with the same fade-in and game buffers. Pulse and Bluetooth keep streaming silence.
Brick screen-off requests a closed-PCM acknowledgement before the LCD transition, bounded to 150 ms;
the screen still turns off on timeout. The core uses the existing pause pipe for that acknowledgement.
Emulation cannot overflow the old active queue while ALSA is still opening.
A closed or unresponsive output latches a stall after the first timeout, discards queued and later PCM
immediately, and counts the loss. Only a successful completed sink write clears the stall; recovery refills
with fresh PCM and fades in. Pause/resume and route changes cannot restart the per-frame wait.
Empty output from a repeated display picture never invokes the overflow trim. Optional latency trace events
record audio pushes, writer pops, pauses and missing frames; audio path describes the regressions.

`audio_diagnostics.rs` holds cumulative backend counters shared across stream reopens; the output adapter records
accepted frames, write timing, silent ALSA recovery/EPIPE, negotiated PCM parameters and signed delay/avail samples.
`audio_gaps.rs` observes the longest continuous playing-PCM shortage, separating the first twenty seconds of playing output from later shortages; a valid prefix or intentional pause ends a burst. The Android diagnostic log exposes these measurements, total missing frames and the last startup shortage position, rather than treating the sum of unrelated deficits as one gap.
`audio_startup.rs` requests a 132 ms cold-start reserve only for the Saturn candidate; N64 and Dreamcast request none. N64's former 352 ms reserve retained over 380 ms during continuous music, so ordinary latency takes priority over startup supply gaps. Saturn's 132 ms candidate returned by 20 seconds in Bomberman and Sega Rally. Release uses stereo intervals at least 50 ms long with peak at most 32/32768 (below -60 dBFS), 5 ms guards and a 5 ms crossfade; short intervals can return part of a reserve without prematurely re-enabling ordinary pitch control. A continuous score without quiet uses the bounded one-cent fallback. Live diagnostics expose removed peak, splice step and the playing-output frame at full latency return. Full-game qualification still governs whether a core may retain its reserve.
`audio.rs` keeps queue phases separate: startup polling, server-prefill silence, intentional pause silence, resume
refill silence and playing starvation. `audio_pw_stats.rs` samples only PID-owned playback nodes on a background
worker, checks node identity before/after the profiler output and retains unavailability/gaps explicitly. Its
bounded shutdown never starts a helper on the calling thread. Diagnostics do not change the resampler or the
queue/ring targets. `Audio::diagnostics()` exposes live snapshots; teardown writes one JSON session summary.


The common resampler bounds filter width independently of the sample clock, including ClownMDEmu's 223721 Hz PSG rate.
The audio path prepares its downsampling table per core rate with headroom for the smoothed
±0.5 % controller; ordinary pushes only advance a continuous read position. ARM64 evaluates the filter with NEON.
On Linux H700 selects quantum 1024 and the cycle ring/queue (64/48 ms on H700), including the first stream open.
Other Linux profiles retain quantum 256; Android retains its own stream policy. A late frame drains the valid
stereo prefix before padding the missing tail. Both silence-frame and missing-frame counters count that actual tail.

Update transport (`src/update.rs`): signed alternate sources, per-source 30-second no-growth and five-minute total limits; strict full-file SHA-256 after every attempt. `src/update/download_tests.rs` exercises blocked, redirecting, stalled, truncated and corrupt servers with real curl. See [UPDATES.md](UPDATES.md#bounded-downloads-and-alternate-sources-03).

Standalone card assets: `src/update/brick_assets.rs` hashes immutable installed components, downloads every missing component into RAM before card writes, and reuses unchanged files with a durable rename/recovery manifest. `src/update/brick_delta.rs` extends that to the app tarball itself: folders that are byte for byte what the running `app/` holds, and big unchanged files, are renamed into `app.new/` (`move:` manifest lines) instead of unpacked (`untar::unpack_file_throttled_skipping`). `src/update/brick_io.rs` caps RAM downloads and shares a 2 MiB/s, 256 KiB/fsync bulk-write budget between update extraction, web/phone transfers and save backup/restore; their worker threads use idle I/O priority. The fixed Brick boot script recovers interrupted moves and rollback before launching an app. Before UI startup, `pocket-ui --brick-seed-data SOURCE DESTINATION [RELEASE]` (`src/update/brick_seed.rs`) compares bundled engine data by content and atomically replaces only changed files through the same write budget. It invalidates the BIOS release marker before writes, so rollback repairs partial new data; unrelated player BIOS files stay untouched. The optional release marker is published by the same descriptor-relative helper with an exclusive temporary and atomic rename, refusing symlinks. `scripts/brick-update-pack.py` prepares immutable packages; `scripts/test-brick-update-pack.py` covers stable reuse and hosting-size refusal.

The H700 hardware-volume worker (`h700_volume::Keeper`, owned by the UI lifetime) follows system volume/mute
and the headphone jack after the first frame. PipeWire applies its system curve through Line Out and the software
residual. The speaker DAC targets raw 63 at every nonzero level. At 0% while a game, app or tool runs
(`game_running`), a read-back Line Out mute keeps the codec powered so RetroArch can drain its audio queue
instead of hanging N64; on the shelf 0% powers the speaker route off, so no menu stream wakes the amplifier. External edits are
respected and only owned, unchanged controls are restored on exit. See H700-VOLUME.md.

The worker ramps DAC changes through a persistent ALSA control handle. Over a pocket-core game it also hands the
level it reads after a volume key to pocket-core's OSD pill (`key_activity_shown`), the one the brightness uses, so
there is no extra OSD polling or hidden-shelf redraw. Standalone games get ROCKNIX's compact volume and brightness
notification instead. Battery retains the
normal game CPU policy, and the menu/idle governors still restore. The owner-operated OSD A/B uses
`POCKETUI_H700_VOLUME_OSD=1`.

The diagnostic report redactor (`report::mac_at`) recognizes ASCII address syntax on bytes, without slicing a
UTF-8 string at a fixed byte lookahead. Its other text spans end at matched ASCII delimiters or character boundaries.
Game search caps its folded UTF-8 names at a character boundary before storing u16 offsets (`search::Index::build`).
The first start handles a saved-network menu's Back before stage-level Back, and the Add games viewport reserves a
previous row only when more than one row is visible (`setup`). Read-only fan values keep their selection but offer
neither change arrows nor arrow touch targets (`app_perf_fan`).
Saved-network switching first scans on its worker when another SSID is connected; a successful scan missing a
non-hidden target returns the existing out-of-range error before `wifi_activation::prepare` may disconnect.
Hidden targets and inconclusive scans retain normal NetworkManager activation. This preflight protects the
out-of-range case; a single Wi-Fi station still changes association when switching to a reachable target.
The pause painter decides Load's inactive colour from the load targets, independently of the current row's preview.

The launch animation in `insert_rig` and `insert_scene` keeps a front and a rear cartridge face.
`system_art::GbaModel`, saved as `settings.json`'s `gba_model`, selects the optional SP picture through
`system_art::picture_id` for every console-art reader, without changing the canonical ROM system.
A console sold under regional names is one shelf (`region_pairs`): `library::join_region_pairs` puts the games of
`genesis` and `megadrive-japan` on the `megadrive` entry and keeps each other entry as a `library::Part` (its id, folders,
emulators and default). A game's own system is its folder's: `System::for_game` hands the start (`queue_launch`,
`resolve_runner`, Runs on, `--emulator-routes`, which answers per folder as before) the part's facts, and
`region_pairs::own_system` (folders learned in `library::learn_names`) keys covers, pictures, frames, states, cheats,
achievements and the web companion's saves by it, so `covers/genesis/` and `savestates/genesis/` stay valid. Lookups by a
stored id (Recent, Favourites, a frozen game) go through `region_pairs::same_shelf`. The shown name (`System::fullname`,
`system_names::short`) is `settings.json`'s `console_names` or the start by language and time zone; a change renames the
shelves at once and reads the list again for its order. The cache format is 4 for it.
Settings → Look → Cozy extras clears fitted console, case and cabinet-TV caches when switching.
A console's other colours (`system_art::COLOURS`: Advance Milky Blue, Pink and Arctic White, Advance SP Flame Red (its own
list under the `gba-sp` picture id), Game Boy Color Dandelion and Teal, N64 Ice Blue, Jungle Green, Fire Orange, Watermelon
Red and Grape Purple, GameCube Jet Black, Spice Orange, Platinum and Pearl White, DS Red; pictures in
`assets/systems/colours/`, insert-scene pictures in `assets/media/rig/<picture id>-<colour>/`: `base.png` and the layers
the console has, N64 `over.png`, GameCube `top.png` and `under.png`, SP `over.png`, `top.png` and `under.png`; the
original's `rig.json`) are
chosen on the console page with Left/Right (`console_page::Out::Colour`, `app_console`), kept per picture id as
`settings.json`'s `console_colours`, and read by `system_art::get` and `insert_rig::files` like the GBA model: every
console-art reader shows them, `console_look_changed` clears the caches. A colour that does not exist is the original.
The SP rig has a separate opening clamshell and a bottom slot: the lid stays open while the cartridge
turns label-down and travels from below. Quick uses the same physical slot on its shorter clock.
Front-view GB/GBC/GBA and DS turn the label away before entering their rear slot.
`media::game_back` decodes the photographed rear shell once on the first launch frame;
subsequent frames map the cached pictures. See [DESIGN.md](DESIGN.md) and
[the rear-shell sources and licences](../assets/media/game/REAR-SOURCES.md).


Android's SAF listing also feeds `document_art::Index`: a per-grant read-only index over shared folder conventions
and tolerant gamelist parsing. Covers are resolved before network caches, decoded on the existing media worker,
and bounded before bitmap allocation. Exact-game CHT sidecars use the shared cheat parser with private identity
stores and direct core calls. Android's moment transaction keeps Before load durable before entering the core;
a failed rollback blocks every save (including core Drop) until a verified Load, or an explicit return to library.
Retro palette preferences and three-line selected-title bands belong to both Android native processes.
TrimUI board differences live in `brick_profile::Board`: Brick Pro reuses the Brick screen and Smart Pro analog input. Its identity is checked before framebuffer width; input requires verified plain-Brick identity before enabling the legacy F-key aliases; capability bitmaps alone are identical. See [TRIMUI-BRICK-PRO.md](TRIMUI-BRICK-PRO.md).

## Optional cheat data

On TrimUI, Settings → Games → Box art & downloads manages the optional cheat database through `cheat_data.rs`; `extras_page.rs`
paints the existing page as Settings rows. The pause menu uses the same explicit Get row. Opening the page checks
local data on a worker; A gives consent to download. The signed app carries a size/SHA-256/URL description;
`update/cheats.rs` reuses the updater's checked resumable transfer. Its explicit replacement path keeps an older
pack active until the new file is checked and durably renamed. Hash comparison for update offers, free-space reads
and removal run on workers. Removal touches only known optional pack files and their hash-named checkpoints;
per-game switches and custom database folders are retained. `cheat_download.rs` reloads on each pause-menu visit,
exposes progress/retry rows and preserves old app packs before update replacement.
The same Extras row painter projects TrimUI PortMaster's runtime status, progress and numeric capacity check.
X and a confirming A call its preserving removal helper on a worker; the UI never reads the card or runs a helper
to paint a row. Games and their data remain available after the next explicit Get.
The downloaded pack and hash-named partials live beside persistent update state at
`<card>/storage/pocket-ui/cheats/`; app/card archives omit them. Existing ROCKNIX databases still work offline.
The Linux UI status line projects the optional worker phase and bytes from memory independently of app updates;
Android keeps its same-game sidecars and does not include the Linux downloader.

Optional workers share `optional_data::lock(&update::Cancel)`. A cancelled queued worker leaves without acquiring the
writer; a running one keeps it until its cancellation checkpoint is complete. Starter pack uses the same checked
RAM transfer and paced checkpoint sequence on TrimUI before checking/extracting a pinned game and publishing its ROM.
The legacy noninteractive starter installer retains its existing transport and cleanup contract.
The Brick keeps `Device::screen_off_only`; its own card sleeps all the same (`Sleep::never_suspends`): from idle after Sleep after
(on battery, nothing under way: `Sleep::card_hold`), and its power button's Short press can be Sleep
(`sleep.json` `power_button`, `Sleep::power_sleeps`): the deep-sleep worker saves, pocket-core closes its sound stream
(`Audio::hold`), `systemctl suspend` runs `brick-suspend` (radios down, `mem`, tried again while the kernel is busy, the radios back in the background), and the
wake opens the pause menu with the game still paused. A failed suspend after a press restores the screen and reports that the Brick
is still on. `start.sh` keeps kernel lines off the serial console (sound xruns).
See TRIMUI-BRICK-SLEEP.md.

Brick release evidence uses the production input decoder (`examples/brick_keys.rs`) with the device's own evdev descriptor;
synthetic edges never enter the kernel input node. `scripts/brick/journey.py --phase lights` visits the F-key rows, saves
new choices, runs the decoder against that file and an older card without one, then checks idle lights and wake restoration.
The private `owner-watch.c` dead-man restores on physical input without needing Wi-Fi; the host observer also cancels the run.
See the 0.4 evidence.

Android chooses the shared heavy audio reserve with `audio::needs_jitter_reserve` for N64, PSP and DS,
on initial open and after audio focus returns. The callback/endpoint policy stays separate.

Android DS pointer sampling lives in `platform/android_pointer.rs`: a short complete touch survives
until one emulation tick, then releases. Player lifecycle resets clear both held and pending input.

Android periodic Earlier captures keep `retro_serialize` on the core/EGL thread and log its
cost separately from size query/buffer allocation (`save_state_with_serialize_time`); the capture log reports both.
`platform/android_earlier.rs` moves the owned state and an `Arc` of the immutable
frame to one worker: pixel copying, PNG encoding and durable state/preview writes run there.
At most one capture is active and one newer capture waits; a newer waiting capture replaces the old
one. Quit finishes an active write and discards pending Earlier work (the newer Continue state is
saved separately). A worker failure preserves the previous state file and is logged; there is no synchronous
fallback in play. The Linux player already uses `timeline::Writer` and the serialize cost guard,
which defers expensive captures to a quiet pause.

Android PPSSPP resources are pinned alongside the core: `build-cores.py` records tracked `assets/` files by
relative path, size and hash. Since 0.5.x PSP is in the APK again: `package-cores.py` packs them as
`assets/system/PPSSPP`, `apk_audit.py` checks each against its hash, and the player's `SystemAssets` copies them to
`files/bios/PPSSPP` before `Core::load`. A PSP downloaded with an older APK (`files/android-cores/ppsspp`) is removed at
start (`android_cores::retire_bundled`). Corresponding sources retain the original assets.
The package contains no games or console BIOS. Signature, archive and individual asset checks precede startup.

The experimental SM4450 Classic Rev Q profile uses 1240 × 1080 with touch and no sticks.
`device::rocknix_cooling` leaves its fan to ROCKNIX independently of suspend support.
Its 20261101 family image keeps the official EFI KERNEL, separate DTBs and BLS entry
(internal eMMC disabled in the Classic DT),
requires an existing SM4450 ABL and removes ABL payloads; see [SD images](SD-IMAGE.md#sm4450-classic-beta).

Android optional cores reuse `store.rs` and `untar.rs`; `android_cores.rs` adds the Android package schema and private
destinations. `signed_data.rs` owns the shared Ed25519 trust anchor and SHA-256 helpers for packages and APK updates.
The launcher owns selection/consent and one background job; Java owns Wi-Fi-bound HTTPS and partial files keyed by
signed package SHA. PPSSPP reads its verified package's system folder; saves remain under the existing game identity.
The APK packaging split is in `scripts/android/package-cores.py` ([store details](STORE.md#android-core-packages)).

Android SAF single-file loading uses a per-document seek/reopen probe in `GameDirect.java`, then a read-only descriptor
opened by `:player` itself. `platform/android_content.rs` holds an original-basename symlink to the descriptor for the
entire core lifetime; the launcher makes separate aliases while checking Continue. Large-document CRC metadata preserves
the existing frozen-state identity and is cached by source size, modification/change time, device/inode identity and samples. Successful direct starts discard obsolete
ROM copies while preserving the save directories. Disc sets/parent-dependent CHD, unchecked cores and incompatible providers retain the
worker copy path and log their reason. See [Direct documents](ANDROID-MVP.md#direct-documents).
