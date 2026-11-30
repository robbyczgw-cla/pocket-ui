<!-- Android's handheld view: two-minute Quick manual (manual::ANDROID_PAGES "quick-manual"). -->

# Quick manual

Everything you need to start playing in two minutes in **pocket-ui for Android**.

## Add your games

Put games in one folder per console (`gba`, `snes`, `psx`) and BIOS files in `bios`:

- **Handheld view (device storage or memory card):** copy games into `ROMs/<system>` (`ROMs/gba`, `ROMs/snes`, `ROMs/psx`) and BIOS files into `ROMs/bios` (Dreamcast BIOS also works in `ROMs/bios/dc`), then allow Android's access to all files when pocket-ui asks.
- **Mobile view (folder picker):** switch under Settings → System → **View** to pick a games folder directly through Android, with no all-files access needed.
- **Empty shelf?** Pick **Get the starter pack** on Home (or under Settings → Games → **Box art & downloads**) for free homebrew games.

## The shelf and the buttons

Your last game sits first on Home, followed by Favourites and your consoles. The bottom hint bar always shows the active buttons.

| Button | What it does |
|---|---|
| **D-pad** | Move on the shelf and in menus. |
| **A** | Play a game, or open a console or menu item. |
| **B** | Go back. |
| **X** | **Details**: open a game's card or console page (on a game's box, **X** opens **More**). |
| **Y** | Star or unstar a game for **Favourites**. |
| **START** | Open **Settings** on the shelf. |
| **SELECT** | Open **Recent games** to hop between games. |
| **HOME** | **Quick settings** on the shelf (brightness and volume) and the **pause menu** in a game. |
| **L1 / R1** | Jump 5 entries (by letter in Cabinet), or change Settings categories. |
| **L2 / R2** | Jump by starting letter. |

**Buttons and touch:** A and B follow your handheld's controller style (change how button hints look under Settings → Controls → **Buttons**). **HOME** or **Back** opens the pause menu. Volume buttons show pocket-ui's own level bar; hold **START** or **HOME** with a volume button to change brightness on the shelf and in a game. Touch works across menus too, and Settings → System → **View** switches to the touch-first **Mobile view** on phones.

## Playing, saving and Continue

Press **A** on any game to play. Tap **HOME** or **Back** to pause:

- **Continue:** back to the game (**B** or **Back** too).
- **Save** and **Load:** eight visual save slots on pocket-ui's own player (pick with Left/Right).
- **Earlier:** step back to automatic moments saved along the way.
- **Options:** picture scaling and look, screen frames, controls, **Zoom**, **Screenshot** (saved to Settings → Games → **Screenshots** and the game's card), rumble and cheats.
- **Save & quit:** keeps your spot and returns to the shelf (for separate emulator apps, save inside that app or set up Settings → System → **Android extras** for pocket-ui's pause menu over them).

Back on Home, your last game stands at **Continue**. Press **A** to pick up where you left off (for games played in pocket-ui's own player).

## Box art and ScreenScraper

When online, front covers download automatically with no account. For real box spines, cartridge labels, descriptions and original manuals (plus **Real box backs** if you turn that row on), open Settings → Games → **Box art & downloads** and turn **ScreenScraper** on. It works free as a guest, or create a free account at ScreenScraper.fr and press **X** to sign in for a higher daily limit. Offline, drop PNG covers into `covers` inside each console folder (`ROMs/gba/covers/`), or open a game's card and pick **Choose cover...** to use a picture from your device.

## Updates

Open Settings → System → **Updates**, highlight **Install pocket-ui …** and press **A**. pocket-ui downloads the signed APK on an unmetered connection (never over mobile data), then Android asks you to confirm the install. Your games, saves and settings stay safe; open pocket-ui again once Android finishes.

## Need more?

- Read [Playing](playing.md) and [Settings](settings.md) right here in Settings → Help & tools → **Manual**, or [search the full manual](https://pocketui.xyz/docs/).
- **A game won't start?** Open Settings → Games → **Game check** to spot missing BIOS or broken files.
