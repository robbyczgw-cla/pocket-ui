# Getting started

This page walks you from a blank SD card (or existing ROCKNIX card) to your first game in pocket-ui. You only need a
computer once to set up the card.

> **Already playing on ROCKNIX, dArkOS or Android?** Read [Coming from ROCKNIX, dArkOS or Android](coming-from.md) to
> see what carries over for saves, states, favourites and settings.

## 1. Put pocket-ui on the card

Pick your handheld on the [install page](https://pocketui.xyz/install.html): it has the right file for every model and
its steps.

- **Anbernic (RG35XX, RG28XX, RG34XX, RG40XX, RG CubeXX, RG-SP):** download the ready-made SD card image (`.img.xz`)
  for your model and flash it to a spare microSD card with balenaEtcher or Raspberry Pi Imager (no need to unzip it).
  Flashing wipes that card; your handheld and your stock card stay untouched. Slide it into the first slot and power on:
  the first start sets up the card and restarts once on its own.
- **Retroid Pocket Mini V2:** the same kind of image, then one step in Retroid's boot menu: continue with
  [section 2](#2-start-pocket-ui).
- **R36S, AYN Odin 2, other Retroid models and RK3566 handhelds:** each has its own card and steps on the install page
  (the R36S keeps your original card in the second slot; some Retroid and Odin models need a one-time boot step first).
  More on [Other handhelds](other-handhelds.md).
- **TrimUI Brick, Smart Pro and Brick Pro:** unzip the TrimUI card zip onto an empty microSD card. Nothing is flashed
  ([pocket-ui on the TrimUI Brick](brick-index.md.inc)).
- **Android handheld or TV box:** install the app ([pocket-ui for Android](device-android.md)).
- **Already on ROCKNIX?** Keep your card and add pocket-ui with the **Ports installer** (see [section 2](#2-start-pocket-ui)), the two
  files right below, or [over SSH](../INSTALL-DUAL-BOOT.md).
- **On dArkOS?** Unzip pocket-ui beta for dArkOS into your card's `ports` folder and start it from Ports
  ([install page: dArkOS](https://pocketui.xyz/install.html#darkos)).

pocket-ui includes no games or BIOS files; bring your own.

### Fresh card: two files

If you already flashed the official ROCKNIX image yourself, you can add pocket-ui from your PC or Mac with no Wi-Fi and
no terminal:

1. New to ROCKNIX on the Mini V2? Follow [ROCKNIX's own guide](https://rocknix.org/devices/retroid/retroid-pocket-mini/)
   once (flashing + ROCKNIX's one-time bootloader step), then come back. Flash ROCKNIX 20261202 (pocket-ui is tested with it;
   newer ROCKNIX releases aren't supported yet), and **don't power on yet**.
2. Unplug and replug the card so your computer mounts the **ROCKNIX** drive.
3. Drop `mount-storage.sh` and `pocket-ui-seed.tar.gz` (from the pocket-ui card zip) into the root of that drive. Do not
   rename or unpack them. Safely eject the card.
4. Insert the card and power on. First boot looks like normal ROCKNIX while it expands the games partition and reboots.
5. On the second boot you'll see "pocket-ui: installing", then pocket-ui launches and cleans up the two setup files
   automatically.

Your games, saves and settings stay untouched. If pocket-ui doesn't launch, ROCKNIX boots normally and writes
`pocket-ui-install.log` on the drive explaining why (for example, a corrupted archive: recopy the tar and try again). The two
files stay until setup succeeds.

## 2. Start pocket-ui

pocket-ui OS boots from your microSD card right alongside Android, leaving Android and its data untouched. Retroid's
built-in boot menu picks which OS starts:

1. Insert the SD card while the handheld is powered off.
2. Hold **Volume Down** and press **Power**. Retroid's boot menu opens, showing "Boot mode: Android" at the bottom.
3. Use the volume keys to highlight **Switch boot mode** and press Power until it reads **Boot mode: Loader**, then pick
   **Start**. (Volume Up + Power does not launch pocket-ui on current Retroid firmware.)
4. First boot takes a few minutes and restarts once on its own before opening first-start setup (step 3 below).

Your choice sticks: from now on, powering on boots straight into pocket-ui whenever the SD card is inserted.

**What boot looks like:** you'll see Retroid's logo, a brief black screen, and then a dark boot screen with a "pocket-ui" progress bar while the system loads (~20 seconds) before your shelf appears. First boot shows "Getting ready for the first start…", and any boot taking over a minute shows "Still starting…". If startup takes longer than usual for a known reason, pocket-ui explains what it's doing after about 10 seconds: after an unexpected power-off it checks the GAMES drive first ("Checking the card after an unexpected power-off…", with a progress bar and time remaining), and with a large new library it shows "Reading your games…" until your shelf is ready.

**Switching back to Android:** hold Volume Down + Power, toggle **Switch boot mode** back to **Boot mode: Android**, and
select **Start**. You can leave the SD card in.

**Black screen with Boot mode: Loader?** Switch back to Android as above and check "If something goes wrong" in the
[install guide](../INSTALL-DUAL-BOOT.md). That guide also covers adding pocket-ui to an existing ROCKNIX card without
terminal commands: copy **Install pocket-ui.sh** into `roms/ports` over Samba (enable Samba in ROCKNIX's Network
Settings, open `\\<device name or IP>` on Windows or `smb://<device name or IP>` on Mac; see
[ROCKNIX's guide](https://rocknix.org/play/add-games/)), refresh gamelists in ROCKNIX (Start, Game Settings, Update
Gamelists), open **Ports** and run **Install pocket-ui**. It checks compatibility first and changes nothing if your
device isn't supported. To uninstall later, return to ROCKNIX's own menu (Settings → Help & tools → About →
**Open EmulationStation…**, or hold SELECT + START) and run **Ports → Uninstall pocket-ui**.

Re-running the installer repairs missing or damaged files even on the same version, while leaving a healthy install and
all your games and saves intact.

If pocket-ui isn't installed, ROCKNIX's own menu opens instead. If pocket-ui crashes repeatedly, it rolls back to the
last working version and then offers [safe mode](safe-mode.md); ROCKNIX's own menu only opens automatically if
pocket-ui cannot launch at all.

## 3. First start

On first launch, pocket-ui walks you through five quick screens: language, Wi-Fi, games, layout and coziness. Progress
dots sit at the top right. Navigation matches Settings everywhere: **Up/Down** moves between rows, **Left/Right**
changes values, **A** confirms and advances, **B** or **L1** goes back, and **START** skips the rest (inside a keyboard
or list, B, L1 and START belong to that screen). Hit **L2** on any step to switch **Text size** between Normal and Large immediately (marked **L2
Aa** at top right, **Aa Large** while it is Large). You can re-run setup later in Settings → Help & tools → **First-start setup**.

![The first start: choose the language, then a few short steps](pictures/first-start.webp)

1. **Your language.** Use Left/Right to preview **English**, **Deutsch**, **Español**, **Português (Brasil)**,
   **Français**, **Italiano**, **한국어**, **简体中文**, **Tiếng Việt** or **日本語** live under the cursor (defaulting to ROCKNIX's language; in Spanish it reads
   **Bienvenido a tu Pocket**; see [Language](language.md)). Nothing is saved until you press **A** ("Get started") to take it; press **B** ("Restore") at any time to go back to the previous language. Below it sit **Text size**, **Normal** or **Large** (also
   switched anywhere with L2), and **For a child** (toggle with Left/Right or Y to launch Kids Mode setup after your games). Press **A** ("Get
   started") from any row to continue, or **SELECT** to open this manual on the handheld (B returns).
2. **Wi-Fi.** Pick a network and hit A to connect (if already connected, A continues). A successful connection shows
   "Connected to Home" and moves on automatically. Below the network list sit **Other network…**, **Wi-Fi country**,
   **Time zone**, **Scan again** (or X), and **Next** (**Continue offline** when disconnected). Time zone is guessed
   automatically and shown with local time ("Vienna, 22:41"); press A to change it. Setup only prompts for a city if it
   cannot guess unambiguously (see [Time zone](#time-zone)). Handhelds without Wi-Fi show the time zone picker here
   instead.
3. **Your games.** Shows what pocket-ui found ("Found 81 games" plus per-console counts), or explains how to copy games if the
   card is empty. Choose **Next** (or **I'll add games later**), or open **Add more…** for system folders and file
   sharing ([Add games](#5-add-games); press B to return). Unrecognised folders and disc games with missing tracks are flagged cleanly
   on their own lines. **Box art** is a single toggle (**On** by default; only game names are sent while online, with
   finer controls in [Box art & downloads](extras.md#box-art)). Below it, **Real box pictures (ScreenScraper)** downloads
   real spines, labels, box backs and manuals from ScreenScraper.fr after regular box art (**Off** by default; no
   account needed, though you can sign in later under Box art & downloads). Press **A** to open its setup page, where you can
   tick each item (spines, labels, box backs and manuals) individually with **A** while viewing a real preview beside the list
   and a note explaining what is sent. Press **START** (Turn on) to enable your choices, or **B** (Not now) to leave it off.
   **Real box backs** starts unticked so flipping a box over shows pocket-ui's own back with your game progress
   ([ScreenScraper](extras.md#screenscraper)). Pressing **A** on the row while it is on turns it off. Nothing downloads
   until you leave this screen. Both rows are hidden on handhelds without Wi-Fi.

   On **pocket-ui for Android**, **Read your games** opens right after the welcome when the app can't read your files yet.
   Press **A** to allow it in Android's settings, **X** to pick a single folder, or **B** (Later) to look around first. Both
   ways stay on this page and under Add games.

   **pocket-ui for Android** follows this with **Your handheld** on the same step (no extra progress dot): **Start on the
   shelf** sets pocket-ui as your Home app so your handheld boots straight to the shelf and HOME in a game opens the pause menu.
   It starts **Off**, and Android asks you to confirm once if you enable it. A note below points to
   Settings → System → **Android extras** for more options. The page opens focused on **Next**, so pressing A
   through first-time setup won't accidentally trigger Android's Home app prompt. When you re-run first-time setup later,
   newly detected emulator apps on **Your games** are only selected if you switch their row on.
4. **How your games stand.** Previews each shelf layout using your own library (or sample games on an empty card). Use
   Left/Right to compare layouts (Easy notes "One big game at a time, simple menus."). Press Down once to reach **Order**
   beside the layout name (**By console** by default, or **By series** to give each series its own shelf; see
   [Shelves by series](playing.md#shelves-by-series)). Further down, adjust **Style** (Barlow or [Retro](theme.md#style)), **Theme** (eleven colour themes or the 80s, 90s, 2000s, Firefly and Night Express rooms, shared across both styles) and
   **Appearance** (Dark, Light or Automatic), seeing every change live. Press **A** ("Next") from any row to keep
   your pick and continue, or B to go back to your games.
   On Linux, press **X** for **Easy + Quick** to skip the next question and go straight to your shelf. You get one large game at a time,
   quick starts and [Last game](settings-playing.md#on-start) on power-up. **Continue where I quit** turns on too,
   so games that support it resume where you left off. Hold **B** at startup to open the shelf instead.
   A short note below reminds you that layouts can change anytime in
   Settings → Look and that optional downloads live in Settings → Games → Box art & downloads. See [Playing](playing.md#looks) for all four looks.
5. **How cozy should it be?** Pick a preset instead of toggling effects one by one: **Plain** (quick starts, no case
   sounds or extras), **Cozy** (the default: opening cases, console start animations and sounds, time-of-day lighting,
   evening TV glow, old-TV switch-on/off, stickers, printed discs and sealed new games) or **Everything** (Cozy plus
   live attract-mode demos on the Cabinet TV for unplayed games, which uses extra battery). Press **A** ("Finish") to
   go straight to your shelf, B to go back, or START to finish unchanged. If you re-run setup after customising individual toggles,
   a fourth row called **As now** is selected by default so pressing **A** keeps your exact mix. Below the presets sits one
   more row, **Seasons in your room** (where supported), set to **Off** on a new handheld. Press Down to highlight it and
   Left/Right to pick Off, Lights only or On, with a live preview beside it. Pressing **A** on this row keeps your current
   cozy settings; to apply a preset instead, highlight that preset and press A. Every effect remains individually toggleable in
   Settings › Look › [Cozy extras](settings.md#cozy-extras) and Game start animation; **Lived-in shelf** is always
   opt-in there.
   The line at the bottom names the button that opens the menu during a game, where you save, load and quit.

That's it: your games are next. The hints at the bottom of every page say what each button does there, and Settings → Help & tools →
**Shortcuts** lists the rest by the names printed on your handheld.

If you turned on **For a child**, Kids Mode setup (PIN, allowed games, colour, time limit and max volume) takes the
place of the remaining steps and finishes on the child's shelf ([Kids mode](kids-mode.md)). Pressing B on its first
page returns to normal layout setup; if the card has no
compatible games yet, Kids Mode is skipped so you never land on an empty shelf (set it up later in Settings → System →
Kids mode).

If you have pocket-ui on a second device, **Pocket Sync** lives in Settings → System → Pocket Sync (the first
start doesn't ask about it).

No pad at hand? In **pocket-ui for Android** every key on the first start's hint bar is a button too, and on Your games
a tap on a row selects it (a second tap does it), so the first start reaches your shelf by touch alone.

If the battery dies or you reboot mid-setup, first start resumes right at the step you reached.

First start skips long feature tours and lets features introduce themselves naturally. Whenever you want to customise
presets or explore everything, open Settings → Help & tools → **How you like to play** (The shelf, Easy, Enthusiast or
card by card) and [Tour](tour.md).

When pocket-ui starts inside another system, on a TrimUI handheld's other card or on dArkOS, set up Wi-Fi and time there.
The first-start welcome then leads straight to your games.

### Time zone

pocket-ui guesses your time zone while the Wi-Fi screen is open and shows it on the bottom row alongside the current local time.
It never contacts any web service for this, so no location data leaves your handheld. It checks these sources in order:

1. **The system's existing time zone**, if it isn't UTC and someone already set it. The default zone on a fresh image
   (New York) doesn't count, so the next two rules decide.
2. **Your Wi-Fi country code.** The Wi-Fi chip tracks which country's channels it may use (often learned automatically from
   your router once connected). For countries with a single time zone, such as Austria or Germany, pocket-ui sets it right away.
   For countries with multiple time zones (the United States, Canada, Australia, Brazil, Russia, Mexico and a few others),
   setup opens a list of that country's cities right after Wi-Fi.
3. **Unknown location:** right after Wi-Fi, setup shows "Couldn't tell where you are".

When prompted, choose between two options below the card: **Looks right** (or **Keep UTC**) keeps the suggested zone, while
**Choose another…** (or X) opens the full region list with a search bar at the top (the same list as Settings → System →
Advanced → [Time](settings-system.md#time); press L1 to clear search). Country city lists end with **Other places…**, and **B** returns
to the Wi-Fi screen. Setup only asks once: after you confirm, returning to Wi-Fi later won't trigger the prompt again. You
can also press A on the **Time zone** row of the Wi-Fi screen anytime to pick a zone manually.

Your Wi-Fi region is only a hint: a handheld bought abroad may still carry another country's code, so double-check the
city shown. The clock syncs automatically from the internet whenever Wi-Fi is connected (toggleable in Settings → System →
Advanced → Time). Without Wi-Fi, you can set the date and time by hand there ([Date and time](settings-system.md#time)).

## 4. Connect to Wi-Fi

Settings → Connections → **Wi-Fi**, or the Wi-Fi step of the first start.

1. pocket-ui scans for networks. The line under the title says which network you are connected to, how strong
   it is here and the Pocket's address. The list shows the connected network first, then the others by signal
   strength, then saved networks that are out of range. Each row says **Connected**, **Connecting…**, **Saved**,
   **Saved, out of range**, **Password** or **No password**. A network only says **Connected** once it has given the
   Pocket an address and things online work.
   If the first row says **This network wants a sign-in**, the network (a hotel, a train) wants its page done
   first: see [Hotel and train Wi-Fi](hotel-wifi.md).
2. Choose a network and press A ("Connect").
   In the first start, a network that connects shows "Connected to Home" and the setup goes on by itself. A on the
   connected network is Continue.
3. For a network with a password, type it on the on-screen keyboard:
   - D-pad: move between keys
   - A: type the selected key
   - B: delete the last character (with nothing typed, B goes back to the list)
   - X: Shift, for one capital letter
   - Y: switch between letters and symbols ("?123" / "abc")
   - START, or the **Connect** key: connect

   The password is shown in plain text while you type.
4. Connecting can take up to a minute. The result appears under the title, for example
   "That network is out of range. Scan again." or "The network took too long to respond. Try again." When the network
   refuses the password, the keyboard opens again with what you typed and "Wrong password. Try again." above the keys:
   B takes letters off the end, L1 empties the field, START tries again. The network doesn't keep the refused one. On the list, B goes back.

If the Pocket is already connecting to the network you chose, it waits for that connection (up to 50 seconds) instead of
starting again. Choosing a different network leaves the previous one first; a newly typed password replaces an old
attempt. "Wi-Fi isn't ready yet" means the radio or network service is still starting; try again in a moment.

The **Scan again** row (or X) refreshes the list. The status line under the title always tells you what happened:

- **Wi-Fi is off. Press A to turn it on.** The radio is off (switched off in quick settings or blocked at boot). Highlight
  the first row, **Wi-Fi is off**, and press A to turn it on. The list is empty because Wi-Fi is off, not because no networks
  are nearby. If it fails to turn on, the line says "Couldn't turn Wi-Fi on. Press A to try again."
- **Couldn't search for networks. Try again (X).** The scan itself failed because the system's network service didn't respond.
  Press X to try again. Right after boot, or right after turning Wi-Fi on, pocket-ui retries automatically after a few seconds.
- **No networks found. Press X to scan again.** The scan finished, and no Wi-Fi networks are in range.

Quick settings and this page show the same state: switching Wi-Fi in one shows in the other. The network is remembered and reconnects when the
system starts. If the connection drops while pocket-ui runs, it reconnects by itself (see
[Troubleshooting](troubleshooting.md#questions)).

### Saved networks, hidden networks, the Wi-Fi country

- **A on a saved network** opens a small menu: **Connect** (without asking for the password again; if the saved
  password no longer works, the keyboard comes up) or **Forget**.
- **Y on a saved network** asks "Forget …? Press Y again." Y again forgets it (the password goes with it); B keeps
  it. To use it again, connect and type the password.
- **A network that stays on Connecting…**: the Pocket keeps trying a saved network by itself, for example after the
  router's password changed. After a minute the line under the title says "… isn't letting this Pocket in. Press A to
  type the password again." and the row says **Not answering**; A opens the keyboard.
- **Other network…**, the second-to-last row: for a network that doesn't show its name. Type the name, START, then
  the password, START. Leave the password empty for an open network.
- **Wi-Fi country**, the last row: **Automatic** (the default) uses the country the Wi-Fi chip reports, shown
  in brackets. Choose your country when networks on some 5 GHz channels don't show or connect. L2/R2 jump to the
  next or previous letter. The choice is kept across restarts.

A saved Wi-Fi network opens its Connect / Forget menu with A. B closes that menu back to the same network
on the list; another B returns to the previous first-start step. When another Wi-Fi network is already connected,
choosing a saved network that a fresh scan cannot find leaves the current connection in place and says it is out of
range. Hidden networks still get a connection attempt, since their absence from a scan does not mean they are
unavailable.

## 5. Add games

### Nothing on the SD card yet: the starter pack

A card with no games shows **No games yet** on Home, with **Get the starter pack** (A) and **Add games** (X) for your own. The pack is
a handful of small games that their authors share for anyone to play, from Game Boy to Super Nintendo, Mega Drive and GBA. You can
also open it from Settings → Games → Box art & downloads → **Starter pack**.

1. If you're offline, Home shows **Connect to Wi-Fi** (press A to open Wi-Fi settings, and B to return). On Android, connect
   in Android's own settings. There, and on a handheld without Wi-Fi, **Add games** comes first while the pack can't be
   downloaded.
2. Press A on **Get the starter pack**. Choose **Get all** to download every game, or press A on a single title to grab just
   that one (Up/Down move through the list). Each file is verified and placed into its console's folder (for example
   `roms/gb`), and the games appear on your shelf automatically. Pressing B during a download cancels it; games that
   already finished stay.

**Add games** works online or offline and shows all the ways to copy your own files. **Look around** (B) hides the prompt
and lets you browse the empty shelf; press A to bring it back or START to open Settings. The prompt reappears on your next
boot as long as the card stays empty. If your card contains files pocket-ui can't read (such as a `.rar` or an incomplete copy),
Home flags it and pressing **Y** opens [Game check](game-check.md) to show each file and how to fix it.

Nothing is downloaded until you press A to confirm, and existing files are never overwritten. Each game's card (X) credits its author and
licence; [the credits](../STARTER-PACK.md) list them all.

### Where your games go

Games go into the `roms` folder, **one folder per system**, for example `roms/gba` for Game Boy
Advance or `roms/snes` for Super Nintendo. The folder names are the ones ROCKNIX uses; the
[Systems](systems.md) page lists the common ones.

- Put game files **directly** into the system folder. One level of subfolders is read as well, the way a folder per game
  is usually kept: a subfolder with a single game in it shows as one game named after the folder (a disc game with its
  `.cue`/`.bin` files, or a game with an `.m3u` playlist for several discs, see [Games on several discs](systems.md#games-on-several-discs)); a subfolder with several games shows each of
  them. Folders starting with `.` or `_` and anything two levels down are not read.
- Each system accepts the file types ROCKNIX lists for it. Other files are ignored.
- Names are tidied on the shelf: tags such as "(USA)" or "[!]" are hidden, a version number at the end is dropped ("Pipes.v1.02"
  becomes "Pipes"), and "Legend of Zelda, The" becomes "The Legend of Zelda". A release number in front from an old
  scene set goes too ("0902 - MegaMan & Bass" and "1572-Super Metroid" show as "MegaMan & Bass" and "Super Metroid"),
  while titles with numbers keep them ("1943 - The Battle of Midway", "2048", "007 - GoldenEye"). Underscores show as
  spaces. Only the shown name changes: your files keep their names, so saves stay where they are. When two games of a system would end up
  with the same name, each keeps what tells it apart: "Tobu Tobu Girl (Europe)" and "Tobu Tobu Girl (World)", else the
  file type ("(ZIP)") or the folder it is in.
- A disc game (`.cue` or `.gdi`) whose track file is missing is not on the shelf: it could not start. Add games
  names it ("A file is missing: ...", see below); once the file is there, the game appears. The track files of a disc (`.bin` next to its
  `.cue`) are part of that game, not games of their own.
- BIOS files, for the systems that need them, go into `roms/bios`: your own. [Game check](game-check.md) says what's missing.

### The systems grid

![Add your games: one tile per system, file sharing and From your phone](pictures/add-games.webp)

Settings → Games → **Add games** (and the "Add your games" step of the first start) shows a tile per system: its
console, its name and its folder, for example `roms/gba`. A system that already has games shows a tick and how
many.

- The popular systems come first: Game Boy, Game Boy Color, Game Boy Advance, NES, Super Nintendo, Mega Drive,
  PlayStation, Nintendo 64, PSP, Nintendo DS, PlayStation 2, GameCube and Dreamcast. Any other system that has
  games follows them.
- The last tile, **All systems**, opens every system ROCKNIX can start (A on it; A again closes the list). Systems
  without a console picture show a plain cartridge.
- Move with the D-pad (L1/R1 jump three rows); the grid scrolls with the selected tile, including on a small screen. Under the grid, the selected system shows its folder, the file
  types it takes, and whether it needs a BIOS: "Not needed", the files it needs and whether they are in
  `roms/bios` (in red while one is missing), or, for systems pocket-ui knows nothing about, that a BIOS would go
  into `roms/bios`.
- The game counts are read when the page opens and again on a button press.
- **Ways to copy games:** press Down past the last row to reach **File sharing** and **From your phone** (depending on what
  your handheld supports). Use Left/Right to pick one and A to open or toggle it. See also [Second card](copy-games.md).

### Over Wi-Fi (file sharing)

BaseOS H700 Edition and the TrimUI card have no file sharing. Press **Y** (**From your phone**) there: the page opens on your
phone or in a computer's browser. Or put the card in your computer and copy into its `Roms` folder. The steps below are for
pocket-ui OS on ROCKNIX.

1. Open Settings → Games → **Add games** (or the "Add your games" step of the first start). Without a network, the
   right side names the way that works on your card. With Wi-Fi but sharing off, it says "File sharing is off" and how
   to turn it on, without an address yet.
2. Press X ("Turn on file sharing"). The right side under the grid now shows the address, a user (`pocket`) and a
   password made for this Pocket.
3. On your computer, open the address shown on the screen and log in with that user and password:
   - macOS: Finder → Go → Connect to Server, `smb://<address>/games-roms`, "Registered User".
   - Windows: `\\<address>\games-roms` in Explorer's address bar. Your handheld doesn't show up by itself under Network in
     Explorer: type the address.
   - Linux: `smb://<address>/games-roms` in the file manager.

   The share opens the `roms` folder. Only that folder is shared: pocket-ui's settings, system
   updates and logs are not reachable over the network. Everything inside `roms` is
   there, including `bios`, `savestates`, `ports` and `PortMaster`, so anyone who knows the password can change them.
   PortMaster games take their own files in their folder inside `ports`. The `screenshots`
   folder is shared: that is where [screenshots](playing.md#screenshots) taken in a game end up.
4. Copy your games into the right system folders.
5. Press X again ("Turn off file sharing") when you're done. Otherwise it stays on even after a restart and resumes automatically whenever your handheld connects to Wi-Fi.

The password stays the same for this Pocket. BIOS files go into the `bios` folder of the share. Anyone who has the
password can add or change files there, so keep it to yourself.

### With the SD card in a computer: the GAMES drive

The ready-to-flash RG28XX and RG35XX 2024 cards, 16 GB or bigger, have a **GAMES** drive: put the card in your computer and drag your games
in ([The GAMES drive](games-drive.md)). On other cards, use file sharing, or a second card on a handheld with a second
slot: Windows and macOS can't write to the card's STORAGE part. BaseOS H700 Edition and the TrimUI card open on any
computer: copy into their `Roms` folder. The R36S plays from your original card in TF2, so its games go there.

Without Wi-Fi there's also a second card on a handheld with two slots: [Second card](copy-games.md).

### Existing gamelists

For a full migration guide (including saves), see [Coming from ROCKNIX, dArkOS or Android](coming-from.md). This section covers gamelists only.

If your games come from another handheld system that uses `gamelist.xml` files, copy each console's `gamelist.xml` alongside its games.
pocket-ui reads the titles, descriptions and art listed there without modifying the file (unless you delete a game from the card, which removes its entry). See
[Your gamelists](library-files.md#your-gamelists) for details.

### When new games appear

pocket-ui scans your game folders on startup. To get you to the shelf quickly, it displays your cached library first and scans for changes in the background; games you added or removed appear or disappear within about a second. Your library also refreshes whenever you exit a setup screen opened from Settings (such as Settings → Games → Add games). If a game doesn't appear, check that it sits directly inside the right console folder and uses a supported file format. Add games lists any unrecognised folders and disc games missing track files.

If a game's file was removed from the SD card (for example deleted or moved over file sharing), pocket-ui shows "*Game* can't start: its file … is no longer there" and refreshes your library.
