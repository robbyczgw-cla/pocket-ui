# pocket-ui

pocket-ui OS is a cozy handheld operating system and game player. On most handhelds it is built on ROCKNIX, while on the
TrimUI Brick it runs from its own microSD card. It replaces the usual menu with a wooden shelf of your games in their real boxes. Everything works with buttons, and touch screens work on the shelf and in lists
too.

On Android handhelds and TV boxes it runs as an app: [pocket-ui for Android](device-android.md). This guide is also
online at [pocketui.xyz/docs](https://pocketui.xyz/docs/), including dedicated pages for the TrimUI Brick and the Android app.

You can read this guide right on your handheld under Settings → Help & tools → **Manual**. The manual is in English,
while the menus support English, German, Spanish, Brazilian Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese and Japanese
([Settings → System → Language](language.md)).

pocket-ui is tested on real handhelds including Anbernic H700 models, the TrimUI Brick, Retroid Pocket Mini V2 and
Android handhelds. These pages cover what works today and clearly flag anything that is still experimental or untested
on real hardware.

## What you need

- A supported handheld, such as a TrimUI Brick, Retroid Pocket Mini V2, Anbernic RG35XX or R36S. The
  [install page](https://pocketui.xyz/install.html) lists them all.
- A microSD card (8 GB or larger; 16 GB+ on the RG28XX and RG35XX 2024) for pocket-ui OS and your games.
- Five minutes at a computer to prepare the ready-made card: flash the image with balenaEtcher or Raspberry Pi Imager,
  or on the TrimUI Brick unzip the card download onto an empty card. Grab the card for your handheld on the
  [install page](https://pocketui.xyz/install.html), or install pocket-ui onto an existing ROCKNIX card
  ([Getting started](getting-started.md)).
- Your own ROMs and BIOS files. pocket-ui ships with no games.
- Wi-Fi is optional. You need it for box art, descriptions, PortMaster, RetroAchievements, online updates and wireless
  file transfers. Without Wi-Fi, you can update from a zip on the card
  ([Updates](updates.md#no-wi-fi-update-from-the-card)).

## What it does

- Puts your games on one shelf: Continue first, then recent games, then each console.
- Launches every console with the right emulator and brings you right back when you quit.
- Picks up right where you left off on pocket-ui's own player, RetroArch, PS2, GameCube, Wii and 3DS.
- Searches as you type and jumps letter by letter with L2 and R2.
- Opens one pause menu with HOME: Continue, Save and Load (eight visual slots on its own player plus PS2, GameCube and
  Wii), Options, quick settings and Quit (with a Settings toggle for saving on quit).
- On its own player: live-preview picture filters, screen frames, core options, button remapping, fast-forward, rewind,
  run-ahead, cheats and shortcuts.
- Finds any game as you type: press SELECT on the shelf.
- Switches between recent games when you hold SELECT, almost as fast as launching a single game.
- Finds something to play by mood, play style or the time you have with [Lens](curator.md#lens). It searches the games you
  already own and works offline.
- Organises big libraries with [Curator](curator.md#curator): smart shelves, "more like this" and multi-system versions.
- Sets up Wi-Fi (including saved/hidden networks and Wi-Fi country), box art and PortMaster right on the handheld with a
  gamepad keyboard.
- Launches ROCKNIX tools directly without leaving pocket-ui: emulator settings, RetroArch, gamepad test/calibration, a
  file manager and a terminal ([Tools](extras.md#tools)).
- Backs up settings, saves and library notes to the SD card, with easy restore and reset
  ([Backup & reset](settings-system.md#backup--reset)).
- Gives you quick settings (brightness, volume, Wi-Fi, Bluetooth, performance, fan, power) on HOME, gentle menu sounds,
  battery stats and this built-in manual.
- Keeps saves and save states synced across your handhelds with Pocket Sync or Syncthing ([Sync](sync.md)).
- Pairs Bluetooth controllers and headphones in one press, remembering per-controller button layouts
  ([Bluetooth](bluetooth.md), [Controller setup](controls-settings.md#controller-setup),
  [Test buttons](settings-sound.md#test-buttons)).
- Switches every menu to classic pixel art in one toggle: [Retro style](theme.md#style) across all sixteen colour themes and rooms (including 80s, 90s, 2000s, Firefly and Night Express).
- Walks you through first boot in five quick steps: language, Wi-Fi, games, layout and coziness
  ([First start](getting-started.md#3-first-start)). Re-run it any time under Settings → Help & tools →
  First-start setup.
- Connects to your Tailscale network with a QR code so you can reach your Pocket from anywhere ([Tailscale](remote.md)).
- Opens your full library in any browser over home Wi-Fi or Tailscale to browse, edit notes, upload games/BIOS/PortMaster
  files and check battery or screenshots ([Web companion](web-companion.md)). Off until you switch it on.
- Tracks RetroAchievements on its own player with unlock pop-ups, a pause-menu checklist and progress on game boxes
  ([Achievements](achievements.md)).
- Streams PC games over Wi-Fi via Moonlight, paired right on screen with a PIN ([PC streaming](pc-streaming.md)).
- Plays your own films (with a CRT look) and music in **Pocket Media**: built into pocket-ui for Android and available as a signed add-on on pocket-ui OS (ROCKNIX), BaseOS H700 Edition and TrimUI handhelds running pocket-ui's own card (**Brick**, plus **Brick Pro** and **Smart Pro**, experimental; [Add-ons](settings-system.md#add-ons)).
- Updates safely from signed releases, automatically rolling back if a new build fails to boot.

## What it does not touch

- **Your stock system stays separate.** pocket-ui OS lives on its own microSD card. On a TrimUI Brick or one of the
  supported Anbernic models, put your original card back in to return to stock. On Retroid and AYN, choose Android
  in the boot menu.
- **pocket-ui never flashes your bootloader.** App updates only install pocket-ui. The system update checker rejects
  bootloader changes, and our SD card images do not include bootloader flashing tools.
- The [dual-boot guide](../INSTALL-DUAL-BOOT.md) covers models that need a separate boot setup and the boot options
  that can expose internal storage to Linux.

## Pages

1. **Setup & adding games:** [Quick manual](quick-manual.md) (games, buttons, saving, box art and updates in two minutes), [Your handheld](your-handheld.md) (per-handheld defaults and tips for RG Rotate, Retroid Pocket Duo, Retroid Pocket Classic, RG556, TrimUI Brick and RG35XX), [Getting started](getting-started.md) (installing, first start, Wi-Fi and adding games), [Other handhelds](other-handhelds.md) (other Retroid models, SM8550, Anbernic H700 and R36S), [The GAMES drive](games-drive.md) (copying games from a computer), [Second card](copy-games.md) (games without Wi-Fi), [Game check](game-check.md) (checking whether your games will start), [Games from your phone](phone-upload.md) (sending files over Wi-Fi), [RomM](romm.md) (downloading games from your RomM server on first launch) and [Kids mode](kids-mode.md) (a big, simple shelf for a child).
2. [How to](how-to.md): quick guides to updating over Wi-Fi, fixing a game that won't start, pairing a controller, backing up saves and syncing with a second device.
3. **Switching over:** [Coming from ROCKNIX, dArkOS or Android](coming-from.md) (what carries over for your saves, states, favourites and settings) and [Bringing your games and saves from another setup](bring-your-games.md) (a games card from another system: folders, saves and BIOS files).
4. **Playing:** [Playing](playing.md) (Home, searching for a game, shelf layouts and Recent games), [Console pages](console-pages.md) (console facts and credits), [Easy](easy.md) (one big game at a time), [Big text, Zoom and Hold to toggle](big-text.md) (larger text, pause-menu magnifier and toggleable buttons) and [Continue](continue.md) (how open cases let you pick up right where you left off).
5. **Pause menu:** [The pause menu](pause-menu.md) (what each emulator offers, quitting and Pixel Path) and [Saving in the pause menu](pause-menu-saves.md) (save slots, Where I quit, Before load, Earlier and handling save errors).
6. **In-game options:** [Options](options.md) (picture, screen frames, controls, shortcuts, extras and run-ahead), [Screen frame and Screen orientation](options-screen.md), [Cheats](options-cheats.md) and [Options for big consoles](options-big.md) (PlayStation 2, GameCube, Wii and 3DS).
7. **Controls:** [Controls](controls.md) (every button, screen by screen) and [Settings, setup and touch controls](controls-settings.md) (including power and volume keys).
8. **Settings:** [Settings](settings.md) (overview and Look), [Playing and Games](settings-playing.md), [Screen & sound and Controls](settings-sound.md), [Connections, System and Help & tools](settings-system.md), [Quick settings, sleep and power](quick-settings.md), [Storage](storage.md) (card space, clean-ups and hidden games) and [Bluetooth](bluetooth.md) (pairing controllers, headphones and speakers).
9. [Language](language.md): menus in English, German, Spanish, Brazilian Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese or Japanese, and what stays in English.
10. [Night light](night-light.md): warmer, lower-blue colours in the evening, on a schedule or all the time.
11. [Theme and style](theme.md): colours, era rooms, fonts and the Retro pixel style across every screen.
12. [Performance and fan](performance.md): default game performance, menu fan settings, Smooth fan and the performance readout.
13. [Features and the Tour](tour.md): every feature explained on a card, first-start presets and what's new in this version.
14. **Your library:** [Your library](library.md) (game cards, play status, ratings and notes), [Your files, gamelists and discs](library-files.md) and [Curator](curator.md) (Lens, smart shelves, Similar games, Versions and play history).
15. [Achievements](achievements.md): RetroAchievements sign-in, unlocks and offline play.
16. [Systems](systems.md): which emulator runs each console.
17. [Arcade games](arcade.md): arcade cores, matching romsets, parent ROMs, BIOS and CHD files, and troubleshooting games that won't start.
18. [Patches, translations and MSU-1](patches-msu1.md): patching a game on a computer or with RetroArch, plus an MSU-1 setup guide.
19. [Box art & downloads](extras.md): box art, ScreenScraper, PortMaster games and tools.
20. [Sync](sync.md): syncing saves and save states across your devices with Pocket Sync or Syncthing.
21. [Tailscale](remote.md): reaching your handheld from anywhere on your private network.
22. [Web companion](web-companion.md): browsing your library, uploading games and checking play time from a browser over Wi-Fi or Tailscale.
23. [PC streaming](pc-streaming.md): pairing Moonlight and streaming PC games over Wi-Fi.
24. [Updates](updates.md): updating pocket-ui and the system safely, online or from an SD card.
25. [Safe mode](safe-mode.md): what happens if pocket-ui won't start, and how to open ROCKNIX's own menu.
26. [Hotel and train Wi-Fi](hotel-wifi.md): connecting to networks with captive login pages.
27. [Troubleshooting and FAQ](troubleshooting.md): known limits and common questions.

For the install guide and the developer documentation, see the [documentation index](../README.md).
