<!-- Android's handheld view: playing (manual::ANDROID_PAGES "playing"). -->

# Playing

## Starting a game

Highlight a game and press **A**. The cartridge or disc loads into its console and the game starts.

If a game can't start (including one set to open in an external emulator app that Android couldn't launch), pocket-ui returns
to the shelf right away with a notice explaining why. Press **A** or **B** to dismiss it.
If a BIOS file is missing, the notice tells you which file to add. Your last played game stays in **Continue**.

**3DS games in Azahar:** open Azahar once and complete its initial setup before launching a 3DS game from pocket-ui.
Until you do, Azahar closes immediately, and pocket-ui shows a reminder when that happens.

**Setup cards for emulator apps:** Dolphin, NetherSX2, DuckStation and Azahar don't inherit settings from pocket-ui.
The first time you launch a game in one of them, a short setup card walks through that app's own menus: mapping your pad,
hiding touch controls, locking landscape orientation and returning to the shelf. Choose **Start the game** to continue or
**Cancel** to go back. You can reopen this guide anytime from the game card under **Setting up Dolphin** (or NetherSX2,
DuckStation, Azahar).

## The pause menu

Press **BACK** (or **HOME** on controllers that send it) while playing. The pause menu works just like on dedicated handhelds, with menu options
stacked on the left and a preview of your save on the right:

- **Continue:** return to the game (**B** or **Back** also work).
- **Save** and **Load:** eight save slots per game. Press Left/Right to pick a slot and preview its screenshot.
- **Earlier:** step back if something went wrong. pocket-ui saves an automatic checkpoint when a game starts and every 5
  minutes of play (with a screenshot when supported). Use Left/Right to pick how far back to go.
- **Options:** access **Zoom** (magnify small text), **Screenshot**, **Restart game**, picture settings (scaling, filters and
  screen frames), audio and core-specific options. Saved screenshots appear in Settings › Games › **Screenshots** and on the game's card.
- **Achievements:** visible when you're signed in to RetroAchievements.
- **Save & quit:** saves your current spot and returns to the shelf. If the save can't be confirmed, the game stays open and
  the menu says why. The row then reads **Quit without saving** until you go back to the game: choose it only if you can
  do without the progress since your last good save.

**PlayStation games** get a DualShock, so sticks and rumble work in games that support them. If they stay dead
after **Continue** (a moment from an earlier version, or with SwanStation), save inside the game, choose
**Options → Restart game** and load that save.

## Volume and brightness

The volume buttons adjust game volume using pocket-ui's own level bar at the top of the screen. Hold **START** (or **HOME** if your controller sends it)
and press a volume button to adjust brightness instead; the shelf remembers your brightness setting.

## Low battery

At 5% battery (while unplugged), a brief warning appears over your game. At 2%, pocket-ui saves your spot and returns to the
shelf so you can plug in; press **A** on the game afterwards to continue right where you left off. If that
save fails, the game stays open and a message says so: plug in and save by hand. Switching to another app is different: the
game only pauses and saves, and it is still there when you come back. While plugged into a
charger, games keep running no matter how low the battery is.

## Continue

Your most recently played game sits first on the shelf. Press **A** to jump straight back to where you left off. **Save & quit**
saves your spot automatically, and so does leaving the game any other way (Android's launcher, switching apps or pressing
power). When you return to pocket-ui, the game waits paused in its pause menu.

### On your Android launcher

- **Continue widget:** long-press an empty spot on your launcher, open **Widgets**, find **pocket-ui** and drag out
  **Continue**. It shows your last game in its box; tap it to resume immediately. Before you play your first game, it reads
  **Nothing to continue yet**.
- **App icon shortcuts:** long-press the pocket-ui app icon to jump straight into any of your last four games.
- **Quick Settings tile:** add **Continue** to Android's Quick Settings panel. One tap resumes your last game (if your
  device is locked, Android asks you to unlock first).

## Sleep

Press the power button while playing to turn off the screen and save your spot. Press it again to resume right where you
left off (any open pause menu stays open). Without a lock screen PIN, pattern or password, your game returns immediately;
otherwise Android prompts you to unlock first.

## Which systems play where

- **In pocket-ui's built-in player:** Game Boy, Game Boy Color, Game Boy Advance, NES, Famicom Disk System, SNES,
  Master System, Game Gear, Mega Drive, Sega CD / Mega-CD, 32X, PC Engine, PC Engine CD, WonderSwan, Atari 2600,
  Atari Lynx, Neo Geo Pocket, PICO-8, DOS, PlayStation, Nintendo DS, Nintendo 64, PSP, Saturn and Dreamcast are all
  built into the app with nothing extra to download. Sega CD / Mega-CD (`bios_CD_U.bin`, `bios_CD_E.bin` or
  `bios_CD_J.bin` matching the disc's region), Saturn, PC Engine CD (`syscard3.pce`) and Famicom Disk System
  (`disksys.rom`) need your own BIOS file in `ROMs/bios`. If you prefer an installed emulator app, choose it on the
  **Runs on** page:
  - **For an entire console:** open Settings › Playing › [Emulators](settings.md#emulators) and press **A** on the console
    (or press **X** on a console from the shelf, then **START**).
  - **For a single game:** open the game card with **X**, press **START** for **Game options**, then pick **Runs on**
    (you can also press **X** for **More** on a game box and open **Game options**).
  Runs on is set before launching a game and does not appear in the pause menu.
- **Experimental built-in cores:** Nintendo 64, PSP, Saturn and Dreamcast are still being refined in the built-in player.
  Some games may drop frames or stutter; keep regular in-game saves for these four systems.
- **PlayStation 2, GameCube, Wii, 3DS, Xbox and Wii U:** launch in separate emulator apps that you install yourself. When
  you close the emulator, you return straight to your shelf.
- **Arcade and Neo Geo:** play in RetroArch, which you install yourself. Put `.zip` sets in `arcade` or `mame` for its MAME
  core, or in `fbneo`, `neogeo`, `cps1`, `cps2` or `cps3` for its FinalBurn Neo core, and download that core in RetroArch
  once.

No games or BIOS files are included with pocket-ui.
