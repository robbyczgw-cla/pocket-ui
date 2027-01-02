<!-- Android's handheld view: Settings (manual::ANDROID_PAGES "settings"). The rows are the ones Android shows
     (app_settings_groups ANDROID_ROWS). -->

# Settings

Press **START** on the shelf to open Settings on **Look**. Use **L1** and **R1** to switch categories, Up/Down to pick a row, **A** to open or toggle it, **X** to open **Shortcuts** (B returns to the row you came from), and **B** to go back. A short description appears beneath the highlighted row.

| Category | What is inside |
|---|---|
| Look | Layout (Cabinet, Shelf, Easy or Split), appearance, style, theme (eleven colour themes plus 80s, 90s, 2000s, Firefly and Night Express rooms, shared across Barlow and Retro), text size, motion, game start animation, cozy extras (including Lived-in shelf and Trophies) and Seasons. |
| Screen & sound | Brightness and volume (matching quick settings), menu sounds, case sounds and mono audio. On a handheld with two screens also Lower screen: the selected game's console, box and cartridge on the second screen, in the same room as the shelf. It is on by default for a built-in second screen and off for a TV or a clip-on screen. DS games in the built-in player use both screens, with the touch screen below, also while it is off. 3DS, GameCube, Wii, PS2, Xbox and arcade games play in emulator apps you install yourself, and those apps have their own second-screen settings. |
| Controls | Buttons (Button symbols and Game buttons: Auto, Xbox or Nintendo, in case A and B are swapped in games) and Game rumble (global On/Off; Off overrides each game's own Rumble option). Pair external controllers in Android's settings. |
| Playing | Emulators (pick the player or app per console, plus pause menu in emulator apps), Remind me where I was, screen frames, Photos of big moments and RetroAchievements. |
| Games | Shelf space, RomM, Add games (with **Pick a folder…** for any games folder of your own, through Android's folder picker), box art & downloads (including the starter pack), Game check, Systems on the shelf, Hidden games (restore titles you hid from the shelf), Curator, Screenshots and Ports & apps. |
| System | Updates, Language, Home app, Android extras, Save backup (export and import your saves and save states), Artwork storage (keep downloaded covers, pictures and manuals on internal storage or a memory card), Pocket Media (watch your own films and hear your own music in the built-in player: turn it on, then pick a **Videos folder** and a **Music folder**. It only reads the files on your device and never changes or deletes them. **B** or BACK takes you from the player to your library), Pocket Sync (sync saves directly between your handhelds with no computer needed) and Advanced (console boot screen and Run in background). |
| Help & tools | Shortcuts (essential controls on one page; also opens with **X** anywhere in Settings), this guide, the Tour, How you like to play, First-start setup, Report a problem (share or copy a diagnostic report), Licences (pocket-ui's licence and every bundled emulator's licence, source and patches) and About. |
| Connections | Web companion: your library in any browser on your home network, at the address the page shows (it ends in `:8080`). Browse and filter your games, star favourites, set play status, rating and notes, change covers and upload games. Every browser pairs once with a code from **Pair a browser**. |

## Choose a look

Open Settings → Look → **Layout** to choose Cabinet, Shelf, Easy or Split. If you used Minimal or Cards, your shelf
now opens in Split.

## Emulators

Settings › Playing › **Emulators** lists every console with games and shows what plays it (**Default · …** until you change
it, your chosen emulator, or **No emulator yet** if nothing installed can run it). Highlight a console and press **A** to
open its **Runs on** page and pick between pocket-ui's built-in player and installed emulator apps. Choose with Left/Right,
then pick **Save changes** › **For this console**; press **B** to return to the list.

The first row is **Pause menu in emulator apps**: press **A** to jump to that switch inside Settings › System ›
**Android extras** (below), and **B** to come back.

You can also open **Runs on** from any console page (press X on a console, then **START**) or for a single game from its
card (press X on the game, **START** for **Game options**, then **Runs on**). Runs on does not appear in the pause menu; set
it before launching a game.

## Android extras

> **Optional. pocket-ui works completely without this.**

Settings › System › **Android extras** lets you make pocket-ui feel even more like a dedicated handheld system.
Nothing changes until you enable a step, and every change can be undone. The top row, **Level**, shows which features are active.

| Level | What you do | What it gives you | How to undo it |
|---|---|---|---|
| **Standard** | Nothing | Everything that needs no special permission: the shelf, the built-in player, Settings › System › **Home app**, Settings › System › Advanced › **Run in background**, and pocket-ui's own volume bar | Nothing to undo |
| **ADB grant** | Run once from a computer: `adb shell pm grant xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS`, then press **A** on the row | Enables the four system toggles below. Persists across restarts | Turn the toggles **Off**, then run `adb shell pm revoke xyz.pocketui.app android.permission.WRITE_SECURE_SETTINGS`, or uninstall pocket-ui |
| **Shizuku** | No computer needed (Android 11+): install Shizuku, enable Wireless debugging, pair and start it, and allow pocket-ui | Grants or revokes the ADB permission with a single press of **A**, and includes the full system log in **Report a problem** (Help & tools) | Press **A** on **ADB grant** (**Take back**). After a reboot, start Shizuku again; your active toggles keep working |
| **Root** | Only if your handheld is already rooted: press **A** on **Root (Magisk)** and allow pocket-ui in Magisk | Same features as Shizuku, via Magisk | Press **A** on **ADB grant** (**Take back**) |

**Root is only for tinkerers and isn't required.** Shizuku covers nearly everything, and root adds nothing extra here today.
This guide does not cover rooting your device.

**ADB grant, step by step:** enable Android's Developer options (Settings › About handheld › tap **Build number** seven
times), turn on **USB debugging**, plug into a computer, run the command above (no output means it succeeded), and press
**A** on **ADB grant** (**Check again**). The row now reads **Granted**.

**Shizuku, step by step:** highlight **Shizuku** and press **A** (**Get Shizuku**, or scan the QR code) to install it. Enable
**Wireless debugging** in Developer options. Open Shizuku, tap **Pairing**, enter the 6-digit code from the notification,
and tap **Start**. Back in pocket-ui, press **A** on **Shizuku** (**Allow**), choose **Allow all the time**, and press **A**
on **ADB grant** (**Grant**). After a reboot, Android stops Shizuku: open **Shizuku** (**Open Shizuku**) and tap **Start**
without pairing again.

Once granted, these toggles apply system-wide across Android (turning a toggle **Off** restores Android's previous value):
**No pop-up notifications**, **No animations**, **Stay awake while charging**, and (on Android 10 and older) **Hide system bars**.

**Pause menu in other emulators** needs no ADB, Shizuku or root at all. When turned on, HOME or SELECT + START opens
pocket-ui's pause menu over games launched in other emulator apps (ARMSX2, NetherSX2, Dolphin, Azahar, PPSSPP, DuckStation,
WatermelonDS, Gopher64, Joey64, M64Plus FZ, hakuX and RetroArch), giving you Continue, Back to the shelf and the emulator's own menu. With Shizuku or root on Android
13 or newer, it also adds **Save state** and **Load state** by sending F2 and F4 to the emulator (on Android 14+ the key goes
strictly to the emulator; on Android 13 pocket-ui verifies the emulator is in front first, though in rare cases another window
can catch the key). RetroArch already uses F2/F4; for other emulators, open their hotkey settings, select save state, and
choose **Teach the save key (F2)** in pocket-ui's pause menu (and repeat for load). A status line at the bottom confirms the
result: **Saved** when a new or updated save state file appears, **Save key sent** if the key was delivered without a
detected file change, **Not saved**, or **Not sent safely** if pocket-ui couldn't verify the active window in time. Press
**A** on this row to open Android's accessibility settings and turn "pocket-ui pause menu" on or off (Android 13+ may first
ask you to allow restricted settings under pocket-ui's app info).

Some handhelds reserve HOME for Android; SELECT + START still opens the pause menu there (the game may see a brief SELECT press).

## Case sound credits

The NES door sound comes from "NES door slam.mp3" by florn (freesound.org/s/454468/),
under CC BY 3.0 (creativecommons.org/licenses/by/3.0/). It was trimmed, mixed to mono,
filtered, faded and levelled. The other new recordings are CC0 1.0, by XenosNS (NES),
lartti (tray), ottoojala (jewel case), and ryanharding95 and ewellis (DVD cases).

## Quick settings

Press **BACK** on Home (or **HOME** on controllers that send it) to open quick settings for brightness and volume (adjust with Left/Right). You can also hold
**START** and press a volume button to adjust brightness on the shelf or in a game; the level you set stays when you return
to the shelf. The last row, **All apps**, opens every app on your handheld (see below).

## All apps

**All apps** lists every app on your handheld, so pocket-ui works as your Home app with the pad alone. Open it from quick
settings (**BACK** on Home, then **All apps**) or with **X** on Settings → Games → **Ports & apps**. The apps you opened
last stand at the top. **A** opens an app, **Y** puts it on the **Ports & apps** shelf or takes it off, **X** searches by
name with the on-screen keyboard, and **L1**/**R1** jump by letter. **B** clears a search first, then goes back.

## Ports & apps

Native Android games and ports installed as apps stand on their own **Ports & apps** shelf beside your consoles, each in a
case featuring its icon or banner. Apps Android categorises as games appear automatically, while emulators, frontends and
streaming apps stay off. If you have no matching apps, the shelf stays hidden.

Settings → Games → **Ports & apps** lists every installed app on your handheld: press **A** to add an app to the shelf or
remove it ("Taken off" marks apps you removed), or **X** for **All apps**. On the shelf, pressing **A** plays the crate launch animation and opens the
app; when you exit, you return to the same case and the game appears in Recent games. These apps manage their own saves and do not use save states.

## Updates

Settings → System → **Updates** displays your current version and checks for new releases (only over an unmetered network,
never mobile data). When a new release is ready, select **Install pocket-ui …** to view what's new and press **A**. pocket-ui
confirms ("After updating, pocket-ui closes. Open it again; your games and settings stay."), downloads the APK, and hands
off to Android's installer (press **B** to cancel while downloading). **Check again** runs a manual check and shows
"Everything is up to date." or explains why it couldn't connect. **Check for updates automatically** toggles the shelf update
banner. **Send anonymous chip class, memory and version** (On by default) sends only your chip
class, memory tier and pocket-ui version at most once a day over an unmetered network, with no device ID or game data; turn
it Off to send nothing beyond the normal update check.

When an update is available, a brief banner appears on the shelf a few seconds after launch (and again if you return after
an hour or more). The banner doesn't steal your controls: pressing **A** or **B** works normally on the shelf and dismisses
the notice. Install whenever you're ready under Settings › System › **Updates**. Once dismissed, you won't be reminded about
that version again until a newer release comes out (if you swipe pocket-ui away from Recents before dismissing it, the
banner returns next time).

## Unexpected shutdowns and crashes

A freeze or power loss can shut the device down. A crash can close a game or restart pocket-ui.
Your games and saves are safe. You may lose unsaved progress.

## Report a problem

Open Settings → Help & tools → **Report a problem** and share the report with a short description of what happened.
If you see **Last restart** in the same menu, you can also share its code.

## Settings reset to defaults

pocket-ui couldn't read your settings file or its backup, so it loaded the defaults. Your games and saves are safe.
Open Settings to choose your preferences again.

## Save backup

Settings › System › **Save backup** protects your progress across reinstalls and handheld switches (Android deletes an app's private data when you uninstall it).

- **Save mirror:** mirrors built-in saves, save states and central settings into a visible `pocket-ui/` folder on internal storage or a removable card (great for Syncthing and computer backups). Uses atomic writes, never follows symlinks, and never overwrites newer saves.
- **Emulator app saves:** snapshots visible saves from Dolphin, DuckStation, PPSSPP, ARMSX2, NetherSX2 / AetherSX2 and Azahar / Citra into `pocket-ui/standalone-saves/` without blocking any emulator.
- **Mirror now & Restore from folder:** update your `pocket-ui/` folder right away, or restore saves and settings from an existing folder without overwriting newer local files. On a fresh install, pocket-ui detects an existing `pocket-ui/` folder and restores it automatically.
- **Export saves:** packs all in-game saves, save states and slot thumbnails from pocket-ui's built-in player into a single `pocket-ui-saves-<date>.zip` wherever you choose in Android's file picker.
- **Import saves:** restores from a backup ZIP. Games with no local saves restore right away. Where saves already exist, you choose **Keep the saves here** (fill in missing saves only) or **Use the backup's saves** (overwrite). Nothing is overwritten without asking, and incomplete backups are rejected automatically.

## RetroAchievements

Open Settings → Playing → **RetroAchievements** to sign in using the on-screen keyboard (D-pad and **A**). Once signed in,
games running in pocket-ui's built-in player earn achievements with pop-up notices during play. pocket-ui stores only your
sign-in token, never your password.

Turn on Settings → Look → Cozy extras → **Trophies** (off by default) to display your achievements as cups: bronze for a
game's first achievement, silver for half the set, and gold for completing all of them. In Cabinet, a **Trophies** shelf
below Continue and Favourites holds every cup grouped by console (press **A** to play or **X** for the game card). In Shelf,
each console's cups stand beside its bookend, with any overflow waiting in Cabinet. Cups appear automatically for games
played in pocket-ui's built-in player, and for other games as soon as you open their game card (**X**) to fetch progress.

## About

Settings → Help & tools → **About** displays your pocket-ui version, game count, free storage and battery status.
