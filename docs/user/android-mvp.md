# Android preview

pocket-ui for Android brings the same cozy shelf and built-in game player to Android handhelds. It has one view, made
for handhelds with a built-in pad or a controller: everything works with the buttons, and the hints at the bottom of each
page can be tapped too. Built-in player cores include mGBA and arqGBA (GB/GBC/GBA), Gambatte (GB/GBC), Nestopia (NES and
Famicom Disk System), bsnes (SNES), Gearsystem (Master System/Game Gear), ClownMDEmu (Mega Drive),
PicoDrive (32X), Beetle WonderSwan, Stella (Atari 2600), Beetle PCE Fast (PC Engine and PC Engine CD), Beetle NGP (Neo Geo Pocket/Color), Handy (Atari Lynx), PCSX ReARMed ([PlayStation](#playstation)),
YabaSanshiro (Saturn), melonDS DS and DSperate (Nintendo DS), PPSSPP (PSP), Mupen64Plus-Next (N64) and Flycast
(Dreamcast). PS2, GameCube, Wii, 3DS, Xbox and arcade games launch straight into installed
[emulator apps](#games-in-other-emulator-apps). No games, BIOS files or keys are included.

The guide on the device (Settings → Help & tools → **Manual**) covers the everyday things: [pocket-ui on your Android
handheld](android-index.md.inc), the [Quick manual](android-quick-manual.md.inc), [Playing](android-playing.md.inc) and
[Settings](android-settings.md.inc). This page has every detail.

In setup and Settings, tap a row to highlight it, then tap it again to open it or change its value.
Swipe up or down to scroll. Tap a layout preview, a choice like **By series** or a keyboard key directly.

## Your games

- **ROMs folders:** a folder called `ROMs` with one folder per system inside it (`ROMs/gba`, `ROMs/psx`), in the device's
  storage or on a memory card, and BIOS files in `ROMs/bios`. pocket-ui finds every `ROMs` folder by itself once Android
  allows it **access to all files**, and reads the games where they are. M3U and CUE disc sets group into one game.
- **Read your games:** while Android doesn't allow that access and no folder is picked, a page says what it is for: **A**
  opens Android's page to allow it, **X** opens Android's folder picker (**Pick a folder**). Either can be tapped at the
  bottom. Once access is allowed or a folder is picked, the page is gone. On Android 8 to 10, Android asks for the
  **Storage** permission instead of All files access; if you picked "Don't ask again", **A** opens app settings so you
  can turn on **Storage** under **Permissions**.
- **Pick a folder…:** Settings → Games → **Add games** shows the tile **Pick a folder…** ("Choose any folder on this device"):
  **A** opens Android's folder picker any time, for a games folder pocket-ui doesn't find by itself. The first
  start's **Your games** offers it too, beside the games folders other apps keep.
- **Picked folders stay** across restarts. With access to all files allowed, pocket-ui reads a picked folder in place, like
  a `ROMs` folder. Without it, pocket-ui reads the folder through Android: the games show up and play the same, but a big
  game or a disc game is copied into the app's own storage the first time you start it (a bar with **Cancel** shows, and
  later starts are quick). Game check can't check those files, and Pocket Sync leaves those games out. A folder read
  through Android stays read that way. If Android stops letting pocket-ui read a folder (a memory card taken out, for
  example), pick it again.

### Coming from the Mobile view

Earlier versions also had a touch-first Mobile view. If you used it, the update opens pocket-ui with your games folder,
your choices (language, light or dark, look, colours, letters, text size, button symbols, motion, Cozy extras),
favourites, case stickers, play history, saves and save states, your emulator app choices (Settings → Games →
**Emulators**) and your Android games. Covers come back by the game's name. There is nothing to do.

## First start

The first start asks for your language, finds your games (**Your games** offers the games folders other apps keep, and
**Pick a folder…**), spots the emulator apps you have installed for the systems pocket-ui doesn't play itself (and links to
the official page of a missing one; it never downloads apps itself) and lets you pick your look. An app you already chose
for a system stays chosen, even when it isn't installed right now: the game says so instead of switching to another app.
Menus come in English, German, Spanish, Brazilian Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese and
Japanese. Run it again any time with Settings → Help & tools → **First-start setup**.

## On the shelf

The shelf stays in landscape (either way up). Real 3D game cases, printed discs, cartridges, Cabinet TV previews,
stickers, shelf decorations, Cozy extras, Seasons, the 80s, 90s, 2000s, Firefly and Night Express rooms, Curator, [Easy](easy.md),
[Continue](continue.md#on-android) and [RetroAchievements](#retroachievements) all work on Android.

- **Covers:** front covers download by themselves when online, with no account. Settings → Games → **Box art &
  downloads** adds ScreenScraper for spines, cartridge labels, descriptions and manuals.
- **Your own cover:** on a game's card, select **Details → Artwork & match → Choose cover…** to use Android's photo picker (no
  storage permission needed). PNG or JPEG up to 8 MB; pocket-ui shrinks it to at most 1024 pixels on the longest side, and
  it shows at once on the shelf, the case and the spine. **Reset to automatic** brings back the usual cover; pocket-ui keeps
  a copy of a replaced or reset cover, as the web companion does. Cancelling or a picture it can't read leaves the cover as
  it was and says why.
- **Android games:** Settings → Games → **Android games** puts Android apps you choose on their own **Android** shelf beside
  your consoles, in a case with the app's icon. "Looks like a game" is only Android's guess: you decide. Android games keep
  their own progress and have no save states.
- **Home app:** Settings → System → **Home app** makes pocket-ui your handheld's Home app (Android asks once), so it starts
  on the shelf after switching on. pocket-ui never sets itself on its own.
- **From your launcher:** the Continue widget, the shortcuts on the icon and the Quick Settings tile start your last game in
  one tap ([From your Android launcher](continue.md#from-your-android-launcher)).

## In a game

**Back** (or **HOME** on controllers that send it) opens the pause menu: **Continue**, **Save** and **Load** (eight slots with pictures),
**Earlier** (when it has moments), **Disc** (for a game of several discs), **Options**, **Achievements** (when signed in)
and **Save & quit**. On the top-level Home shelf, **Back** opens **Quick settings** (brightness, volume and **All apps**); inside menus and system game lists, **Back** steps back one level just like **B**. **Save & quit** writes a moment to continue from before it closes (Android's Home saves too), keeping
separate moments even when two games share a file name in different folders, and keeping multi-disc CUE/BIN and M3U games
under one Continue entry. The game closes only once its save is confirmed. If it can't be, the game stays open, the menu says
why, and its last row reads **Quit without saving** for as long as that menu is open. **Continue** goes back to the game and
the row is **Save & quit** again.

- **Options:** **Picture** keeps the same scaling, looks and screen frames as pocket-ui OS ([Screen options](options-screen.md)),
  plus **Resolution** on handhelds measured for it. **Controls** adds **Hold to toggle**, and **Speed & rumble** sets
  fast-forward speed, **Fast-forward button**, **Fast-forward mode**, **Rewind**, **Rewind button**, **Earlier states**,
  **FPS** and **Rumble**. You also get **Zoom**, **Screenshot** (saved to Settings → Games → **Screenshots** and the
  game's card) and **Restart game** (press **A**, wait for the prompt, then press **A** again to reset from the start).
  **Cheats** loads your own `.cht` file first, then the cheat database from Settings → Games → **Box art & downloads**,
  for Game Boy, Game Boy Color, Game Boy Advance, NES, SNES and Saturn (saved per game and core).
- **Recovery:** if an older moment can't resume, or your in-game save is newer, the game says so and keeps that moment under
  **Load**, also across app updates. A failed load keeps the moment before it intact.
- **A and B:** in menus they follow your handheld's own Android setting (on the Odin its Controller style). Settings →
  Controls → **Buttons** has **Button symbols** and **Game buttons**. In a game the right button is the console's A on
  Odin, Xbox and Switch style pads. A handheld whose own setting makes the right button send A (a "Nintendo" switch on
  Retroid or Anbernic) needs **Game buttons: Nintendo**: on **Auto** a pad of unknown make counts as Xbox (A at the
  bottom). Xbox, PlayStation and Nintendo pads always keep their places.
- **Every input:** analogue L2/R2 triggers and L3/R3 stick clicks work (resting a trigger halfway won't fire it). Game
  rumble goes to the handheld's own motor when its built-in pad has none of its own. PlayStation games get a DualShock;
  if sticks or rumble stay dead after **Continue** (a moment from an earlier version, or with SwanStation), save inside
  the game, choose **Options → Restart game** and load that save.
- **Multiplayer:** a Bluetooth or USB controller you plug in or pair becomes Player 2 to 4 while your built-in pad stays
  Player 1 (single-player games take any pad). A pad that disconnects gets its place back when it returns.
- **Touch controls:** with no pad found, a game shows touch controls; they hide at the first button press, and a double
  tap brings them back. On DS a touch is the stylus.

Nintendo DS (melonDS DS or DSperate) plays in pocket-ui's own player, and so do PSP (PPSSPP), Nintendo 64
(Mupen64Plus-Next), Dreamcast (Flycast) and Saturn (YabaSanshiro), which are still **experimental**: speed, sound and
Continue can vary by game and handheld, so don't keep your only copy of your progress in moments there. On DS both screens
are shown; N64 has its Z and C buttons; PSP shows its own cross, circle, square and triangle symbols.

**Saturn and Dreamcast:** Saturn needs `saturn_bios.bin`, `sega_101.bin` or `mpr-17933.bin` in `ROMs/bios` (CUE/BIN, ISO,
CHD, M3U). Dreamcast boots with a built-in BIOS, or with `dc_boot.bin` / `dc_bios.bin` and `dc_flash.bin` in `ROMs/bios` or
`ROMs/bios/dc` for better compatibility (GDI, CUE/BIN, CDI, CHD, M3U). Run **Game check** after adding BIOS files.

**32X, PC Engine CD and Famicom Disk System:** 32X games go in `ROMs/sega32x` or `ROMs/32x` (`.32x`, `.bin`, `.md`,
`.zip`, `.7z`) and need no BIOS. PC Engine CD / TurboGrafx-CD games go in `ROMs/pcenginecd`, `ROMs/pcecd` or
`ROMs/tg16cd` (CUE/BIN, CCD, CHD, M3U) and need `syscard3.pce` in `ROMs/bios`. Famicom Disk System games go in
`ROMs/fds` (`.fds`, `.zip`, `.7z`) and need `disksys.rom` in `ROMs/bios`; press **L1** to flip the disk and **R1** to eject
it. Without the BIOS, the game says which file it needs instead of starting.

## Game check

Settings → Games → **Game check** looks at your games offline without touching or deleting anything, the same as on the
other handhelds ([Game check](game-check.md)): missing BIOS files, discs missing a track, empty files and zips that won't
start, the same game twice, and files in the wrong folder. Games in a folder read through Android can't be checked.

## PlayStation

PlayStation runs inside pocket-ui's built-in player on **PCSX ReARMed**:

- **Formats:** `.cue`/`.bin`, `.chd`, `.pbp`, `.iso` and multi-disc `.m3u` inside `psx`, `ps1` or `PlayStation`
  (case-insensitive track names match automatically).
- **Storage:** games in a `ROMs` folder, or in a picked folder pocket-ui reads in place, start from where they are. From a
  folder read through Android, a disc game is copied into the app's own storage at its first start (a bar with **Cancel**;
  later starts are quick; keep all disc files inside or below the `.cue`/`.m3u` folder).
- **BIOS:** optional. The built-in BIOS works out of the box; a real `scph5501.bin` in `ROMs/bios` helps tricky games.
- **Multi-disc:** Pause → **Disc** when a game asks for the next disc.
- **In DuckStation:** pick it on a game's **Runs on** page if you like. Games made of several files (`.cue` with its
  `.bin` tracks, `.m3u`) open there from their folder, so allow DuckStation All files access in Android's settings.

## Games in other emulator apps

PS2, GameCube, Wii, 3DS, Xbox and arcade games sit right on your shelf and launch straight into their dedicated Android apps.
Exit the game there and you're right back on your shelf (Continue covers pocket-ui's own player only):

| System | Folder and files | App | Where to get it | Once in the app |
|---|---|---|---|---|
| PlayStation 2 | `ps2`: `.iso`, `.chd`, `.cso` | ARMSX2 (or NetherSX2) | Google Play ("ARMSX2 (PS2 Emulator)") or github.com/ARMSX2/ARMSX2, Releases | Add your console's BIOS |
| GameCube and Wii | `gamecube`, `wii`: `.rvz`, `.iso`, `.gcm`, `.gcz`, `.ciso`, `.wbfs`. GameCube also reads `.m3u` and Wii reads `.wad`. | Dolphin | F-Droid, Google Play or dolphin-emu.org | Set up its pad, touch buttons and picture once (below) |
| 3DS | `3ds`: `.3ds`, `.cci`, `.cxi`, `.3dsx` | Azahar | azahar-emu.org or Google Play | Complete first-start data folder setup |
| Xbox | `xbox`: `.iso` (also `.xiso.iso`) | hakuX | github.com/rfandango/hakuX, Releases | Pick your Xbox games folder |
| Arcade and Neo Geo | `arcade`, `mame`, `fbneo`, `neogeo`, `cps1`, `cps2`, `cps3`: `.zip` | RetroArch | retroarch.com | Download the **MAME** core for `arcade` and `mame`, the **FinalBurn Neo** core for the other folders |

**Setting up an emulator app.** Dolphin, NetherSX2, DuckStation and Azahar don't take settings from pocket-ui, so
pocket-ui shows a quick one-time setup card before your first game in each of them, with the app's own English menu
names: how to map your pad, hide the touch buttons, turn the picture to landscape and get back to the shelf. For example
Dolphin: Settings › GameCube Input › GameCube Controller 1: Standard Controller → Device: your built-in pad (same under
Wii Input for Wii); hide touch controls with Back → Overlay Controls › Toggle Controls › Toggle All; set Screen Orientation
During Emulation: Landscape and Graphics Settings › Aspect Ratio: Auto. NetherSX2: in a game Back, then the controller icon › Port 1 ›
Automatic Mapping and Touchscreen › Hide With External Controller. Hit **Start the game** when ready. The card stays handy on
the game card as **Setting up Dolphin** (or NetherSX2, DuckStation, Azahar). ARMSX2 needs no card: it hides its touch
buttons by itself while your pad is there.

**Automatic landscape:** with [Pause menu in other emulators](#pause-menu-in-other-emulators) turned on, pocket-ui also keeps
NetherSX2, ARMSX2 and DuckStation locked in landscape while you play (either way up), even if the app would normally rotate
with the screen. Azahar keeps its own orientation setting (since many players prefer stacked 3DS screens), which you can
configure from its setup card. On square screens, apps follow the system's rotation just like pocket-ui does, and the lock
screen is never rotated.

**Leaving a game:** close via each app's own menu to return straight to pocket-ui: ARMSX2 Back → **Close**, Dolphin
Back → **Exit Emulation**, hakuX Back → **Exit**, Azahar Back → side menu → **Close Game → OK** (Azahar launches in a
fresh task so closing always returns cleanly to pocket-ui).

If an app isn't installed, starting the game tells you which app you need and where to get it. External apps manage their
own saves; pocket-ui still tracks your play time.

## Choosing the emulator

Every system with a built-in core runs inside pocket-ui by default. Settings → Playing → **Emulators** lists every console
with games and what plays it now; **A** on a console opens its **Runs on** page with pocket-ui's own player and the
emulator apps you have installed (RetroArch, PPSSPP, DuckStation, WatermelonDS, Gopher64, Joey64, M64Plus FZ and more). For one game: X on it, **START** (**This
game**), then **Runs on**. Uninstalling a chosen app falls back to pocket-ui. External apps use their own pause menus
(RetroArch needs its matching core installed inside RetroArch), and Continue covers pocket-ui's own player; switch back
to pocket-ui any time. RetroArch from the Google Play Store opens games only through Android's file picker, not from your
folders: when your RetroArch can't read them, the shelf says so instead of starting it. Allow it **All files access** in
Android's settings, or install RetroArch from [retroarch.com](https://www.retroarch.com/?page=platforms).

Two systems also offer a second built-in core here: Nintendo DS has melonDS DS and **DSperate**, and Game Boy, Game Boy
Color and Game Boy Advance have their usual core and **arqGBA** ([arqGBA](systems.md#armgba)). Game Boy Advance plays on
arqGBA by default (mGBA where your app has no arqGBA), with **mGBA** to choose; a game whose newest Continue (or, without
one, newest save slot) came from mGBA keeps mGBA. Each core keeps its own saved moments and the in-game save is shared; a
game that has moments from the other core says so when it starts.

## Two screens

On a handheld with two screens, such as the AYN Thor or the Retroid Pocket Duo, your shelf stays on the upper screen.
The lower screen shows the selected game standing on a table: its console, its box and its cartridge or disc, in the
same room as your shelf. Under Settings → Screen & sound → **Lower screen**, choose **Game info** for the table, **Game box** for the selected game's box to turn with your finger (front, spine and back),
**Achievements** for the selected game's progress or **Off** to keep the screen dark. The update tour offers the same
four choices.

**Searching.** On a handheld whose lower screen is built in, like the Thor or the Duo, the search puts its keyboard on
the lower screen: big keys for your thumbs, **123** for digits, and a line with what you typed and how many games it
found. The list of games keeps the whole upper screen and follows every key. **Done** shows the list and **B** closes the
search; the lower screen then shows what it showed before. A TV or a monitor never gets the keyboard.

**In pocket-ui's own player** the lower screen goes dark while you play, so nothing glows or distracts you. Press
**HOME** and it shows your game in its console with a **Continue** button: tap it to jump back in. Your pad stays with
the game the whole time. With Lower screen off it stays dark. DS games in pocket-ui's player still use both
screens, with the touch screen below: Lower screen off only hides the table. 3DS games play in the Azahar app, which has
its own second-screen setting (below).

**While you play.** Settings → Screen & sound → **While playing** keeps the lower screen useful during a game. Choose
**Console desk** to open on the game's deck: your first four save slots with their pictures and when you saved, and big
buttons for **Fast-forward**, **Screenshot**, **Mute**, **Pause menu** and **Screen off** (the screen goes fully black;
tap it to wake it). Tap **Save** on an empty slot and it saves. **Load**, and **Save** on a slot that already holds a
save, light up first: tap again within a few seconds to go ahead, so a stray tap never costs you progress. Fast-forward
and Mute stay lit while they are on. The tabs at the top open the game's **Manual & notes** (its manual, map, box back,
your note and the controls) and its **Achievements**, live from RetroAchievements while you play. Choose **Manual &
notes** to open straight on the game's manual, map, box back or your note. Flip the manual's pages with a tap on its left
or right half. Taps there never pause the game and your pad stays with it. A map comes from ScreenScraper when it has
one, or put your own picture in the `maps/<system>/` folder with the game's file name.

**Emulator apps on two screens.** When a game starts in another app, pocket-ui clears the lower screen just before the
app opens, so the app can use it. When you close the game, your shelf and the lower screen come back. Each app has its
own setting for the second screen, in its own menus:

| App | What to set |
|---|---|
| Azahar (3DS) | Layout **Single Screen**, and the secondary display on the **opposite screen**. The main 3DS screen plays above, the touch screen below. |
| Cemu (Wii U), a build with dual screen support | In a game, open the quick menu and turn on **Show Pad** and **External Pad Screen**. Still experimental. |
| WatermelonDS (DS) | Choose the preset with the internal screen on top and the external screen at the bottom. pocket-ui itself plays DS games in its own player by default, and you can pick WatermelonDS under **Runs on**. For games not yet scanned in WatermelonDS, it may store saves in its own folder until you pick your DS ROM folder inside WatermelonDS once. |

## Android extras

> **Optional. pocket-ui works completely without this.**

Android extras lets you make pocket-ui feel even more like a dedicated handheld system. Open it under Settings → System → **Android extras**. Nothing changes until you enable a step, and every change can be undone. The top row, **Level**, shows which features are active.

| Level | What you do | What it gives you | How to undo it |
|---|---|---|---|
| **1. Standard** (nothing to set up) | Nothing | Everything pocket-ui does without special rights: the shelf, the player, the [Home app](settings-system.md) option, pocket-ui's own volume bar, Settings → System → Advanced → **Run in background** (Android stops holding pocket-ui back, for example during a download with the screen off) and the clock and battery in the header | Nothing to undo |
| **2. ADB grant** (once, from a computer) | `adb shell pm grant xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS`, then **A** on the **ADB grant** row (**Check again**) | The four switches: **No pop-up notifications**, **No animations**, **Stay awake while charging** and, on Android 10 and older, **Hide system bars**. The grant stays after restarts | Switch **Off** the switches you turned **On** in pocket-ui (Android's earlier values come back). A setting of your own that you switched **Off** here stays off after a revoke: turn it back on in Android. Then `adb shell pm revoke xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS`, or uninstall pocket-ui |
| **3. Shizuku** (no computer, Android 11 or newer) | Install Shizuku, turn on Wireless debugging, pair and start Shizuku, then allow pocket-ui | Everything from level 2, with the grant given and taken back by one **A** on the **ADB grant** row, **Save state** and **Load state** in the [pause menu over other emulators](#pause-menu-in-other-emulators) (Android 13 and newer), and the whole system log in a [problem report](#report-a-problem) | **A** on **ADB grant** (**Take back**), then uninstall or stop Shizuku. After a restart Shizuku has to be started again (13.6.0 and newer can start by itself on a trusted Wi-Fi), your switches keep working |
| **4. Root** (only if your handheld is already rooted) | **A** on **Root (Magisk)** (**Check root**) and allow pocket-ui in Magisk | The same as Shizuku, through Magisk. Nothing more on the page today | **A** on **ADB grant** (**Take back**) |

The **Pause menu in other emulators** is its own switch and does not need any level. You turn it on at Android's accessibility page, see [below](#pause-menu-in-other-emulators).

### Level 1: Standard

This is how pocket-ui starts and how most players use it. The shelf, the player, **Continue**, the volume bar and the games in other emulator apps all work without an extra. Two rows in Settings → System make it feel more like your own handheld, both with one question from Android and no computer:

- **Home app:** **On** makes pocket-ui your handheld's Home app, so it starts on the shelf after switching on.
- **Run in background:** **On** takes pocket-ui off Android's battery optimisation. Android can still close it when it needs the memory.

### Level 2: ADB grant

You need a computer with Android's free Platform-Tools (`adb`) and a USB data cable. It takes about two minutes, once.

1. On the handheld, turn on **Developer options**: Android's **Settings → About handheld** (or *About phone*), tap **Build number** seven times, then open **System → Developer options**. On Samsung it is *About phone → Software information → Build number*, on Xiaomi **OS version** or **MIUI version**.
2. Switch on **USB debugging** and connect the cable. Tap **Allow** when Android asks about your computer.
3. On the computer, run `adb devices` (it should list your handheld as `device`), then:

   ```bash
   adb shell pm grant xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS
   ```

   If the command returns with no text, it worked.
4. In pocket-ui, open Settings → System → **Android extras**, highlight **ADB grant** and press **A** (**Check again**). It says **Granted**, and **Level** says **ADB grant**.
5. Highlight a switch and press **A** (**Change**) to turn it **On**.

What the switches do, all over Android and not only inside pocket-ui:

| Switch | Effect | Note |
|---|---|---|
| **No pop-up notifications** | No banner drops down over your game | Some manufacturers' Android builds ignore Android's own setting |
| **No animations** | Apps and menus open at once | |
| **Stay awake while charging** | The screen stays on while the handheld is plugged in | |
| **Hide system bars** | Android's status and navigation bars stay hidden in every app | Android 10 and older only. Android 11 removed this setting, so the row is not shown there. pocket-ui's own screens and player hide the bars anyway |

pocket-ui saves Android's previous values first, so turning a switch **Off** puts back what was there before (or Android's
default if none was set). If you already had a setting turned on in Android, it stays as-is until you toggle it here;
turning it **Off** disables it, and pressing **Take back** on **ADB grant** restores your original Android setting.

### Level 3: Shizuku

[Shizuku](https://shizuku.rikka.app/) is a free app that lends pocket-ui Android's shell, with no computer. You need Android 11 or newer and Wi-Fi.

1. In pocket-ui, highlight **Shizuku** and press **A** (**Get Shizuku**), or scan the code on the page. Take version 13.6.0 or newer: the [GitHub release](https://github.com/RikkaApps/Shizuku/releases/tag/v13.6.0) is the one pocket-ui was checked with, and 13.6.0 adds support for Android 16 QPR1. Install it and allow notifications for it.
2. In Android's Developer options, switch on **Wireless debugging**.
3. In the Shizuku app, tap **Pairing**, then in Developer options tap the text **Wireless debugging** and choose **Pair device with pairing code**. Enter the 6-digit code in Shizuku's notification.
4. In Shizuku, tap **Start** under *Start via Wireless debugging*. The top says **Shizuku is running**.
5. Back in pocket-ui, press **A** on **Shizuku** (**Allow**) and choose **Allow all the time** in Shizuku's question. It says **Ready**.
6. If **ADB grant** says **Not granted**, press **A** (**Grant**). With the grant already active, **A** on that row takes it back.

**After a restart:** Android stops Shizuku whenever the handheld restarts (it can start by itself on a rooted device). Your grant and switches keep working. Start Shizuku again when you want to take the grant back or send the whole system log: Wireless debugging on, **A** on **Shizuku** (**Open Shizuku**), **Start**. You do not pair again. From Android 13, Shizuku 13.6.0 and newer can also start by itself after a restart when the handheld is on a trusted Wi-Fi (see Shizuku's own settings).

Shizuku also lets pocket-ui add the whole Android system log to a [problem report](#report-a-problem) (Settings → Help & tools → **Report a problem**), which helps a lot when another emulator app misbehaves.

### Level 4: Root

For tinkerers, and not needed: Shizuku covers nearly everything. If your handheld is **already** rooted with Magisk, select **Root (Magisk)** and press **A** (**Check root**), then allow pocket-ui in Magisk. Root then does what Shizuku does (the grant on **A**, the system log, Save state and Load state in the pause menu). Today that is all it adds on the page. This guide does not explain how to root a device.

## Pause menu in other emulators

This row works at every level. It needs no computer and no Shizuku.

1. Open Settings → System → **Android extras**, highlight **Pause menu in other emulators** and press **A** (**Accessibility page**).
2. Find **pocket-ui pause menu** (often under *Downloaded apps* or *Installed services*), switch it **On** and confirm.
3. Back in pocket-ui the row says **On**.

On Android 13 and newer the switch can be greyed out for an app installed outside the Play Store. Open Android's **Settings → Apps → pocket-ui**, tap **⋮** and **Allow restricted settings**, then turn the service on.

Some handhelds (for example Retroid's Android 13) have no **⋮** menu there, so **Allow restricted settings** is missing. This line does the same, from a computer as `adb shell appops set xyz.pocketui.app ACCESS_RESTRICTED_SETTINGS allow`, or without `adb shell` in a Shizuku or root shell. Then turn the service on. An update of pocket-ui through its own update can grey the switch out again; the same line helps then too.

Start a game from the shelf in ARMSX2, NetherSX2, Dolphin, Azahar, PPSSPP, DuckStation, WatermelonDS, Gopher64, Joey64, M64Plus FZ, hakuX or RetroArch, then press **HOME** or **SELECT + START**: pocket-ui's pause menu opens over it with **Continue**, **Back to the shelf** (the game keeps running behind it; in Dolphin, Play on the same game brings it back where you left it) and **Emulator's own menu** (where you save and quit; pocket-ui sends Android's Back a moment after its menu closes, so if another window comes in front in that very moment, Back goes there). Games not started by pocket-ui are left alone. While a game you started in NetherSX2, ARMSX2 or DuckStation is in front, the same service also keeps that app in landscape (either way up; a square screen follows the system's turn), so they never come up turned on a handheld whose screen is upright by nature.

**Save and load from the menu** (with Shizuku or root, Android 13 and newer): the menu also has **Save state** and **Load
state**. pocket-ui presses the emulator's save key (**F2**) or load key (**F4**) for you. RetroArch knows these keys from
the start; for every other emulator, teach them once: open the emulator's controls or hotkey page, pick its save state (or
load state) entry so it waits for a key, then open pocket-ui's pause menu and choose **Teach the save key (F2)** (or **Teach
the load key (F4)**). pocket-ui presses the key a moment later. On Android 14 and newer the key goes only to the emulator.
On Android 13 pocket-ui checks right before and after that the emulator is in front; in rare cases, when another window
comes in front in that very moment, another app can get the key. A short line at the bottom says what happened:

| Line | Meaning |
|---|---|
| **Saved** | pocket-ui saw a new or changed save state file in the emulator's usual folder (it can't tell which game or slot) |
| **Save key sent** / **Load key sent** | The emulator got the key; for a save, pocket-ui found no new file (a state folder of your own, or the key not taught yet) |
| **Not saved** / **Not loaded** | Something else came in front, so nothing was pressed. Try again |
| **Not sent safely** | pocket-ui can't confirm where the key went: another window came in front just then, or Android or Shizuku didn't answer in time. Check in the emulator whether it saved |

End a game in the emulator's own menu.

Good to know: some handhelds keep **HOME** for Android (**SELECT + START** still works), a back gesture is no key at all, the game sees a short **SELECT** press before **START**, and whether it pauses behind the menu depends on the emulator.

## Undo everything

1. **ADB grant**: **A** (**Take back**) with Shizuku or root running. pocket-ui first puts back every setting it changed, as Android had it, and leaves the ones you set in Android yourself alone. If Android refuses one, the row says so and the grant stays, so you can try again.
2. Without Shizuku or root: `adb shell pm revoke xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS` from a computer, or uninstalling pocket-ui, puts nothing back. Before that, press **A** (**Change**) only on the switches you turned **On** in pocket-ui. A setting of your own that you switched **Off** in pocket-ui stays off: turn it back on in Android, or first use **Take back** in pocket-ui with Shizuku or root running.
3. **Pause menu in other emulators**: **A**, then switch **pocket-ui pause menu** off on Android's accessibility page.
4. Optional: uninstall Shizuku, switch off USB debugging, Wireless debugging and Developer options.

## Save backup

Android deletes an app's private data when you uninstall it. Settings → System → **Save backup** protects your progress with both an automatic visible folder mirror and single-file ZIP backups:

- **Save mirror:** mirrors built-in player saves, save states and central settings (layout, theme, language, favourites, stickers, per-game picture options, cheat switches and emulator choices, never tokens or passwords, and never the downloaded cheat database, which you can download again) into a visible `pocket-ui/` folder on internal storage (`/storage/emulated/0/pocket-ui/`) or a removable memory card. Writes use atomic temp-file, fsync and rename steps, never follow symlinks, and never overwrite a newer or conflicting save. A file from before a reinstall, or one changed from outside, is copied to a dated folder in `pocket-ui/earlier-saves/` before a newer one takes its place. Ideal for Syncthing or copying to a computer.
- **Emulator app saves:** takes read-safe snapshot copies of visible Android save folders from **Dolphin** (GC/Wii), **DuckStation** (PS1), **PPSSPP** (PSP), **ARMSX2**, **NetherSX2 / AetherSX2** (PS2) and **Azahar / Citra** (3DS) into `pocket-ui/standalone-saves/<emulator>/` without locking or modifying any running emulator. Missing emulator folders are skipped cleanly.
- **Fresh-install restore and Restore from folder:** on a fresh install (after a reset or on a new Android handheld) with access to all files enabled, pocket-ui detects an existing `pocket-ui/` folder and safely restores saves, save states and settings without overwriting anything newer. If you allow the access later, after playing some games, the missing saves come back then; games you already played keep their new saves, and the earlier ones go to `pocket-ui/earlier-saves/`. You can also trigger **Mirror now** or **Restore from folder** at any time.
- **Export saves:** packs the in-game saves and save states of the games you play in pocket-ui (with their slot pictures) into one `pocket-ui-saves-<date>.zip`, wherever you choose in Android's file picker (device storage, a memory card or a cloud folder; it stops cleanly if a file disappears while it packs).
- **Import saves:** reads such a ZIP file back. Games without saves here get theirs straight away; where saves already exist you choose **Keep the saves here** (those games keep theirs, the others get the backup's) or **Use the backup's saves**. Nothing is overwritten without asking, and a backup that was cut off while it was written (or misses files it lists) is not used at all.
  - If you play or your saves change while the backup is unpacked, pocket-ui asks again before it replaces anything.
  - Your Continue and other kept moments stay: they move to a free kept place beside the backup's, and Load lists them.
  - Other files the backup didn't replace are kept in the app's `import.kept` folder, and the page says so when there are any.
  - If the app is closed or the battery runs out during an import, it goes on the next time pocket-ui starts. Until then the games it touches don't start, so nothing gets mixed up.

## Artwork storage

Box art, game pictures and manuals can take several GB for a big library. Settings → System → **Artwork storage** moves them off a small internal storage:

- **Keep artwork on**: **Left/Right** picks **Internal storage** or **microSD card**, and **A** moves your artwork there. By touch, tap the row to switch between them and tap **A Move**. The page shows how much your artwork takes and how much room is free on each side first.
- pocket-ui copies every picture to `pocket-ui-media/` on the card and checks each copy. Only then does it remove the originals. If the card is too full, a copy fails or you press **B**, everything stays where it was.
- Saves, save states, settings and your ScreenScraper sign-in always stay on internal storage. Your own screenshots stay there too.
- Take the card out and the shelf shows plain cases, and nothing new is downloaded. Put it back and your box art is there again.
- Any memory card or USB drive Android has mounted is offered, whatever its name. It needs access to all files (Android settings). The folder stays when you remove the app. After a new install, choose **microSD card** again to use it.

## Pocket Media

pocket-ui for Android includes **Pocket Media** built in, with no extra download. Open Settings → System → **Pocket
Media**, switch it on and choose a **Videos folder** and a **Music folder**. Pocket Media only reads those folders and
never changes or deletes a file.

Open **Pocket Media** from Home, switch between **Videos** and **Music** with **L1/R1**, and pick up unfinished films
and episodes right where you left off. Press **Y** during a film to cycle screen fits and the CRT look, **X** for
audio tracks, subtitles, shuffle or repeat, and **B** (or **BACK**) to save your spot and return to your library.

## RetroAchievements

Works right inside pocket-ui's own player just like on Linux handhelds ([Achievements](achievements.md); external apps
handle their own).

- **Sign in:** Settings → Playing → **RetroAchievements**, with your free retroachievements.org username and password on
  the on-screen keyboard (sent once over HTTPS and never saved; only the private token stays on the device, and **Log out**
  asks twice and clears it). No network traffic for it unless you sign in.
- **In a game:** unlocks show while you play; *softcore* keeps save states, Earlier and cheats.
- **Achievements:** a row of the pause menu, with locked achievements and their progress first, then unlocked ones.
- **Offline:** games you played before unlock offline and send the unlocks the next time you are online.
- **Trophies:** with Settings → Look → Cozy extras → **Trophies** on, your achievements stand as little cups on the shelf.
- **Limits:** `.chd` discs can't be checked for achievements (use CUE/BIN, ISO or M3U for those).

## Report a problem

Settings → Help & tools → **Report a problem** (or hold **SELECT + START** on the shelf for one second, which also offers
**Restart pocket-ui**) builds one diagnostic text (app version, Android device, display and controllers by USB ID, look and
language, games per system, and the recent log) with **Share the report** and **Copy the report** (for GitHub Issues or
email to robby@robbyczesany.com). Nothing is uploaded by itself, and private details (IP addresses, emails, passwords,
tokens, folder paths, device and controller names and game titles) are replaced by anonymous IDs like
`[game gba 1a2b3c4d]`. With [Shizuku or root](#level-3-shizuku) the whole Android system log comes along.

## Help in the app

Settings → Help & tools has **Shortcuts** (the essential buttons on one page), the **Manual**, the **Tour**, **Discord & feedback** (a QR code
that opens our Discord on your phone) and **Licences**.

## More systems

**Every built-in core ships inside the APK**, from 8-bit through PS1 and Saturn plus PSP (with PPSSPP's system files), DS,
N64 and Dreamcast. Nothing extra needs downloading. No games or console BIOS files are included.

GameCube, Wii, 3DS, PS2, Xbox and arcade games play in their [emulator apps](#games-in-other-emulator-apps). This version of pocket-ui has no
download of its own for them, so **Runs on** only offers the apps on your handheld. A choice of pocket-ui's own player
saved for one of them on an earlier test build stays visible on that page with a line on how to pick an app again.
GameCube and Wii keep separate choices: picking an app for GameCube also covers Wii until you choose something else for
Wii.

## Licences

Settings → Help & tools → **Licences** lists pocket-ui's GPL v2+ licence alongside every bundled emulator's licence, exact
upstream commit and patches (matching source bundles live beside each release APK, or open a "Source request" issue
any time).

## Updates over Wi-Fi

Settings → System → **Updates** shows your version and looks for a newer one, with **Check again**, **Check for updates
automatically** and **Send anonymous chip class, memory and version** (On by default; at most once a day on a network that
costs nothing it fetches a tiny release file on GitHub for your coarse chip class, memory size bucket and pocket-ui
version, with no device ID or game data; turn it Off to send nothing beyond the normal update check).

Updates come from pocket-ui's own signed APK channel, only on a network that costs nothing, never over mobile data (**B**
stops a download). The first time, Android asks to allow installs from pocket-ui, then asks to confirm each install; open
pocket-ui again once it is done. Your games, picked folders, settings and saves stay. *(Never uninstall to update; if you
ever do uninstall, tick Android's **Keep app data** or make a [save backup](#save-backup) first.)*

When a new version is out, a card on the shelf says so a few seconds after pocket-ui opens. It takes no button: **A** and
**B** do what they always do on the shelf and close the card, and Settings → System → **Updates** installs it when you're
ready. Turning off **Check for updates automatically** turns the card off too.
