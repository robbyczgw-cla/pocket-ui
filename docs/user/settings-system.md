# Settings: Connections, System and Help & tools

The **Connections**, **System** and **Help & tools** sections of [Settings](settings.md): Wi-Fi, Bluetooth, Tailscale,
SSH, Sync, Pocket Sync, Web companion, PC streaming, updates, language, sleep and power, battery, clock, storage,
backups, Kids mode, this guide, Tour, tools and About. For Look and how Settings opens, see
[Settings](settings.md#open-settings).

## Connections

Settings → **Connections** gathers wireless connections and network services: Wi-Fi, Bluetooth, Web companion, Remote access (SSH), Tailscale, Syncthing and PC streaming (Android hides this category since Android manages radios in its own settings and does not run Linux network services).

Wi-Fi always stays in sync with Quick settings: when the radio is off, old scan results hide and the first row switches
Wi-Fi back on with A. On handhelds without Wi-Fi (such as the experimental Anbernic RG28XX and RG35XX 2024), the page
plainly states "This device has no Wi-Fi".

| Entry | What it holds |
|---|---|
| **Wi-Fi** | Join networks, switch or forget saved networks, connect to hidden SSIDs and set your Wi-Fi country. See [Getting started](getting-started.md#4-connect-to-wi-fi) |
| **Bluetooth** | Pair controllers, headphones and speakers and check live connections. See [Bluetooth](bluetooth.md) |
| **Web companion** | Browse your library, check play time and upload games from a phone or PC browser over home Wi-Fi or Tailscale. Off by default. See [Web companion](web-companion.md) |
| **Remote access (SSH)** | Turn on temporary SSH login from a computer. See [Remote access](#remote-access-ssh) |
| **Tailscale** | Connect your Pocket to your private Tailscale network from anywhere. See [Tailscale](remote.md) |
| **Syncthing** | Sync saves, save states (and optionally favourites, notes and play history) via Syncthing. See [Syncthing](sync.md) |
| **PC streaming** | Pair a gaming PC for Moonlight and launch PC games straight from your Pocket. See [PC streaming](pc-streaming.md) |

### Tailscale

Settings → Connections → **Tailscale** puts your Pocket on your private Tailscale network so your phone, PC and Pocket
can reach each other over any Wi-Fi, hotspot or mobile data. Full guide: [Tailscale](remote.md).

1. Highlight **Tailscale** and press A to turn it on (stays on across reboots until you switch it off).
2. Highlight **Sign in** and press A for a QR code. Scan it on your phone and approve the Pocket, and the page updates to
   **Connected as** your tailnet with your Pocket's Tailscale IP and hostname.
3. Also offers **Sign in with a key** (for Tailscale admin auth keys), **Name** (sets your tailnet hostname) and
   **Log out** (asks twice).

Tailscale only builds the tunnel; enable Remote access (SSH) as well if you want SSH login over it.

### Remote access (SSH)

Settings → Connections → **Remote access (SSH)** starts **Off** by default and automatically turns back off on reboot:

1. Press A ("Turn on remote access") to view `ssh root@<address>`, username and your Pocket's unique password.
2. Connect from your computer with those details (the password stays consistent for this Pocket).
3. Press A again to turn it off, or reboot.

Handy for copying files or grabbing logs, though not needed for everyday gaming. See
[SECURITY-HARDENING.md](../SECURITY-HARDENING.md) for security details.

### Sync and PC streaming

Settings → Connections → **Syncthing** sets up Syncthing for saves, states and optional library data ([Syncthing](sync.md)).
Settings → Connections → **PC streaming** pairs Moonlight with your gaming PC ([PC streaming](pc-streaming.md)).

## System

Settings → **System** covers updates, language, sleep/power, battery stats, storage, add-ons, backups, Kids mode and Advanced.

| Entry | What it holds |
|---|---|
| **Back to EmulationStation** | pocket-ui beta for dArkOS only ([DARKOS.md](../DARKOS.md)): closes pocket-ui immediately and returns to dArkOS's own menu with no extra prompt (saving and closing any running game first). Also in Quick settings; holding SELECT + START still opens its dialog |
| **Updates** | Download and install pocket-ui updates over Wi-Fi or from your SD card. See [Updates](updates.md) |
| **Language** | Switch menus, hints and notices between **English**, **Deutsch**, **Español**, **Português (Brasil)**, **Français**, **Italiano**, **한국어**, **简体中文**, **Tiếng Việt** and **日本語**. See [Language](language.md) |
| **Home app** | pocket-ui for Android only: **On** makes pocket-ui your handheld's Home app (Android asks once), so it starts on the shelf after switching on, and the Home button in a game brings you back to its pause menu. A on **On** opens Android's list of Home apps to choose another |
| **Android extras** | pocket-ui for Android only, optional: more of Android with a one-time ADB grant, Shizuku or root (no pop-up notifications, no animations, screen on while charging, pocket-ui's pause menu over other emulator apps). Off until you set it up. See [Android extras](android-mvp.md#android-extras) |
| **Sleep & power** | Screen-off timeout, sleep timer, auto-power-off after sleeping and Power button actions (shows current screen-off time, e.g. "2 min"). See [Sleep & power](#sleep--power) |
| **Battery** | Live charge, runtime estimate, 48-hour graph and per-console battery draw. See [Battery](#battery) |
| **Storage** | Space breakdown across games, saves, states, art and hidden games on pocket-ui OS and TrimUI Brick (shows free space, e.g. "41.2 GB free"). On pocket-ui for Android, **Hidden games** sits directly under Settings → Games. See [Storage](storage.md) |
| **Save backup** | pocket-ui for Android only: **Save mirror** atomically mirrors saves, save states and central settings to a visible `pocket-ui/` folder on internal storage or a removable card (Syncthing and backup friendly, with safe fresh-install restore that never overwrites newer saves), **Emulator app saves** adds read-safe snapshots of visible Dolphin, DuckStation, PPSSPP, NetherSX2 / AetherSX2 and Azahar / Citra saves under `pocket-ui/standalone-saves/`, and **Export saves** / **Import saves** write and restore a single `pocket-ui-saves-<date>.zip`. See [Save backup](android-mvp.md#save-backup) |
| **Artwork storage** | pocket-ui for Android only: keeps box art, game pictures and manuals on **Internal storage** (the default) or a **microSD card**. Saves and settings always stay on internal storage. See [Artwork storage](android-mvp.md#artwork-storage) |
| **Pocket Media** | pocket-ui for Android only: switches your own films and music on, and chooses the folder for each. Pocket Media only reads them; it never changes or deletes a file |
| **Add-ons** | Extras you can add to pocket-ui, on ROCKNIX (pocket-ui OS included), BaseOS H700 Edition and TrimUI handhelds with pocket-ui's own card: install, update and remove **Pocket Media** for your own films and music. See [Add-ons](#add-ons) |
| **Pocket Sync** | Sync saves directly between your Pockets using a 6-digit code, with no PC, account or cloud. Off by default. See [Your other Pockets](sync.md#your-other-pockets) |
| **Backup & reset** | Back up or restore saves and settings to your SD card, or reset settings to defaults. See [Backup & reset](#backup--reset) |
| **Kids mode** | Curated, PIN-locked shelf for kids with daily play limits and max volume (pocket-ui OS and TrimUI Brick). See [Kids mode](kids-mode.md) |
| **Advanced** | The clock, overlays, performance, boot screens, Cartridge mode, ROCKNIX tools and background running in one place. See [Advanced](#advanced) |

### Advanced

Settings → System → **Advanced** keeps power-user, overlay and diagnostic options in one list so the eight top-level
categories stay calm and short. Nothing is removed; devices show only the rows that apply to them.

| Entry | What it holds |
|---|---|
| **Time** | Time zone search, network time sync and manual clock setup. See [Time](#time) |
| **Screen colour** | White balance from **Cooler 10** through **Neutral** to **Warmer 10**. Adjust live with Left/Right; press A to snap back to Neutral. Synced with [SELECT + Vol](controls-settings.md#volume-and-brightness-keys) |
| **Console boot screen** | Play the original console boot logo on a fresh start (GB, GBC, GBA, PS1, Dreamcast, Saturn, Mega-CD, PC Engine CD; requires your own BIOS files): **Off** (default) or **On**. Toggle with A or Left/Right. See [Console boot screen](settings-playing.md#console-boot-screen) |
| **Over the game** | On-screen stats while playing: **Off** (default), **FPS**, **FPS + sensors**, or **Pixel Path** (when enabled in Curator). See [Over the game](settings-playing.md#over-the-game) |
| **Zoom in the pause menu** | Pin Zoom onto the first page of the pause menu: **Off** (default) or **On** (always available under Options, and auto-shown with Big text). Toggle with A or Left/Right. See [Zoom in the pause menu](settings-playing.md#zoom-in-the-pause-menu) |
| **Performance & fan** | Default CPU speed, game and menu fan curves, Smooth fan and live temperatures (just **Performance**, the CPU speed, on handhelds without a fan). See [Performance and fan](performance.md) |
| **Existing game lists** | Imports favourites and star ratings from existing `gamelist.xml` files without touching them (shows "No game list found" if none exist). See [Your gamelists](library-files.md#your-gamelists) |
| **Import existing library** | Scans existing ROM, save, BIOS, artwork and game list folders and copies what you choose without modifying or moving your original files. See [Coming from another setup](coming-from.md) |
| **Cartridge mode** | Handhelds with a second card slot: a games card holding exactly one game starts that game when you power on, and quitting it powers off, like a cartridge console (**Shelf** in the pause menu, or holding a button such as B or SELECT at power on, opens your shelf instead): **Off** (default) or **On**. Toggle with A or Left/Right. See [Cartridge mode](#cartridge-mode) |
| **Tools** | Launch ROCKNIX utilities: emulator menus, RetroArch, gamepad test/calibration, file manager, terminal and installed tools. See [Tools](#tools) |
| **Run in background** | pocket-ui for Android only: **On** takes pocket-ui off Android's battery optimisation (Android asks once, no USB debugging), so Android doesn't hold it back in the background, for example a download with the screen off. Android can still close it when it needs the memory. Your progress is saved every time you leave a game either way. A on **On** opens pocket-ui's App info in Android, where **App battery usage** sets it back |

### Add-ons

Settings → System → **Add-ons** shows what you can add to pocket-ui. The row appears on systems where an add-on is
released: **pocket-ui OS (ROCKNIX)**, **BaseOS H700 Edition** and TrimUI handhelds running pocket-ui's own card
(**Brick**, plus **Brick Pro** and **Smart Pro**, experimental). Not in pocket-ui beta for dArkOS. **pocket-ui for
Android** has Pocket Media built in under Settings → System → **Pocket Media**, so it needs no download there.

- **Install** downloads Pocket Media over Wi-Fi, checks its signature and plays a short test clip before it counts as
  installed. A stopped download picks up where it left off; **B** cancels. Put your films in `Roms/Videos` and your
  music in `Roms/Music`.
- **What plays** on Linux handhelds: the new add-on plays H.264 films up to 1080p, H.265 (HEVC, 4:2:0) up to 1280×720
  upright or wide (up to 1080p on select Snapdragon handhelds), and MP3, FLAC, OGG, Opus and M4A music. 720p H.264 is
  still the safest pick on larger screens or slower handhelds, where 1080p and H.265 can stutter occasionally. HDR
  films may look pale. AV1 video and DTS sound don't play. For common format or size limits on Linux, Pocket Media
  tells you why a file won't play; sometimes you'll just see "This file can't be played."
- **Without Wi-Fi:** copy `addons.json`, `addons.json.sig` and the package file onto your card in the same folder as an
  offline update ([Updates](updates.md)), such as `Roms/pocket-ui` on your games card. The page finds them there and
  installs offline.
- **Check for updates** checks for a newer add-on when you ask for it. Your current version stays until the new one
  passes its self-test.
- **Go back to the previous version** appears if a new version keeps stopping on different files.
- **Remove** deletes the add-on and frees its space. Your films, music and saved positions stay untouched.

**Using Pocket Media:** once installed (or turned on in Android), open **Pocket Media** from Home. Press **L1/R1** in
the library to switch between **Videos** and **Music**. Pocket Media remembers where you left off in unfinished films
and episodes, and only reads your files; it never changes or deletes them. While playing:

- **A:** play or pause. **B** (or **BACK** on Android): save your spot and return to the library.
- **Left / Right:** jump 10 seconds back or forward (hold to scrub along the bar). **Up / Down:** jump 1 minute in a
  film, or stop music playback and return to the track list.
- **L1 / R1:** previous or next track (in a film, asks once to confirm the previous or next episode). **L2 / R2**
  (Linux only): jump between chapters in films that have them.
- **Y:** in a film, cycle screen fits and the CRT look.
- **X:** open audio tracks and subtitles in a film, or shuffle and repeat in music.
- **SELECT:** turn the screen dark while music keeps playing. **START:** show or hide the controls bar while a film is
  playing.

In Pocket Media's list, press X for **Play on after waking up** (**Off** by default, on both Linux handhelds and Android). When **Off**, films and music stay paused after you open the lid or wake the handheld; press A to resume. When **On**, music or a film that was playing picks up on its own shortly after waking up, as long as sound is on the same output as when the handheld went to sleep. If that output isn't back within about 10 seconds of waking up, nothing starts on its own. Anything you paused yourself stays paused, and if wired or Bluetooth headphones were unplugged or disconnected, or you connected new headphones or a TV, it stays quiet. On PaperPlaneOS with Bluetooth headphones, playback stays paused even when **On**; press A to resume (wired headphones and speakers work as above).

On Linux handhelds, Pocket Media opens films and music in a separate process with no access to your other files or the
network. On TrimUI handhelds running pocket-ui's own card (**Brick**, plus **Brick Pro** and **Smart Pro**,
experimental), Pocket Media can run without one extra security filter used on other Linux systems, so only play films
and music from sources you trust there.

### Time

Settings → System → Advanced → **Time**:

- **Time zone:** browse by region and city (showing UTC offset and local time) or search with the on-screen keyboard in
  any supported language ("wien", "viena" and "vienna" all match Vienna, with or without accents).
- Changing your zone updates every clock immediately, including Home's top-right corner ([Home](playing.md#home)).
- The corner's clock reads 24-hour by default. For 12-hour time with AM and PM (1:28 PM), use Settings → Screen & sound →
  **Clock** ([Screen & sound](settings-sound.md#screen--sound)).
- **Network time:** shows whether Wi-Fi clock sync succeeded; press A to sync again.
- **Date and time:** lets you set the clock manually on offline handhelds. Press A for five fields (year, month, day,
  hour, minute on a 24-hour clock, with weekday underneath): Left/Right move fields, Up/Down adjust (hold to scroll), A
  saves, B cancels (touch taps work too). Automatically respects month lengths and leap years. Persists across reboots
  (tells you if hardware can't hold time). Network time stays active and takes over once you reconnect. While synced, the
  row shows **From network time**.
- **Systems that set the clock only from a time server** have no **Date and time** row, and on a handheld without Wi-Fi
  the page shows **Time zone** alone. The wrong-clock notes there ask for Wi-Fi.
- **Wrong-clock alert:** if the clock falls before 2026 or before your pocket-ui build date (common after a flat
  battery), an orange note warns you, since Play history, Night light and save timestamps depend on it. Set it manually
  (Date and time pre-fills the build date to save scrolling) or join Wi-Fi. Offline handhelds with a plausible clock show
  a gentler note ("it may be a little off") until set manually, and Home shows a one-time notice ~45 seconds after boot
  if the clock is clearly wrong.
- Adjusting the clock never inflates play time: active game timers run independently, and an already-running session
  keeps its original start date.

### Sleep & power

Settings → System → **Sleep & power** configures Screen off after, Sleep after, Switch off after sleeping, and Power
button short press / hold. Full table and behaviour: [Sleep & power settings](quick-settings.md#sleep--power-settings).

On experimental Pocket 6 and Nova, Screen off replaces Sleep and ROCKNIX manages the fan; see
[Other Retroid devices](other-handhelds.md#other-retroid-devices).

### Cartridge mode

Settings → System → Advanced → **Cartridge mode** (handhelds with a second card slot: Anbernic H700 models, R36S and RK3566
handhelds with TF2) turns a games card with a single game into a cartridge:

- **Power on** and that game starts right away, from your last moment when it has one, otherwise from the beginning.
  The games on your first card stay where they are.
- **Quit** in the pause menu reads **Save & power off** (or **Power off**): it saves like Quit and switches the handheld
  off. A game that ends by itself powers off too.
- **Shelf** in the pause menu (right above it) quits to your shelf instead and keeps the handheld on.
- **Hold any pad button** (B or SELECT, for example; Power and volume don't count) while the handheld starts to land
  on the shelf without starting the game.

It stays **Off** by default, so a card where you keep one game to try things out behaves as before. With more than one
game on the card, or none, the handheld starts as usual. As with [On start](settings-playing.md#on-start), a game
that ended with an error, a crash or a start after an update brings you to the shelf instead. Not in pocket-ui beta for
dArkOS and not on Android.

### Battery

Settings → System → **Battery** shows your current charge, estimated runtime, 48-hour chart and per-console power draw:

- **Time left:** this page is the one place that shows it: "About 1 h 30 min left" on battery, "Full in about 45 min"
  while charging, or "Plugged in" when connected below 95% without charging. Everywhere else (the power menu, the pause
  menu, a game's card) shows the charge in percent or what a game uses an hour, never a guess at the time.
  - Where the battery reports its current and its size (such as the Retroid Pocket Mini V2, and the RG556: pre-alpha, at your own risk), the
    time comes from the draw of the last few minutes ("At the current draw of 850 mA, averaged over the last 10 min"):
    start a big game and the time follows within about three minutes. It counts down to the low-battery switch-off.
  - Elsewhere it comes from how fast the percentage falls ("At the current rate: 15% an hour, measured over the last
    40 min"), weighted toward the most recent 20 to 90 minutes of awake battery use (needs 20 minutes after boot or wake,
    ~6 minutes while charging; resets on sudden fuel-gauge jumps). When the battery reports its current and the draw
    changed a lot since (a game started after the menus), the page says "The draw just changed" until the rate has
    caught up, rather than an old rate's hours.
- **Graph:** opens on the last 24 hours; switch between 3, 6, 12, 24 and 48 hours with L1/R1. Charging shows in green;
  sleep or powered-off stretches appear hatched.
- **Live stats & console draw:** voltage, current, wattage and battery temperature, plus per-system estimates once
  you've logged 15+ minutes on battery ("PS2 uses about 9% an hour, 3.6 W" and estimated runtime).
- Sleep timers now live under Settings → System → [Sleep & power](#sleep--power) (linked below the graph).
- **Reset battery reading (X):** on the R36S, R36XX and other handhelds with the RK817 power chip (RK3326 and RK3566,
  pocket-ui OS and the pocket-ui beta for dArkOS) only. Use it when the level is clearly wrong, for example 0% on a full
  battery. pocket-ui asks first; A resets the reading and switches the handheld off (a game under Settings is saved
  first), B keeps everything. Switch it on again: the level is measured anew from the battery's voltage. The next
  start reminds you to charge it until it is full once; until then the percentage can be a few points off, because
  the chip relearns the battery's capacity on that full charge.

**Low battery.** At 5% on battery a pill over the game says so, with how to save now: press HOME and choose Save (the
shelf shows the same warning as a card). At 2% the game is saved and quit and the Pocket switches off by itself; the next
start says so: "The battery ran out, so the Pocket switched off. Metroid Fusion was saved first, right where you were."

The display and the low-battery safeguard check the Pocket's power inputs when the system reports whether they are
online. On models that only report the battery status, both use that status. Connected controllers have their own
battery readings and do not affect the Pocket's battery display or shutdown.

pocket-ui samples battery once a minute while running and stores 48 hours in `battery-history.bin` (~46 kB) plus
per-game draw in `battery-games.json` for [Battery in this game](pause-menu.md#battery-in-this-game). Data flushes every
10 minutes and on sleep/shutdown/exit (a sudden power cut can lose up to 10 minutes; damaged files auto-recover from
backup or start fresh).

### Backup & reset

Settings → System → **Backup & reset**:

![Backup & reset: back up saves or settings, and the backups made so far](pictures/backup.webp)

- **Back up saves:** copies battery saves, save states (all of `savestates` plus states beside ROMs), PS2/GameCube
  memory cards, Dreamcast memory cards, PSP saves, Wii/3DS saves and ScummVM saves into a timestamped folder under `/storage/roms/backup/pocket-ui-saves`
  (no ROMs or BIOS files). First A calculates size vs free space; second A copies while you stay on the page (B cancels
  cleanly without leftovers). Refuses to start if space is too tight.
- **Before re-flashing your OS card:** flashing wipes internal backups too (unless your games live on TF2). Copy
  `backup/pocket-ui-saves` off over File sharing to your PC first, then copy it back afterwards to restore.
- **Restoring saves:** press A on any **Saves** backup to preview changes, then A again to restore. Missing saves return;
  older files on the card are safely copied into a **Before restore** backup before updating; newer files on the card
  stay untouched while the backup keeps its copy. No restart needed.
  - A save that arrives while the restore runs (sync, a computer) stays too. If the power goes off, the next start finishes the
    file that was on its way or puts the old one back.
  - When a newer save on the card stays, **Continue** from the backup doesn't replace it either.
  - A PSP save is a folder of several files. It is put back as a whole or not at all, also when the power goes off
    halfway. If a file in it on the card is newer than the backup's, or pocket-ui doesn't know it, the folder stays as it is.
  - A backup from an older version can hold saves that belong to the original or to a [patch](patches-msu1.md). Restore asks
    whose they are before it changes anything. **Leave them in the backup** skips them, B cancels the restore.
  - While a PSP game runs, its saves can't be put back. Quit the game first.
- **Back up settings:** saves pocket-ui settings, Options pages and library metadata (statuses, notes, play time,
  favourites, recents) to `/storage/roms/backup/pocket-ui` (`backup/pocket-ui` over File sharing). Excludes ROMs, saves,
  File sharing passwords and RetroAchievements tokens.
- Existing backups list newest first (saves above settings) tagged **Backup**, **Before reset** or **Before restore**
  with size. Press A twice on a settings backup to restore (automatically backing up your current config first so it's
  reversible).
- **Reset settings** (press A twice): resets layout, appearance, motion, sounds, haptics, LEDs, sleep, Performance &
  fan, Curator and all console/game Options back to defaults after taking a safety backup. Keeps library notes, Sync,
  Tailscale, accounts, downloaded extras and skips first-start setup. If the card has no room, it tells you and changes
  nothing.
- Settings restores and resets restart pocket-ui automatically within a few seconds.

ROCKNIX's own settings and standalone PS2/GameCube/Wii/3DS configs in `system.cfg` aren't included.

## Help & tools

Settings → **Help & tools** holds this manual, the Tour, setup profiles, bug reporting and system info. ROCKNIX utilities
live under Settings → System → [Advanced](#advanced).

| Entry | What it holds |
|---|---|
| **Shortcuts** | One-page cheat sheet of the core shelf and in-game buttons, tailored to your handheld and look. Also opens with **X** from anywhere in Settings. See [Shortcuts](#shortcuts) |
| **Manual** | Read this entire guide right on your handheld. See [Manual](#manual) |
| **Tour** | 7 quick cards covering controls, Continue, saves, Quick settings, adding games, Settings and Big text. See [Features and the Tour](tour.md) |
| **How you like to play** | One-click presets (The shelf, Easy, Enthusiast or Choose for yourself) for pocket-ui's extras. See [How you like to play](#how-you-like-to-play) |
| **First-start setup** | Re-run the welcome wizard (language, Wi-Fi on Linux, games, layout) without touching games, saves or settings. See [Getting started](getting-started.md#3-first-start) |
| **Organize multi-disc games** | Finds disc sets and offers to create a single `.m3u` playlist for each set. Existing playlists and disc files stay in place. On Android, the folder must allow writing. |
| **Discord & feedback** | A QR code that opens our Discord on your phone, with the short address `discord.gg/sDqUV4M49g` to type instead. Say hi, ask questions and share feedback and ideas. The same page on every handheld and on Android. See [Discord & feedback](#discord--feedback) |
| **Report a problem** | Jumps to About with Report a problem highlighted; press A to save a diagnostic bundle into `pocket-ui/reports` on the games share ([Report a problem](troubleshooting.md#report-a-problem)); on Android it is **Share the report** or **Copy the report**. Also available from SELECT + START held |
| **Last restart** | Only after an unexpected restart, for 30 days: its six-character code (for example `D140AK`). Press A to read what happened, on which version and day. See [Last restart code](safe-mode.md#last-restart-code) |
| **Licences** | Android only: pocket-ui's licence and each emulator's, with where its source is, its commit and its patches, as a page of this manual (on pocket-ui OS the texts are in `/storage/pocket-ui/licences`, named under About) |
| **About** | Version, base OS (e.g. "pocket-ui OS 1.1.0 · built on ROCKNIX 20261202 (SM8250)" on SD images, or ROCKNIX version on add-on installs), game count, free space, IP, battery, log paths and open-source licences (`/storage/pocket-ui/licences`). Marks experimental Retroid models ([Other handhelds](other-handhelds.md#other-retroid-devices)). Includes **Report a problem** and **Open EmulationStation…** (with warning, [Safe mode](safe-mode.md#opening-rocknixs-own-menu); omitted on TrimUI Brick and Android) |

### Shortcuts

Settings → Help & tools → **Shortcuts** (or press **X** on any Settings list or category bar, right after **START**) puts
the everyday buttons on one calm screen, tailored to your handheld and active look (Easy omits letter jumps that do not
exist there). Press **B** to return to the exact row you opened it from, or **HOME** to go straight back to your shelf.

### Discord & feedback

Settings → Help & tools → **Discord & feedback** shows a QR code for the pocket-ui community on Discord. Point your
phone's camera at it to join, or type `discord.gg/sDqUV4M49g` in a browser. It's the place to say hi, ask questions and
share feedback and ideas. Found a bug? **Report a problem** gathers the details a bug report needs; the QR code there
downloads that report file, this one only opens Discord. Press **B** to go back.

### How you like to play

Sets all optional extras in one go (first start leaves stock defaults untouched so you can get playing fast). Pick with
Up/Down, press A to apply, and check the live summary below. See [Features and the Tour](tour.md) for every card.

- **The shelf:** *"Clean shelf, ready out of the box."* The defaults: Motion On, with Lens and Just Play ready on Home;
  Similar games, Versions, Pixel Path, Similar games beyond this device, Screen frames and On start → Last game all Off. Picking this later sets these back, On start and Screen frames included.
- **Easy:** same defaults paired with the [Easy](easy.md) layout.
- **Enthusiast:** *"Curator picks, play stats, Pixel Path and frames."* Enables all of Curator with its own row on Home, Pixel
  Path in the pause menu (overlay stays Off), Auto screen frames on every console and On start → Last game.
- **Choose for yourself:** *"Pick each feature with a preview: on, off, or later."* Walks through one preview card per feature with **On**, **Off** and **Later** (Up/Down + A,
  B goes back, START skips the rest).

Every toggle stays editable individually in Settings afterwards. Menu sounds, haptics and stick LEDs are left untouched.
For kids, use Settings → System → [Kids mode](kids-mode.md).

### Manual

Settings → Help & tools → **Manual** bundles this guide directly inside pocket-ui so it always matches your installed
version.

| Button | What it does |
|---|---|
| D-pad Up / Down, or either stick | Scroll (hold for smooth scrolling; sticks scale speed with tilt). |
| D-pad Left / Right | Page up / page down. |
| L1 / R1 | Previous / next page (wraps around). |
| A, X | Open the highlighted link (A) or hop to the next link on screen (X). |
| B | Go back to the previous linked page, or exit to Settings. |

Swiping scrolls on touchscreens, and every page remembers your scroll spot until restart. Button names render as inline
chips, screenshots are omitted, internal links open right inside the manual and web links print their URL. On
first-start screens, press SELECT to open the manual and B to return.

### Tools

Settings → System → Advanced → **Tools** launches ROCKNIX's built-in utilities (gamepad calibration, file manager,
removing `._` files, and emulator menus for consoles in your library) plus tools installed via package managers. Turn
**Show all system tools** on at the bottom of the list to see every ROCKNIX script, duplicate and custom script. Full
list: [Tools](extras.md#tools).
