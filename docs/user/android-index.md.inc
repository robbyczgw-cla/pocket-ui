<!-- The first page of the manual in Android's handheld view (manual::ANDROID_PAGES, in place of the Linux guide).
     Its "Pages" list names the Android pages after this one, in their order (checked by doc_checks). -->

# pocket-ui on your Android handheld

pocket-ui puts your games on a wooden shelf in their real boxes and lets you play with your handheld's built-in controls, picking up right where you left off. Every screen works with buttons, and the hint bar at the bottom always shows the active controls.

This guide is in English; the menus themselves can be German, Spanish, Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese or Japanese (Settings → System → **Language**).

## Your games

- **Where they go:** put your games in a folder called `ROMs` on internal storage or a memory card, with one subfolder per console (such as `ROMs/gba` or `ROMs/psx`). pocket-ui scans every `ROMs` folder it finds and leaves your files untouched. Any card format works (exFAT, FAT32, ext4 or NTFS). If a memory card was set up by another operating system on your handheld (with its own settings folder beside the games), pocket-ui leaves it alone and won't scan it automatically. If a card has no readable games, first-time setup lets you know and offers any games folder it finds on **Your games**, plus **Pick a folder…** for one of your own.
- **BIOS files:** drop BIOS files into `ROMs/bios`. Dreamcast's `dc_boot.bin` and `dc_flash.bin` also work in `ROMs/bios/dc`, matching common handheld layouts. Game Boy boot-screen files (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`) go in `ROMs/bios` as well.
- **File access:** pocket-ui needs Android's "All files access" permission to find your `ROMs` folders by itself. Until granted, a prompt explains why: press **A** to open Android's permission screen, or **X** to open Android's folder picker and pick your games folder instead (you can also tap either button at the bottom). Update prompts wait until this screen closes, and the prompt disappears as soon as access is granted or a folder is picked. On Android 8 to 10, the permission is called **Storage**: pressing **A** shows the storage prompt, or opens app settings if you chose "Don't ask again", where you can turn on **Storage** under **Permissions**.
- **Another folder:** Settings → Games → **Add games**, then **Pick a folder…**, opens Android's folder picker any time for a games folder pocket-ui doesn't find by itself. Its games stay on your shelf after a restart (see Picked folders below).
- **Missing games?** Open Settings → Games → **Game check** to see which files can't start and why, or check Settings → Games → **Add games** for the exact folder names.

## The buttons

| Button | What it does |
|---|---|
| D-pad | Move along the shelf and through menus. |
| A | Play a game or confirm a choice. |
| B | Go back. |
| X | Open the game card (facts, play status and notes). |
| Y | Star or unstar a game for Favourites. |
| START | Open Settings. |
| SELECT | Search your games. Hold it for Recent games. |
| BACK | Quick settings on Home (brightness, volume and **All apps**, every app on your handheld), back in menus, or the pause menu in a game. |

A and B follow your handheld's own controller style (for example on Odin, Xbox style places A at the bottom while Odin style places A on the right). Inside games, the right face button always maps to the console's A button.

The volume buttons adjust volume everywhere using pocket-ui's own level bar at the top instead of Android's panel. Hold START (or HOME if your controller sends it) and press a volume button to adjust screen brightness; the shelf remembers the brightness level you set.

## Picked folders

With access to all files allowed, pocket-ui reads a picked `ROMs` folder (one folder per system inside) in place. Without
that access, or for a folder laid out another way (one system's folder, games loose in a folder), pocket-ui reads the
folder through Android and sorts each game onto its system's shelf by its folder or file type: the games show up and play the same, but a big game or a disc game is copied into the
app's own storage the first time you start it (a bar with **Cancel** shows; later starts are quick). **Game check** can't
check those files, and syncing saves between your handhelds leaves those games out. A folder read through Android stays
read that way. If Android stops letting pocket-ui read a folder (a memory card taken out, for example), pick it again.

## Coming from the Mobile view

pocket-ui for Android has one view, made for handhelds with a built-in pad or a controller; the hints at the bottom can
be tapped too. If you used the touch-first Mobile view of earlier versions, the update
opens here with your games folder, your choices (language, light or dark, look, colours, letters, text size, button
symbols, motion, Cozy extras), favourites, case stickers, play history, saves and save states, your emulator app choices
(Settings → Playing → **Emulators**) and your Android games. Covers come back by the game's name. There is nothing to do.

## Pages

1. [Quick manual](quick-manual.md): games, buttons, saving, box art, updates and the TV remote in two minutes.
2. [Playing](playing.md): starting games, emulator app setup cards, the pause menu, saving, Continue (including launcher widgets) and which systems play where.
3. [Settings](settings.md): what each Settings category offers on Android, plus Save backup and RetroAchievements.
4. [Your handheld](your-handheld.md): quiet defaults and tips for RG Rotate, Retroid Pocket Duo, Retroid Pocket Classic, RG556, TrimUI Brick and RG35XX.
