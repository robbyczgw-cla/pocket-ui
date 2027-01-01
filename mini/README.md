# pocket-ui mini

A cozy, self-contained 8.6 MB retro game shelf and built-in player for the **Miyoo Mini**, **Mini v4**, **Mini Plus** and
**Mini Flip**, running on [Allium](https://github.com/goweiwen/Allium) and OnionOS with **zero flashing**.

Unzip the release package at the root of your microSD card next to `Roms/` and open **Apps > pocket-ui mini**. Your
system partition and boot setup stay untouched unless you opt in to Home screen mode inside Settings.

`mini/` is its own Rust crate sharing `pocket-ui`'s library (`pocket-ui = { path = ".." }`): the case painter, pixel-art
insert scenes, save-progress case backs, stickers, sounds, translations and box art matching.

## Highlights

- **Zero flashing, easy removal:** installs as a standard app (`Apps/pocket-ui mini.pak/` and `App/pocket-ui-mini/`).
  New installs start with the built-in player enabled, using the libretro cores already on your card, or you can launch
  games through Allium or OnionOS at any time.
- **Dual-core ARMv7 NEON Pixel Transparency at locked 60 fps (no 3D GPU):** the Miyoo Mini's SigmaStar SSD202D has no
  3D GPU, only two Cortex-A7 cores with 32 KiB L1 data cache each and a shared 256 KiB L2 cache. To bring reflective
  handheld LCD shading to Game Boy, Game Boy Color and Game Boy Advance at a steady 60 fps, `src/core_video.rs` uses
  zero-LUT ARMv7 NEON RGB565 unpacking, an L1-resident 64 x 64 matte-paper grain tile (4 KiB), zero-allocation row
  blitting, and splits every frame across both CPU cores straight into the rotated framebuffer page. Game Boy and Game
  Boy Color (Gambatte) and Game Boy Advance (gpSP, in both Integer and Aspect scaling) hold 60 fps on the Mini Flip.
  Pixel Transparency is inspired by and adapted from [PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541)
  by **SkyWalker541** (MIT License; see [NOTICE.md](NOTICE.md)).

## Using Pixel Transparency

In a Game Boy, Game Boy Color or Game Boy Advance game, press MENU in the built-in player.
Select **Look** and press Left or Right to preview **Pixel Transparency** live behind the menu, then press B to keep
playing. Look and Picture stay remembered per system without overwriting your defaults in Settings > Games & player.
You can also press R on Home to change **Default look** (other systems fall back to LCD when Pixel Transparency is the
default).

For Game Boy Advance, Pixel Transparency applies warmer handheld screen colours and requests the CPU's highest allowed
clock during play to keep frame pacing steady with gpSP. Pausing or quitting restores the previous CPU setting.

## Build and test

### Run the host test suite

From the `mini/` directory on Linux or macOS (standard Rust toolchain plus a host C compiler for the mock libretro core
in `src/core/testdata/mock_core.c`):

```sh
cd mini
cargo test
```

### Build for the Miyoo Mini family (ARMv7 Cortex-A7, glibc 2.28)

Prerequisites: `rustup target add armv7-unknown-linux-gnueabihf`, `cargo-zigbuild` and `zig` on `PATH`.

```sh
cd mini
./build.sh
```

`build.sh` compiles the release binary for `armv7-unknown-linux-gnueabihf.2.28` with `-C target-cpu=cortex-a7
-C target-feature=+neon,+vfp4` and verifies via `readelf` that NEON attributes are present. Pass `--no-default-features`
to omit Shelf space and the crate view.

To package the installable microSD card ZIP (`Apps/pocket-ui mini.pak/` and `App/pocket-ui-mini/`):

```sh
cd mini
./pak/make-dist.sh
```

## Features

- **Screens:** 750 x 560 on the Mini Flip and the Mini v4 (a 752-wide mode too), 640 x 480 on the Mini Plus. The layout
  is drawn for 750 x 560 and scaled to the screen at start; text is drawn at its own size, never scaled as a picture.
- **Looks:** Retro (Departure Mono) or Barlow letters; Cocoa, Olive, Famicom, Light, Rose, Berry, Lagoon, Honey or Firefly
  colours (Settings, `src/settings.rs`;
  every text colour at least 4.5:1 on what it sits on). A settings file with the earlier Dark comes back as Cocoa.
- **Box art:** the card's own `Imgs/<rom>.png|jpg` first, then `.pocket-mini/covers/<system>/`. With Wi-Fi on, games
  without a picture get one from the libretro thumbnail collection (`src/boxart.rs`, Settings > Box art). With Wi-Fi
  off, or on a handheld without Wi-Fi (the Mini v4), nothing goes online and the online rows are not shown.
  Settings > pocket-ui covers only (off by default, there without Wi-Fi too) passes over `Imgs/`: only `.pocket-mini/covers/` shows,
  and games that had just an `Imgs/` picture get a cover fetched. Pictures in `spines/` stay.
- **Spines:** the card's own `Roms/<SYSTEM>/spines/<rom>.png|jpg` first, then `.pocket-mini/boxsides/<system>/` (where
  the big pocket-ui keeps ScreenScraper's), else the painted spine. With Wi-Fi on, ScreenScraper brings real spines and
  the covers the libretro collection lacks (`src/scraper.rs`, the library's `screenscraper` client and rules, HTTPS
  through `ureq`). The account is optional: `.pocket-mini/screenscraper.json` or the big pocket-ui's login file.
- **Home screen** (`src/home.rs`, `pak/home/allium-launcher.sh`): on Allium, **Settings > System & updates > Start at
  power on** keeps Allium's launcher as `allium-launcher.allium` and puts the wrapper in its place (switching back to
  Allium restores the original file). alliumd starts it at power on and after every game; it starts the app's
  `launch.sh`, or Allium's own launcher once after Exit to Allium (MENU on Home, then the menu's last row), after two
  starts that did not come up, when the app is gone, when MENU is held at the start, or with `pocket-mini-off.txt` in
  the card's top folder. On OnionOS, pocket-ui mini stays a plain app in OnionOS's Apps (`App/pocket-ui-mini/` handing
  over to `Apps/pocket-ui mini.pak/`) with no boot-hook changes; choose **MENU > Exit to OnionOS** to return.
- **Allium's themes** (`src/theme.rs`, `pak/theme/pocket-ui <Colours>/`): one per Settings > Colours choice (pocket-ui
  Cocoa, Olive, Famicom, Light, Rose, Berry, Lagoon, Honey, Firefly), in the same colours. With the home screen on, Allium's menus take the one of the
  colours in use, and the next one when the colours change. Allium v1.0.2 keeps the chosen theme's bare name in
  `.allium/state/theme` (no file: its own "Allium") and reads `Themes/<name>/stylesheet.json` each time a menu opens;
  a theme's font is looked for in its own folder first, so each carries Departure Mono. The theme is copied into
  `Themes/`, the name Allium had (or that it had none) kept once in `.pocket-mini/allium-theme.kept|none` (never one
  of ours), and given back with the home screen off (a theme picked in Allium meanwhile stays). Departure Mono at 42
  and 28: Allium sizes fonts by ascent minus descent (700 units), and the font's pixel is 50 units, so only multiples
  of 14 sit on its pixel grid (every glyph pixel fully on or off, checked by rendering).
- **Built-in player** (`src/core/`, `src/core_video.rs`, `src/core_registry.rs`, `src/core_rewind.rs`, Settings > Games & player > Built-in player, On for a new install, a settings file from an older version keeps its choice): the game plays in
  this same program, started again in the shelf's place as `pocket-mini --play --core … --rom …` (`exec`: the same
  process, the shelf's memory gone) and the shelf again in its place when the game ends; the same on Allium (app and
  home screen) and OnionOS. Core discovery (`core_registry`) checks `$POCKET_MINI_CORES_DIR`, `.allium/cores/`, and
  `RetroArch/.retroarch/cores/` with Allium and OnionOS overrides, Cortex-A7 60 FPS core option defaults (layered with
  RetroArch `.opt` overrides), and BIOS checks in `BIOS/`. Software cores only (`dlopen`; a core asking for OpenGL is
  refused). The built-in player uses private battery and slot folders under
  `.pocket-mini/games-v2/<id>/`. The ID hashes the relative ROM path, library and save profile.
  A shared filename cannot establish ownership, even with matching sizes and a unique title on the shelf.
  Only the system launcher writes its shared files. Mini never adopts those files automatically.
  Before the first private save, A copies a compatible RetroArch save and clock, X starts the system launcher and B cancels.
  The two files are hashed before confirmation, while copying and before publication. In a folder shared by several
  cores, mini checks that both players use the same core file. The system launcher has its own paths, independent
  of `POCKET_MINI_CORES_DIR`. Mini checks every core named by an OnionOS launcher for old saves and slots.
  If several cores are possible and mini cannot rule out old progress, it stops before starting a new game.
  Shared states and the matching old scene in `resume/auto.json` stay on the card.
  If there is no battery or clock file, Y starts fresh and remembers the choice for this private profile.
  Battery and clock changes share a replay journal under the player lock. The journal binds the original profile
  to a private folder so replay can finish after a move. If the game or core can no longer be verified, mini rolls
  back an interrupted restore in that folder. A slot sidecar covers the previous state and thumbnail until commit.
  `POCKET_MINI_DATA` accepts nested folders on the SD card. For external data, exit, copy the folder to a new location
  on the card, set its full path in `config.sh` and restart. Keep the original until the move is verified.
  The starter reads this setting before it checks the update journal in the data folder.
  The three private scenes use an atomic manifest in `resume-v5/cards.json` with state, battery and clock checksums.
  MENU (let go alone) opens
  the pause menu in the shelf's look (Continue, Save and Load state, Picture: Aspect, Integer or Full, Look: Clean,
  Sharp, LCD, LCD + GBA on GBA, Pixel Transparency on the Game Boy family, Scanlines, Fast-forward Off, 2x, 3x, Brightness, Restart, Back to the shelf). MENU + L2 rewinds
  smoothly within a 3 MiB cap (`MicroRewind`, off for states over 512 KiB), and MENU + R2 turns fast forward on and
  off. Sound runs through the UI sounds' player process and ways (`sound::Stream`). Anything it cannot play (no
  RetroArch core for the console, its file missing, missing required BIOS, OpenGL, a game the core refuses) starts the
  system's way, as with the player off.
- **Way back from a game** (`ui::Screen::Eject`, 420 ms): playing.json at start means a game just ended; its case
  rises from the lower edge, the shelf comes up from black and the case glides into the header, the game chosen. Only
  the header's case is drawn for it (no console pictures); any button ends it.
- **Wi-Fi list** (`src/wifi_ui.rs`): opening the page reads saved networks, cached results and link status in the
  background. A connected handheld scans only when you press Y. A disconnected one scans as soon as the page opens.
- **Wi-Fi switch** (`src/net.rs`, Settings > Wi-Fi, only on handhelds with Wi-Fi): the way Allium's own Settings >
  Wi-Fi does it (allium-launcher's `WiFiSettings::set_wifi`, v1.0.2): the `wifi` field of `.allium/state/wifi.json`
  (the rest of the file kept), then Allium's `scripts/wifi-off.sh` (wpa_supplicant and DHCP stopped, `wlan0` down, the
  chip powered off with `/customer/app/axp_test wifioff`) or `wifi-on.sh`, and Allium's SSH, Telnet and FTP scripts
  as it runs them. Without `wifi.json` (Wi-Fi never set up in Allium) nothing is switched.
- **Battery** (`src/battery.rs`): left of the clock, read every 30 s on its own thread as Allium reads it: a kernel
  battery's `capacity` if there is one, `axp_test`'s JSON on the Flip and the Plus (Allium's 100 ms limit), the SAR
  ADC with Allium's table on the Mini v4. Nothing known: only the clock.
- **Continue** (`src/cards.rs`): A plays the latest game. Up and Down on Home's Continue go through the three games
  played last, each with the picture of where it was left (only the chosen one made and held, `continue_pic`) and its
  "Where was I?" line (the latest game's after two weeks away). Press X for Scenes. Games in the system history can
  appear on Continue before mini has saved any scenes. SELECT in pause opens the other games. The built-in player
  uses private 128 x 96 RGB565 previews. Games launched by the system can show the screenshot from the system
  index. Y in the reader pins up to 512 bytes for Y in pause.
- **Menu** (MENU on Home, `ui::MenuItem`): Continue, Back to the shelf, Settings, Device, Setup guide, and Exit to
  Allium or OnionOS (only with that menu on the card; the app ends only when this row is chosen). MENU held while the
  app starts still opens Allium's list at once. **Device** gathers battery, storage, Wi-Fi, light, the clock's format,
  sleep and updates, only what the handheld and its system support (`settings::device_rows`).
- **Setup guide** (`ui::SETUP_PAGES`): on a card never set up, three short pages (language and look, companion,
  built-in player with examples from `core_registry::RECOMMENDED_BUILTIN`). The last page explains how to pause
  and which launcher uses your original save. START skips the guide.
  A settings file from before the guide counts as done. It explains Allium's home screen, never switches it on.
- **A game that does not start** (`ui::StartHelp`): the reason on the screen at once, with what the Game check finds
  missing (`gamecheck`) and which way can still play it.
- **Just Play** (`src/justplay.rs`): a book with a die on Home (and SELECT on Home) shows a picked game on its card; A
  plays it, Right picks another. The three games played last and the ones shown since it was asked wait while there are
  others; never the same twice in a row.
- **Search** (Y on Home): a picker of letters and figures, every game with them in its name (names starting with them
  first, then a word starting with them), L and R for one system; the games found are a shelf of their own
  (`Shelf::Found`), so A plays and X opens the card. L and R on a system's shelf jump by first letters.
- **The card** (X): R puts the Completed stamp on and off (`src/marks.rs`, `.pocket-mini/completed.json`; a seal on
  the spine, a word in the shelf's line); L reads the player's notes (`.pocket-mini/notes/<SYSTEM>/<game>.txt|md`) and
  the game's guides, found where Allium's own list finds them (`src/guides.rs`: `Roms/.../Guides/`), read up to 192 KB,
  Markdown's marks taken off. The same guides go into Allium's game info, so its in-game Guide has them. The time in
  all is Allium's own count (`allium.db`'s `play_time`) when it is the larger.
- **Where was I?** (`src/whereami.rs`): one line per game (at most 120 characters) for the next time, typed on the
  on-screen keyboard (`pocket_ui::keyboard`) with Up on the card or X in the pause menu, shown on the card and in the
  pause menu ("Next: …"). Kept in `.pocket-mini/where/<path under Roms/>.txt` (the whole path with the extension, so
  two games of one name never share it), written through a temporary file and a rename. The notes L reads are other
  files and never touched.
- **Header** (`ui::App::header_lines`): the text over the shelf ends above the tallest case that can stand under it,
  lifted, less a clear gap; what does not fit goes last first (the knows line, the second line about the game, the
  title's second line), so the line about the game is always whole (`tests::a_two_line_title…`).
- **Settings:** one scrolling page in four sections (Look, Games, System, About). Text size: Large is one pixel of
  Departure Mono more (sharp only on whole pixels: 28 to 42, 42 to 56), a third more in Barlow; the clock and the
  button bar keep their size. Allium's own switches (`src/system.rs`): Brightness on the backlight's PWM as Allium
  writes it, set again at the first start after power on unless Allium's MENU + Up/Down changed it since; Clock as
  Allium's NTP switch (`wifi.json`'s `ntp`, `scripts/ntp-sync.sh`); Sleep after in Allium's `power.json` (from the next
  start, as in Allium). Look & sound > Clock: the time on 24 or 12 hours (`settings.json`'s `clock`, `"12h"` as in the
  big pocket-ui) in the header and the pause menu. About: version, free space, memory.
- **OnionOS** (`src/os.rs`, `launch::Onion`): an Onion card (`.tmp_update/onionVersion/` or its `runtime.sh`) starts a
  game the way OnionOS's own apps do (`Emu/<SYSTEM>/launch.sh` through `.tmp_update/cmd_to_run.sh`); the zip's
  `App/pocket-ui-mini/` hands over to the one program in `Apps/pocket-ui mini.pak/`. Allium's switches are not shown.
- **Sounds** (`src/sound.rs`): a player process of their own tries libpadsp (Allium's and Onion's way to the
  audioserver) first, then the sound device directly, then stays quiet; a player that fails or dies takes only itself.
- **RomM** (`src/romm.rs`, Settings > RomM, only with Wi-Fi up and `.pocket-mini/romm.json`:
  `{"server": "...", "token": "..."}` or `"user"`/`"password"` for HTTP Basic; a pairing of the big pocket-ui in
  `.pocket-mini/romm/` works too). Once per start: the list (platforms of the card's folders, 50 games a page, no
  descriptions kept), then private saves without a separate clock through the big pocket-ui's sync (`romm_saves::sync_game_report`: RomM's
  `autosave` slot, the agreed version per game, played apart: the newer wins, the other kept; a game's extra files such as
  patches and manuals are never taken for its save, and a save RomM holds in another slot or from another emulator is
  counted and named on the page, never passed off as in step). When the save here and RomM's need a choice, nothing of
  the game syncs and the page names it: the mini has no page to choose on. A game counts as RomM's
  only when its file has RomM's size and MD5. A save is replaced only after it went to `<save>.romm-local.bak`; RomM's version
  that ours replaced is kept as `<save>.romm.bak`. Network requests release the player lock. The sync checks the profile and clock again before installing a save. The page lists the
  server's games not on the card; A downloads one with the big pocket-ui's download (free space first, a `.part` in
  `Roms/<SYSTEM>/.pocket-ui-romm/`, resumed after a break, one rename that never replaces a file). Wi-Fi off, the Mini
  v4 or no `romm.json`: no request at all.
- **Pocket Sync** (`src/pocket_sync.rs`, `src/pocket_sync_ui.rs`, Settings > Connections > Pocket Sync, only with
  Wi-Fi up): a client of the big pocket-ui's own Pocket Sync service on pocket-ui OS or pocket-ui for Android, never a
  service itself. Pairing with the six digits the other handheld shows (Pocket Sync, Pair a Pocket there), then A on a
  recently played game syncs its battery save, signed with the shared key, matched, versioned and planned by the
  library's `pocket_sync` exactly as between two big handhelds. Played on both: the player chooses this handheld's save,
  the other's, or both kept (nothing replaced). A save here is replaced only after a copy went to
  `Saves/CurrentProfile/sync-backups/<date>/` (written whole, synced, read back), and only while it is still the version
  planned with. Game Boy, GBC, GBA, NES and SNES saves up to 1 MiB; games with a clock file, saves of another size and
  games RomM keeps in step are left out. Nothing runs before A and nothing stays after the page closes; connect and
  read timeouts and a deadline per sync; a game start closes the sync's gate. The other handheld lists the mini as
  "not reachable" between syncs (the mini only asks, it never listens).
- **Boot logo:** Allium v1.0.2 has no picture on the card for the boot: its boot script only clears the screen
  (`show -c`), and the logo the handheld shows at power on is in the device's flash (the boot loader's own partition).
  Changing that means writing the flash, which can leave a handheld that does not start, so pocket-ui mini does not do
  it. Its warm look starts with its own first picture.
- **Page flips** (`src/fb.rs`): on the Mini's "MStar FB0" the pan itself waits for the vertical blank and the page
  changes there, so the pan alone is the flip (one blank per frame; a wait before or after it made every flip two
  blanks long). Elsewhere the pan, then `FBIO_WAITFORVSYNC`, on by itself when the panel answers the wait.
  `POCKET_MINI_VSYNC=auto` (default), `pan`, `after`, `before` or `0`; the log's `vsync:` line says how long a pan took.
- **The built-in player's picture** (`src/core_video.rs`, `Framebuffer::present_rows`): each look makes its rows
  (a source row scaled across once, cached, then one NEON blend or gain per screen row) and every row goes straight
  into the hidden page, turned: no full-size canvas in between, and only the game's rectangle is written per frame.
  `pocket-mini bench --video [--legacy] [--fb /dev/fb0]` times all five looks (the device's page off screen, never
  shown).
- **Only what changed goes out** (`src/tiles.rs`, `send` in `src/main.rs`): the picture is cut into 32 x 16 tiles with
  a hash each; of the band a shelf move redrew, only the tiles that differ from the frame before are written to the
  framebuffer (other pages go out as painted: hashing a whole repainted page cost as much as sending it). The insert scene (`src/insert.rs`, `Settled`) uses the same hashes once the card is dimmed: it puts the card back
  only under the tiles the scene stood in and sends only the tiles that moved. Pixel for pixel the screen stays the
  frame painted whole (`ui::tests::the_insert_scene_on_the_screen_is_every_frame_painted_whole_while_sending_only_what_changed`,
  `shelf_moves_and_card_turns_on_the_screen_are_the_frames_painted_whole_sending_less`). Measure with
  `pocket-mini bench` (shelf moves) and `pocket-mini bench --insert --per-frame` (paint and send per frame).
- **Looks of 0.7.5** (`src/parity.rs`): a grained wood board per colour set, Retro pixel chrome (cut corners, key
  shadows, a pixel cursor; Barlow stays rounded), region, favourite and completed badges on the card, the lived-in shelf
  (Settings > Look, `pocket_ui::lived_in`, off by default), the console page (X on a system's book on Home, or
  Settings > Games > Console looks; decoded when opened and dropped when left) and the TV warm up after a home
  console's start. L2 and R2 jump between system shelves; Up and Down on a system shelf filter it (All, Favourites,
  Completed, Unplayed). A filtered or lived-in shelf is painted and sent whole; the screen stays the frame painted
  whole in every look (`shelf_looks_filters_and_jumps_on_the_screen_are_the_frames_painted_whole`).
- **Build** (Cortex-A7, glibc 2.28): `mini/build.sh` (`cargo zigbuild --release --target armv7-unknown-linux-gnueabihf.2.28`;
  `.cargo/config.toml` adds NEON/VFPv4). Without `--features`/with `--no-default-features`: no Shelf space/crate.
- **Package:** `pak/make-dist.sh` makes the app zip: `Apps/pocket-ui mini.pak/` (program, `launch.sh`, `config.json`,
  `config-example.sh`) and `App/pocket-ui-mini/` (OnionOS's entry, with `full_resolution` so OnionOS gives it the Mini
  v4's 752 x 560 instead of a stretched 640 x 480). Unzip both folders into the card's top folder. Before removal on Allium,
  set Start at power on back to Allium. Delete only the two app folders. Keep `.pocket-mini/` for saves, save
  states and settings. Updating leaves your `config.sh`, data and covers in place.
- **After a game started from the Apps** (Allium's or OnionOS's), the system's own menu comes back, not the shelf; the
  next start lands on that game's shelf but adds no play time (`session_secs`: only a start right after the game, by
  the home screen, counts the time since the game began).
- **Updates:** a signed list (`update.rs`, `pak/make-update.py`), only changed files, swapped with a journal;
  mini saves a copy of each file it replaces before switching to the new files. Both the starter and the program
  stay in place until their replacements are ready. At power on, the home wrapper lets `launch.sh` try recovery
  even if the program is missing. If recovery fails, Allium opens instead. Without Wi-Fi:
  `pocket-ui-mini-update-*.zip` in the card's top folder.
- **Allium's index:** a game Allium does not know yet gets its row as Allium's own list writes it (`alliumdb.rs`), so
  the in-game menu, play time and resume work from the first start.

## Licence and credits

Copyright (C) 2026 Robby Czesany. Licensed under the [GNU General Public License, version 2 or later](../LICENSE)
(`GPL-2.0-or-later`), matching `pocket-ui`. No games, ROMs, BIOS files or libretro core binaries are included.

Third-party notices, including the MIT credit for **SkyWalker541** ([PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541))
and font licences, are in [NOTICE.md](NOTICE.md) and [../NOTICE.md](../NOTICE.md). See [CHANGELOG.md](CHANGELOG.md)
for release history.
