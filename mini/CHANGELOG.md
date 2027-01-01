# Changelog: pocket-ui mini

pocket-ui mini for the Miyoo Mini family (Allium). The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [1.1.0] - 2026-12-30

### Highlights

- Added a **pocket-ui covers only** switch in **Settings > Games & player** (off by default) to show pocket-ui covers instead of the images in `Imgs/`, while leaving `Imgs/` untouched and keeping custom spines in `spines/`; with Wi-Fi and Box art on, games that only had an image in `Imgs/` also fetch a cover.
- Added console logos on the system books in **Home**, downloaded from ScreenScraper over Wi-Fi and cached on the SD card (directly with your own ScreenScraper account, or during a run that also looks up game art without one).
- Added save progress on the back of the case for six more Game Boy Advance releases: *Sonic Advance* (USA), *Sonic Advance 2* (USA), *Wario Land 4* (USA, Europe), *Kingdom Hearts: Chain of Memories* (USA), *Castlevania: Circle of the Moon* (USA), and *Pokémon Pinball: Ruby & Sapphire* (USA).

### Fixes & polish

- Fixed: `.gb` games placed in `Roms/GBC/` now appear on the Game Boy Color shelf and launch from there.
- Fixed: leaving or switching games when memory is too low to write a resume point now prompts instead of silently dropping the last moment, keeping the previous resume point intact.
- Fixed: a damaged or large interlaced cover image no longer closes the app and shows a placeholder instead.
- Fixed: on Allium, turning off **Start at power on** now keeps the backed-up start file if reading fails or an Allium update was interrupted.
- Fixed: the RomM page now shows why a server could not be reached ("Server not found. Try its IP address" or "Untrusted certificate. Check the clock").
- Fixed: The RomM page tells you how many games have two different saves. It shows the first title it knows, with a count of the rest. You’ll need to check the saves in RomM because the Mini can’t choose between them.

Thanks to **JamesWMW** for suggesting console logos and the cover switch, and to **Dark Angel3** for the `App/` and `Apps/` note on OnionOS.

## [1.0.0] - 2026-12-23

The first stable 1.0 release of pocket-ui mini for the Miyoo Mini family (Allium and OnionOS), matching pocket-ui 1.0.

### Highlights

- Pixel Transparency now offers three strength presets in the pause menu: **Subtle**, **Authentic** and **Strong**. Pick **Strength** when Pixel Transparency is active on Game Boy, Game Boy Color or Game Boy Advance to preview each preset live behind the menu. **Authentic** stays the default and matches 0.12.1.
- The Home shelf scrolls horizontally when you have 15 or more systems on the card, with left and right margin scroll arrows and a position counter in the header row.

### Added

- Case-back save progress icons now cover more classic save formats from pocket-ui 1.0, including map completion percent, squad size, crystals, gems, dragons, Chaos and Super Emeralds, stages, mana seeds, Triforce pieces and hearts, golden coins, and war room cups.
- **Strength** preset labels are translated into German, Spanish, French, Italian and Portuguese, and strength choices are saved per system in `player.json` (existing 0.12.1 files load as **Authentic**).

### Changed

- Tuning **Subtle**, **Authentic** and **Strong** adjusts only the precomputed lookup tables and Game Boy Advance colour mix, adding no extra work inside the ARMv7 NEON rendering loop.
- Updated launcher wrapper comments and documentation to use the **Settings > System & updates > Start at power on** and **Exit to Allium** / **Exit to OnionOS** paths.

## [0.12.1] - 2026-12-19

### Highlights

- Pixel Transparency brings out the soft shadows and reflective background of the original Game Boy screens. On the Mini Flip, the built-in player holds about 60 fps on Game Boy, Game Boy Color (Gambatte) and Game Boy Advance (gpSP, both Integer and Aspect).
- Press MENU and change **Look** to preview the effect live. Pause menu **Look** and **Fit** choices stay per system without overwriting your default built-in player preferences.

### Fixes & polish

- Game Boy Advance games get warmer screen colours with Pixel Transparency. To help gpSP keep a steady pace between screen refreshes, the player requests the highest allowed CPU speed while you play and restores the previous setting when you pause or quit.
- Pixel Transparency now splits every frame across both CPU cores and writes straight into the framebuffer page, keeping Game Boy Advance games with gpSP at a steady 60 fps on the Mini Flip in both Integer and Aspect.
- Clearer onboarding and Home controls on both 750 x 560 and 640 x 480 screens, explaining private saves and surfacing Home controls cleanly.
- Keeping localised look names and button hints readable on smaller panels.
- OnionOS and RedOnion hardening: toggling Wi-Fi resolves `/appconfigs/system.json` before writing atomically so symlinks to the SD card stay intact, and Flip model detection also checks the lid hall sensor.

## [0.12.0] - 2026-12-17

A calmer, more self-contained pocket-ui mini with its own Home menu, a first-start setup guide, a Device page, richer Continue switching, on-screen start help and the built-in player ready out of the box on new installs.

### Added

- Own menu on MENU from Home: Continue, Back to the shelf, Settings, Device, Setup guide and Exit to Allium or OnionOS (only when chosen). Holding MENU while the app starts still opens Allium's list right away.
- First-start setup guide: three short pages on a new card for language and look, companion and the built-in player. Existing installs keep their settings and skip the guide.
- Device page in the menu: gathers battery, storage, Wi-Fi, brightness, clock format, sleep timer and updates in one place, showing only what the handheld and its system support.
- Continue on Home steps through the last three played games with Up and Down, showing each game's saved picture and "Where was I?" line while holding only one picture in memory at a time.
- On-screen start help when a game cannot start: shows what Game check finds missing right away and offers the system launcher when that can still play the game.

### Changed

- The built-in player is on by default for new installs. Existing settings files from earlier versions keep their previous choice.
- When the built-in player finds a save from another core that it cannot safely copy, pressing Y starts fresh in mini's own private save folder and asks only once, leaving the card's original files untouched.

### Fixed

- A missing game with the built-in player on now shows "Game not found" with its path instead of a generic start error, and never offers a fallback launch or starts another game.
- Continue keeps its "1/3" place cue visible in Retro Large on 640 x 480 and 750 x 560 screens by shortening the play time first.
- Insert scenes stay bound to the exact game file they began with, even if a RomM download changes shelf order mid-animation.
- Preview reads stay bounded on read, Continue frees the previous picture before reading the next, and the Device page repaints when battery charge changes within the same minute.

## [0.11.1] - 2026-12-15

The look and feel of pocket-ui 0.11.1 on the Miyoo Mini family, and faster than 0.10.0: on the Mini Flip a screen takes about 6 ms to draw instead of 7, the slowest moments are shorter, and the app uses a little less memory.

### Added

- A companion naps on your Home shelf: a cat, a Jack Russell or a Maltese, in crisp whole pixels, wherever the board has room after your books. Pick one or switch it off in Settings > Look & sound > Companion.
- The built-in player gives a gentle battery warning: a small note at the top of the game at 10 % and again at 5 %. It never stops your game.
- Where was I? Leave yourself one short line per game, like "Next: Water Temple". Press Up on a game's card or X in the pause menu to type it. It shows on the card and in the pause menu, works offline and stays with that one game.
- Four soft colours from pocket-ui 0.11.1: Rose, Berry, Lagoon and Honey, for Retro and Barlow letters, each with a matching Allium theme.
- Settings > Look & sound > Clock shows the time at the top on 24 or 12 hours (2:55 PM), in the pause menu too.
- Back after two weeks or more? Home's Continue shows your Where was I? line for that game, so you know where to pick up.

### Changed

- Starting a game now plays in the same crisp pixel art consoles as Home: the Game Boys, GBA and SP, NES and Famicom, SNES, Mega Drive, Master System, Game Gear, PC Engine and PlayStation. The other consoles keep their start for now. The app is smaller too.
- Home and the console page show the new pixel art consoles of pocket-ui 0.11, the same drawing for every console and colour, including the US SNES, the Famicom and the TurboGrafx-16 when you pick those names.
- RomM save sync follows pocket-ui 0.11: a save that arrives on the server meanwhile is never overwritten, a short clock difference never rolls back new play, and a zipped game is matched by the game inside it.
- RomM save sync follows pocket-ui 0.11.1 for RomM 5.5.2: patches, manuals and other extra files of a game are never taken for its save, a new disc never gets the last disc's save, and a game with its save in another slot or a newer save from another emulator says so instead of "Saves in step with RomM".
- A RomM download that stopped only continues when the server still has the same file. Otherwise it starts fresh.
- The Pocket Sync and RomM pages show the Retro row cursor like the other Settings pages.
- The Sleep after line in Settings fits on the Mini Plus screen in every letter style.

### Fixed

- Holding a button no longer flips switches back and forth or acts twice. The arrows keep moving through shelves, lists and sliders, while switches, two-way choices and the A, B, X and Y buttons act once per press.

## [0.10.0]

### Added

- Firefly colours: a lake at dusk. Deep violet with lamplight gold, and an evening wall behind Home and your shelves with a far spruce ridge, a calm lake under the board and a few fireflies. Allium gets a matching theme too.
- Cocoa feels warmer: richer chocolate, warmer wood and labels, a golden key chip and a brighter tangerine selection. Retro windows get a softer rim with light from the top left, and keys and the selected row look crisper.
- In Light, a selected row inside a window now stands out as clearly as on the page.
- Pocket Sync on the Mini Flip and Mini Plus: Settings > Connections > Pocket Sync pairs with a handheld running pocket-ui OS or pocket-ui for Android. Then press A on a recently played game to sync its battery save. Your old save is backed up first, and if you played on both handhelds you choose which save to keep. A handheld with an older Pocket Sync shows Update needed.

### Changed

- Settings > Updates is a button now. A looks for an update and shows the new version first. Nothing downloads until you choose Install now.
- Restart in the built-in player's pause menu asks for a second press of A. B or moving away keeps your game running.
- The Home footer keeps X Games on Continue and Y Search in view at every text size. On a game card, Y says Star or Unstar.
- The RomM page explains how to set RomM up when it isn't set up yet.

## [0.9.5]

### Added

- The built-in player asks before your first private save when it finds shared progress. Press A to copy the save and clock into mini, X to play with the system launcher or B to cancel.
- Mini also spots old slots and scenes when there is no battery save. Press Y to start fresh and keep the originals.
- Mini checks the launcher core before copying from a shared folder. It rolls back interrupted restores if the game or core has changed.
- Interrupted saves can recover after a game moves. A slot keeps its previous picture and state during replacement.
- Games can start while RomM waits for the server. Artwork downloads wait for available memory and Wi-Fi respects profile edits from other apps.
- Custom mini data folders can sit inside other folders on your SD card. The app also checks there for interrupted updates.

- Saves & check: press Down on a game's card. See the battery save, the clock file and every copy beside them, each with where it came from.
- Export a copy of a game's save with one press. It goes to Save Exports on the card with a manifest of sizes and checksums. Copy the folder to your computer to keep it safe.
- Restore a copy you exported. Your current save is exported first. Restore checks the game file and core, waits for RomM and never touches save states. A restore cut short is finished or undone at the next start.
- Game check shows why a game did not start last time. It checks the game file, its core, BIOS files and the tracks and discs of .cue and .m3u files. It only reads.
- Small icons with numbers on the back of a case: badges, hearts, percent, team size and more, from the save the case already reads.
- New pixel art consoles, and new colours on the console page: GBA Arctic White, GBA SP Flame Red and Cobalt Blue, GBC Teal.
- Cardboard boxes you played for 15 hours or more show gentle wear on their corners and edges, a bit more from 50 hours.

### Changed

- Home and the shelf use a shorter play time when the full line won't fit beside the cover.
- Wi-Fi shows saved networks and recent results. If you're already connected, press Y to scan. The network you choose gets first priority. You can see when the handheld is waiting for an IP address.
- Quick settings and System info open while the Wi-Fi status loads.
- Just Play knows your collection. It picks Playing now first, then favourites you have not started, then open games, and completed games last. A short line says why. It stays inside your shelf filter and goes through the shelf once, with the same memory for any number of games.
- Settings > Games & player > Just Play picks: Smart or Pure chance.

## [0.9.0] (unreleased)

### Added

- Press X on Continue to choose from up to three games. SELECT in pause saves your game when you choose another one. B cancels. A on Continue still plays the latest game.
- Pin a passage with Y in a text guide. Look for the folded corner on the game case. Press Y in pause to read the passage.
- The built-in player pauses after waking from sleep. If a core stops unexpectedly, the shelf offers to launch the game with the system.

### Changed

- Continue uses a private scene preview for the built-in player. A changed battery save or clock takes priority over an old scene. Earlier private scenes without these checks stay on the card and are skipped.
- Unrecognized slots are read only. Confirm before replacing a saved slot. If a save fails when leaving, you can retry or return to the game.
- The player and RomM skip unclear save paths. RomM keeps its own backup. Pause loads slot pictures only when you open Save or Load.
- Covers start with the game in view. Downloads use small batches. Mini v4 uses local art.

## [0.8.0]

### Added

- **Built-in player (beta).** Turn it on in Settings > Games & player > Built-in player and your games play right
  inside pocket-ui mini, with the shelf closed while you play so the game has all the memory. It discovers your card's
  RetroArch cores on Allium and OnionOS, applies tuned 60 FPS core options, and keeps your battery saves right where
  RetroArch keeps them, so a game goes on in either. To keep your games safe, a state slot loads in the player only
  when the player saved it for this game and core; slots saved in RetroArch's own menu stay for RetroArch. Press MENU for a cosy pause menu in your colours and
  letters, with your battery and the time at the top: continue, save or load one of four state slots with a picture
  of the moment, change the picture (Aspect, Integer or Full) and look (Clean, Sharp, LCD, warm LCD + GBA on Game Boy
  Advance, or Scanlines) with instant live preview remembered per system, fast forward at 2x or 3x, set the
  brightness, restart, or go back to the shelf. MENU + L2 rewinds smoothly within a strict 3 MiB memory cap
  (automatically off for large states like PS1), MENU + R2 turns fast forward on and off, and leaving a game saves an
  auto-resume snapshot so it picks up right where you left off. Games the player cannot run start the usual way. Off
  by default.
- **Settings in four groups.** Settings now opens on Look & sound, Games & player, Connections and System & updates,
  each with a short line about what is inside.
- **Wi-Fi networks.** Settings > Connections > Wi-Fi scans for networks nearby and shows their signal, joins a new
  one with an on-screen keyboard, joins hidden networks and forgets old ones. All your saved networks and their
  passwords are kept, so switching between home, work and a phone hotspot is one press. Works on Allium and OnionOS.
- **SSH, Web file browser and FTP (Allium).** Settings > Connections switches Allium's own services on and off, so
  you can copy games and saves over Wi-Fi without taking the card out.
- **System & storage.** A page in Settings > System & updates shows the space left on the card, the battery, Wi-Fi,
  the system and app version, the memory in use and where the log is.
- **Quick settings.** Press R on Home for a small card with Brightness, Wi-Fi and its network, Sounds, the Built-in
  player and its default look, all changed on the spot.
- **Consoles on Home.** With a system's book selected on Home, its console shows in the corner of the page, in the
  look you picked for it.

### Changed

- **Smoother games in the built-in player.** Every look now goes straight from the core to the screen in one pass,
  so LCD, Scanlines and LCD + GBA keep up with the game at a full 60 frames a second, just like Clean and Sharp.
- **Smoother insert and way back.** On the Mini the screen now changes pages once per refresh instead of waiting
  twice, so the insert scene and the way back from a game run at a steady 60 frames a second without tearing.
- **The case turns smoothly.** Press X on a game card and the case turns over in one smooth motion, and X on its back
  turns it back to the front.

### Fixed

- **Battery saves keep a true copy.** Before a save is first replaced in a session, its exact bytes are kept beside
  it. An older `.bak` stays as it is, and the save as the session found it is kept as `.bak-last`.

## [0.7.5] (unreleased)

### Added

- **A wooden shelf board.** The board under your games is now real looking wood with a sunlit top edge, a fine grain
  and a darker lower edge, in a tone that suits each colour set: walnut on Cocoa, olive walnut on Olive, mahogany on
  Famicom and honey oak on Light.
- **Retro pixel chrome.** With Retro letters, windows, keys and the selection bar get cut pixel corners, a thin inner
  line, a key shadow and a pixel cursor. Barlow keeps its soft rounded shapes.
- **Badges on the game card.** The card now shows the game's region (USA, EUR, JPN and more, read from the file name),
  a gold star for favourites and a red badge for completed games. Starred games also get a small gold star on their
  spine, and Home shows how many games of a system you have completed.
- **Lived-in shelf (Settings > Look).** Turn it on and the cases lean a little, stand with natural gaps and sit at
  slightly different depths, the same way every time. The selected case stands up straight. Off by default.
- **Console page and console looks.** Press X on a system's book on Home to see its console, a few facts about it and
  your collection. L and R switch consoles, Left and Right change its look. Pick the Game Boy Advance in Original,
  Milky Blue or Pink or the open GBA SP, the Game Boy Color in Dandelion, and the regional names and looks for SNES,
  Super Famicom and the US SNES, Mega Drive and Genesis, NES and Famicom, PC Engine and TurboGrafx-16. The same choices
  are in Settings > Games > Console looks, and the start animation uses the console you picked.
- **TV warm up for home consoles.** Starting a game on a home console or arcade system now ends with a short old TV
  power on: a bright dot, a scan line and the picture opening, with its own sound. Handhelds still start straight from
  their lit screen.
- **Faster ways around the shelves.** L2 and R2 jump straight to the previous or next system shelf, while L and R still
  jump by first letter. Up and Down on a system shelf switch between All, Favourites, Completed and Unplayed, with a
  small label at the top and a friendly note when nothing matches. Going back to Home shows all games again.
- **Clearer spine titles with Light colours.** Titles on dark spines on Home are now bright and easy to read.

### Changed

- **Smoother start animation.** Once the console stands on the screen, each frame of a game's start now draws and
  sends only what moves (the cartridge or disc, the case, the lights) instead of the whole screen. The screen looks
  exactly the same, and every frame has much more time to spare.
- **Lighter shelf moves.** Each move along a shelf now sends only the parts of the screen that really changed. A
  move at the shelf's end used to send three quarters of the screen and now sends about half of that.

### Fixed

- **Sharp picture on the Mini v4 with OnionOS.** OnionOS runs the Mini v4's 752 x 560 screen at 640 x 480 and gives a
  program the full size only when its folder holds a `full_resolution` file. `App/pocket-ui-mini/` now has it, so the
  shelf is drawn at the panel's own size instead of being stretched.
- **Your device settings survive an update by unzipping.** The zip no longer carries `config.sh`, only
  `config-example.sh`. A new version unzipped on top keeps your own `config.sh`, as well as your settings, Recent,
  covers, case backs and notes in `.pocket-mini/`.
- **Honest play time after games started from the Apps.** Started from Allium's or OnionOS's Apps, the system's own
  menu comes back after a game. Opening pocket-ui mini hours later no longer adds those hours to the game's play time;
  only a start right after the game (the home screen) counts.
- **OnionOS wording in Settings.** The row back to OnionOS's menu no longer says "Allium's own list and settings"
  under it, and the updates hint without Wi-Fi now points to OnionOS's menu instead of Allium's list.
- **Arrow keys in the button bar with Barlow letters.** Barlow has no arrow letters, so "Change", "Scroll", "Page" and
  Just Play's "Another" showed a bare slash or an empty key. The arrows are now drawn in the key itself, crisp at
  every size; Retro keeps its own pixel arrows.
- **Less memory while box art is fetched.** The libretro collection's list of names for a system (up to 3 MB for
  arcade) is now read as it arrives, like the GitHub list already was, instead of whole in memory first. Only the names
  your games could match are kept.
- **More game folders on the shelf.** `PSX`, `PS1`, `FDS`, `SGB` and `CPS1` to `CPS3` (names both Allium and OnionOS
  start games from) now show their games on the matching shelf.

## [0.7.4] (unreleased)

### Added

- **Real scanned retail box backs (`box-2D-back`).** Turning a game case over on its card (X) now shows the real scanned
  retail back cover full-screen inside its case frame whenever ScreenScraper has one or a back scan is placed in
  `.pocket-mini/backs/` (or `.pocket-mini/screenscraper/backs/`). ScreenScraper fetches region-prioritized back scans
  from the same game lookup with zero extra lookup requests, scales them to at most 400 x 520 while saving, deletes the
  raw download immediately, and remembers misses for 24 hours. Games without a scanned back keep the clean screenshot,
  facts, and synopsis fallback, and every back image is loaded on demand and released immediately when leaving the back
  screen so shelf scrolling keeps zero extra bytes in RAM.

## [0.7.3] (unreleased)

### Fixed

- **Reliable UI and case sounds on Miyoo Mini Flip and Mini Plus.** The isolated sound player now talks directly to
  `audioserver_354` over its `/tmp/audio_fifo_*` named pipes without preloading `libpadsp.so`, eliminating the startup
  `SIGSEGV` caused by `libpadsp.so` calling an uninitialized `_open` pointer when `/dev/dsp` was the first file opened
  in the process. For socket-based `audioserver` setups (Mini v4 and OnionOS), the preloaded player also warms up
  `open("/dev/null")` before `/dev/dsp` and isolates its handshake pipe from stray library stdout prints.

## [0.7.2] (unreleased)

### Added

- **Real flippable retail case backs.** Turning a game case over on its card (X) now shows a retail-style paper back
  with the title, release year, genre, developer, players, a framed in-game screenshot, a cleanly wrapped synopsis in
  your chosen language, and your play time or save note. ScreenScraper runs now export compact metadata snippets and
  scaled screenshots (up to 320 x 240) with zero extra lookup requests, and offline cards automatically fall back to
  `gamelist.xml`, `miyoogamelist.xml`, or saved-state screenshots. Everything is loaded on demand and released the
  moment you leave the case back, keeping zero extra bytes in memory while scrolling shelves.

### Fixed

- **Preloading stays active while ScreenScraper runs.** The background neighbor cover preloader now runs independently
  of ScreenScraper, box art, and RomM network tasks, so stepping through a shelf stays instant even right after launch.
- **ScreenScraper remembers recent misses.** Games that return no spine or cover from ScreenScraper are cached for 24
  hours in `.pocket-mini/scraper-miss.txt` (invalidated automatically when a ROM changes, a new ROM is added, an
  account is configured, or ScreenScraper is toggled back on in Settings), avoiding repeated lookups after every game.
- **Smooth shelf scrolling without mid-scroll save scans.** Save progress lookups now wait for a short pause before
  reading from the SD card, and games without a progress line no longer trigger unnecessary full-screen repaints.
- **Faster first frame on return from a game and snappier game starts.** Returning from a game now paints the first
  frame over black immediately while warming visible shelf spines in parallel across both cores before the shelf fades
  in, and pressing A to start a game skips redundant SD card scans and save lookups.

## [0.7.1] (unreleased)

### Fixed

- **Instant box art on single-game steps.** A small, memory-bounded background preloader decodes the three neighbors on
  either side of the selected game while you browse a shelf, so stepping left or right paints real box art on frame one
  without waiting for a cover decode. Held rapid scrolling still defers smoothly.
- **Snappy, smooth game start animation.** Pressing A now decodes the game's cover once instead of twice, dims the card
  backdrop in a single pass, paces frames cleanly on both hardware VSync and 10 ms coarse-tick kernels, and finishes the
  cozy insert scene in about one second.
- **Clear eject animation on return from a game.** The eject clock now starts after the first frame is on screen, builds
  its shelf backdrop upfront so there is no mid-animation hitch, and runs smoothly over 720 ms.

## [0.7.0] (unreleased)

### Changed

- **Faster browsing and shelf scrolling.** Home, shelves, Search and Settings now repaint only the regions that changed
  and push only those dirty rectangles to every framebuffer page. Holding Left or Right on a long shelf keeps scrolling
  smooth with stand-in spines and loads real covers and spine photos the moment you pause. Coalesced button events drop
  stale repeats on release so the cursor stops cleanly without overshoot.
- **ARMv7 NEON pixel loops and lighter insert frames.** Framebuffer presentation, alpha blending, smooth image scaling
  and shrink-wrap rotation now use NEON and integer fixed-point loops on the Miyoo's Cortex-A7.
- **Zero-polling idle sleep.** When nothing is animating and no button is pressed, pocket-ui mini sleeps directly until
  the next real timer (battery check, clock minute or background task) instead of waking every second.
- **Faster cold startup.** Non-essential hardware probes, sound startup and Allium index checks now wait until the first
  frame is already on screen. ROM folders skip per-file path allocations, and save folder scans only check file times
  when two cores share a save name.
- **Lower peak memory.** Console display glow masks are cropped to the glass, shrink-wrap tear halves and film caches
  are released as soon as they finish, network workers run one at a time and trim the heap after finishing, and cover
  caches stay within a tight byte budget.

## [0.6.0] (unreleased)

### Added

- **Search.** Y on Home opens Search: pick a few letters and every game with them in its name shows up, the best
  matches first. L and R keep to one system. A plays a game found, X opens its card.
- **Letters on the shelf.** L and R on a system's shelf jump to the next first letter, A to Z, and back.
- **Completed.** R on a game's card puts a Completed stamp on its case. It shows on the card, as a small seal on the
  case's spine and in the shelf's line about the game. R again takes it off.
- **Guides and notes.** L on a game's card reads your own notes and the game's guides, plain text or Markdown. Notes
  go in `.pocket-mini/notes/<SYSTEM>/<game>.txt`, guides where Allium looks for them (`Roms/Guides/<SYSTEM>/`). A game
  started here has its guides in Allium's in-game menu as well.
- **Play time from Allium.** The time in all now comes from Allium's own count when it is larger, so games played
  from Allium's list count too.
- **Settings in sections.** Look, Games, System and About, each under a calm heading on one page that scrolls.
- **Text size.** Settings > Text size > Large makes the letters of every page larger. In Retro it is one whole pixel
  of the pixel font more, so the letters stay sharp.
- **Brightness, clock and sleep.** Settings > Brightness sets the screen's light from 1 to 10 at once, and it comes
  back after power on. Settings > Clock sets the time over Wi-Fi at every start, the way Allium's own switch does.
  Settings > Sleep after sets Allium's sleep timer (Off, 2, 5, 10 or 30 minutes).
- **About.** The version, the free space on the card and the memory pocket-ui mini uses.
- **OnionOS.** The same zip works on OnionOS (Mini Plus, Mini v4): unzip it and start pocket-ui mini from Apps. Games
  start with OnionOS's own launch for their system.

### Changed

- **Menu sounds on the Mini Flip.** The sounds now try Allium's sound path first and then the sound device directly,
  in their own small process. When neither works they stay quiet, and pocket-ui mini keeps running.

### Fixed

- **A two-line title cut the line under it.** On the Mini Flip a long name such as "The Legend of Zelda - Link's
  Awakening DX" pushed the line about the game into the top of the chosen case. The header now always ends above the
  tallest case on the shelf, on every screen and at both text sizes.

## [0.5.0] (unreleased)

### Added

- **Wi-Fi on and off in one press.** Settings > Wi-Fi switches it the way Allium's own switch does, on the Mini Flip
  and the Mini Plus. Off powers the Wi-Fi chip down. The Mini v4 has no Wi-Fi and no row for it.
- **Battery next to the clock.** The charge in a small battery and in figures, at the top right of every page. It
  turns amber when it runs low.
- **Continue shows where you left off.** On Home, Continue shows the screen of your game as you left it, from its
  newest saved state. A game without one shows its case.
- **Just Play.** A book with a die on Home, or SELECT on Home, picks a game for you and shows its card. A plays it,
  Right picks another. Games you played last wait while there are others.
- **RomM.** Put your server in `.pocket-mini/romm.json` on the card: `{"server": "http://192.168.1.20:8080",
  "token": "..."}`, or `"user"` and `"password"`. With Wi-Fi on, your battery saves stay in step with RomM: a save
  played on another handheld comes down, yours goes up, and when both changed the newer one wins and the other is
  kept as a `.bak` file beside it. Settings > RomM lists your server's games that are not on the card, and A brings
  one onto it. A download that stops goes on from where it stopped next time.

## [0.4.2] (unreleased)

### Added

- **Back from a game.** After Quit, the game's case rises out of the dark and glides back into its place, and the
  shelf comes up with that game chosen. It takes less than half a second, and any button skips it.
- **pocket-ui Cocoa for Allium's menus.** Settings > Home screen > pocket-ui mini also gives Allium's own menus,
  including the menu in a game, the pocket-ui Cocoa look: warm brown and cream with the Departure Mono pixel font, a
  bit bigger than before and sharp on the screen's pixels. Settings > Home screen > Allium gives your earlier theme
  back. The theme stays in Allium's Settings > Theme to pick by hand too.

### Fixed

- **Tearing in animations.** Each frame now goes on screen at the display's refresh, and this is on by itself when
  the screen supports it. `POCKET_MINI_VSYNC=0` in `config.sh` turns it off.

## [0.4.1] (unreleased)

### Added

- **A plays, X opens the card.** On a shelf and in the crate, A starts the game at once, as on the big pocket-ui. X
  opens the game's card, where X turns it, START puts on stickers and Y stars it.
- **Home screen.** Settings > Home screen > pocket-ui mini starts it at power on and after every game. MENU on Home
  still opens Allium's list. Settings > Home screen > Allium puts Allium's own launcher back exactly as it was. If
  pocket-ui mini fails to start twice in a row, or its folder is gone, Allium's list comes up instead. Holding MENU
  while it starts, or a file named `pocket-mini-off.txt` in the card's top folder, also opens Allium's list.
- **Real spines.** A picture in `Roms/<SYSTEM>/spines/` (same name as the game, `.png` or `.jpg`) stands on the shelf
  as the game's spine. Games without one keep their painted spine.
- **ScreenScraper.** With Wi-Fi on, ScreenScraper brings real spines for your games and covers for the games the
  libretro collection has none for (Settings > ScreenScraper). Your account is optional: put
  `{"user": "...", "password": "..."}` in `.pocket-mini/screenscraper.json` on the card.

### Fixed

- **Box art after switching it off and on.** The covers run ended at once and found nothing (`Done { found: 0,
  missing: 0 }`) after Box art had been switched off and on again, or after a game did not start. Each run now starts
  fresh, and a finished run waits for the next start instead of asking again every 30 seconds.

## [0.4.0] (unreleased)

### Added

- **Mini Plus and Mini v4.** The shelf fits the Mini Plus's 640 x 480 screen as well as the 750 x 560 of the Mini Flip
  and the Mini v4, every page and the insert scene, with text drawn sharp at its own size.
- **Box art over Wi-Fi.** Games without a picture get a cover from the libretro thumbnail collection while Wi-Fi is on
  (Settings > Box art). Your own pictures in `Imgs/` always come first.
- **Letters and colours.** Settings > Letters (Retro or Barlow) and Settings > Colours (Cocoa, Dark or Light).

### Changed

- **Only an app.** pocket-ui mini lives in `Apps/pocket-ui mini.pak` and nowhere else: start it from Allium's Apps,
  MENU goes back to Allium's list. Delete the folder to remove it.
- **No Wi-Fi, no online rows.** On the Mini v4, and whenever Wi-Fi is off, nothing goes online; the Mini v4 shows no
  online rows at all. Settings scrolls when its rows don't fit.
- Tailscale is no longer part of pocket-ui mini.

## [0.3.0] (unreleased)

### Fixed

- **Miyoo Mini Flip: a button press no longer ends pocket-ui mini.** The first UI sound ended the program without a
  message, Allium started it again, and games and Settings never opened. The sounds now play in a small process of
  their own, which starts with a silent test sound: if that fails, or the sound process stops later, pocket-ui mini
  stays silent and writes one line to its log (`.pocket-mini/log/pocket-mini.log`). On the Mini Flip, Allium's
  `libpadsp` sound path is off by default; `POCKET_MINI_SOUND_PRELOAD=1` in the app's `config.sh` turns it on for a test.
- A starter from an earlier version that still preloads `libpadsp` no longer affects pocket-ui mini: it starts itself
  again without it.
