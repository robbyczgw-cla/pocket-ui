<!-- Android's handheld view: two-minute Quick manual (manual::ANDROID_PAGES "quick-manual"). -->

# Quick manual

Everything you need to start playing in two minutes in **pocket-ui for Android**.

## Add your games

Put games in one folder per console (`gba`, `snes`, `psx`) and BIOS files in `bios`:

- **Handheld view (internal storage or a memory card; cards set up by another OS on the handheld are left alone):** copy games into `ROMs/<system>` (`ROMs/gba`, `ROMs/snes`, `ROMs/psx`) and BIOS files into `ROMs/bios` (Dreamcast BIOS files also work in `ROMs/bios/dc`), then allow Android's "All files access" when prompted.
- **Any other folder:** Settings → Games → **Add games**, then **Pick a folder…**, opens Android's folder picker. It works without "All files access" too, and the games stay on your shelf.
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
| **SELECT** | **Search** your games by name. Hold it for **Recent games** to hop between games. |
| **SELECT + START**, held 1 second | On the shelf: asks what to do: **Cancel**, **Restart pocket-ui** or **Report a problem**. |
| **BACK** | **Quick settings** on Home (brightness, volume and **All apps**), back in menus, and the **pause menu** in a game. |
| **L1 / R1** | Jump 5 entries (by letter in Cabinet), or change Settings categories. |
| **L2 / R2** | Jump by starting letter. |

**Buttons and touch:** A and B follow your handheld's controller style (change how button hints look under Settings → Controls → **Buttons**). **BACK** (or **HOME** on controllers that send it) opens Quick settings on Home and the pause menu in a game. Volume buttons show pocket-ui's own level bar; hold **START** with a volume button to change brightness on the shelf and in a game. The hints at the bottom of each page can be tapped too.

## On a TV

On Android TV and Google TV, pocket-ui opens on your shelf from the TV's apps row.

- **The remote:** arrow keys move, **OK** is A, and **Back** is B. **Hold OK** for **More actions** to reach controls a
  remote lacks, like **Settings**, **Details** and **Quick settings**. Menu or Info acts as X, Play/Pause acts as START,
  and the channel keys page through the shelf.
- **A controller** works just like on a handheld once paired in your TV's settings. Use a controller to play games; the
  remote is for navigating the shelf and menus.
- **Picture:** pages keep a safe margin from the TV's edges, and small text scales up slightly for couch viewing. Use your
  TV's remote for volume. Settings omits Home app and Run in background on a TV.

## Playing, saving and Continue

Press **A** on any game to play. Tap **BACK** (or **HOME**) to pause:

- **Continue:** back to the game (**B** or **Back** too).
- **Save** and **Load:** eight visual save slots on pocket-ui's own player (pick with Left/Right).
- **Earlier:** step back to automatic moments saved along the way.
- **Options:** picture scaling and look, screen frames, controls, **Zoom**, **Screenshot** (saved to Settings → Games → **Screenshots** and the game's card), rumble and cheats.
- **Save & quit:** keeps your spot and returns to the shelf (for separate emulator apps, save inside that app or set up Settings → System → **Android extras** for pocket-ui's pause menu over them).

Back on Home, your last game stands at **Continue**. Press **A** to pick up where you left off (for games played in pocket-ui's own player).

**Which emulator plays a console:** Settings › Playing › **Emulators**, then **A** on the console (pocket-ui's own player or an emulator app you have installed). For one game: X on it, then START.

## Box art and ScreenScraper

When online, front covers download automatically with no account. For real box spines, cartridge labels, descriptions and original manuals (plus **Real box backs** if you turn that row on), open Settings → Games → **Box art & downloads** and turn **ScreenScraper** on. It works free as a guest, or create a free account at ScreenScraper.fr and press **X** to sign in for a higher daily limit. Offline, drop PNG covers into `covers` inside each console folder (`ROMs/gba/covers/`), or on a game's card, select **Details → Artwork & match → Choose cover…** to use a picture from your device.

## Updates

Open Settings → System → **Updates**, highlight **Install pocket-ui …** and press **A**. pocket-ui downloads the signed APK on an unmetered connection (never over mobile data), then Android asks you to confirm the install. Your games, saves and settings stay safe; open pocket-ui again once Android finishes.

## Need more?

- Read [Playing](playing.md) and [Settings](settings.md) right here in Settings → Help & tools → **Manual**, or [search the full manual](https://pocketui.xyz/docs/).
- **A game won't start?** Open Settings → Games → **Game check** to spot missing BIOS or broken files.
