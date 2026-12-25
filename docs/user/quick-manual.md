# Quick manual

Everything you need to start playing in two minutes, for **pocket-ui OS** and **pocket-ui for Android**.

## Add your games

Put games in one folder per console (`gba`, `snes`, `psx`) and BIOS files in `bios`:

- **Card in a computer:** copy into `roms/<system>` on a second SD card (TF2) or the **GAMES** drive, `Roms/<system>` on the TrimUI Brick card, or `ROMs/<system>` on Android.
- **Over Wi-Fi (pocket-ui OS):** open Settings → Games → **Add games**. Press **Y** for **From your phone** (scan the QR code, or open the page in a computer's browser) or **X** for **File sharing** (copy from your computer; not on BaseOS H700 Edition or the TrimUI card).
- **Empty card?** Pick **Get the starter pack** on Home for free homebrew games over Wi-Fi.

![Add your games: console folders, File sharing and From your phone](pictures/add-games.webp)

## The shelf and the buttons

Your last game sits first on Home, followed by Favourites and your consoles. The bottom hint bar always shows the active buttons.

| Button | What it does |
|---|---|
| **D-pad** | Move on the shelf and in menus. |
| **A** | Play a game, or open a console or menu item. |
| **B** | Go back. |
| **X** | **Details**: open a game's card or console page (on a game's box, **X** opens **More**). |
| **Y** | Star or unstar a game for **Favourites**. |
| **START** | Open **Settings** on the shelf, or **Quick settings** in the pause menu (not in Android's player). |
| **SELECT** | **Search** your games by name. Hold it for **Recent games** to hop between games. |
| **HOME** | **Quick settings** on the shelf (brightness and volume, plus Wi-Fi, Bluetooth and power on pocket-ui OS) and the **pause menu** in a game. |
| **L1 / R1** | Jump 5 entries (by letter in Cabinet), or change Settings categories. |
| **L2 / R2** | Jump by starting letter. |

**Device differences:** on TrimUI Brick and Anbernic H700, **MENU** is your HOME key; on R36S it is **FN**. Want Xbox buttons (A at the bottom, B on the right)? Set Settings → Controls → **Buttons** → **Button layout** to **Xbox**. On Android, A and B follow your handheld's controller style, and **HOME** or **Back** opens the pause menu.

![The Shelf look with box art and the bottom button hint bar](pictures/shelf.webp)

## Playing, saving and Continue

Press **A** on any game to play. Tap **HOME** (**MENU** on Brick and H700, **FN** on R36S, **HOME** or **Back** on Android) to pause:

- **Continue:** back to the game (**B** too).
- **Save** and **Load:** eight visual save slots on pocket-ui's own player and big consoles (one slot in RetroArch; pick with Left/Right).
- **Options:** picture filters, screen frames, controls, shortcuts and cheats.
- **Save & quit:** keeps your spot and returns to the shelf (for emulators without save states, save inside the game first).

Back on Home, your last game stands at **Continue**. Press **A** to pick up where you left off (where save states are supported).

**Which emulator plays a console:** Settings › Playing › [Emulators](settings-playing.md#emulators), then **A** on the console. The same page also opens with START on a console page; for one game: X on it, then START.

![The pause menu: Continue, Save, Load, Options and Save & quit](pictures/pause-menu.webp)

## Box art and ScreenScraper

On Wi-Fi, front covers download automatically with no account. For real box spines, cartridge labels, descriptions and original manuals (plus **Real box backs** if you turn that row on), open Settings → Games → **Box art & downloads** and turn **ScreenScraper** on. It works free as a guest, or press **X** for a free ScreenScraper.fr account with a higher daily limit. Offline, drop PNG covers into `covers` inside each console folder (`roms/gba/covers/`; a `.media` folder works too).

## Updates

Open Settings → System → **Updates** over Wi-Fi, highlight **Install pocket-ui …** and press **A**. Releases are signed, your games, saves and settings stay safe, and pocket-ui OS rolls back automatically if an update fails to start (on Android, confirm the APK prompt).

No Wi-Fi (pocket-ui OS)? Copy the offline update zip from [pocketui.xyz/install](https://pocketui.xyz/install.html) onto your card (leave it zipped) and choose **Look on the card**.

## Need more?

- [Search the full manual](https://pocketui.xyz/docs/) for any button, console or setting, or read it on your handheld under Settings → Help & tools → **Manual**.
- **A game won't start?** Open Settings → Games → **Game check** to spot missing BIOS or broken files.
- See [How to](how-to.md) and [Troubleshooting](troubleshooting.md) for quick fixes.
