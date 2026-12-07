<!-- The first page of the manual in Android's handheld view (manual::ANDROID_PAGES, in place of the Linux guide).
     Its "Pages" list names the Android pages after this one, in their order (checked by doc_checks). -->

# pocket-ui on your Android handheld

pocket-ui puts your games on a wooden shelf in their real boxes and lets you play with your handheld's built-in controls, picking up right where you left off. Every screen works with buttons, and the hint bar at the bottom always shows the active controls.

This guide is in English; the menus themselves can be German, Spanish, Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese or Japanese (Settings → System → **Language**).

## Your games

- **Where they go:** put your games in a folder called `ROMs` on internal storage or a memory card, with one subfolder per console (such as `ROMs/gba` or `ROMs/psx`). pocket-ui scans every `ROMs` folder it finds and leaves your files untouched. Any card format works (exFAT, FAT32, ext4 or NTFS). If a memory card was set up by another operating system on your handheld (with its own settings folder beside the games), pocket-ui leaves it alone and won't scan it automatically. If a card has no readable games, first-time setup lets you know and offers any games folder it finds on **Your games**.
- **BIOS files:** drop BIOS files into `ROMs/bios`. Dreamcast's `dc_boot.bin` and `dc_flash.bin` also work in `ROMs/bios/dc`, matching common handheld layouts. Game Boy boot-screen files (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`) go in `ROMs/bios` as well.
- **File access:** pocket-ui needs Android's "All files access" permission to read your `ROMs` folders. Until granted, a prompt explains why: press **A** to open Android's permission screen, or **X** to switch to Mobile view and pick a single folder instead (you can also tap either button at the bottom). Update prompts wait until this screen closes, and the prompt disappears as soon as access is granted.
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
| SELECT | Open Recent games. |
| HOME | Quick settings on the shelf (brightness and volume), or the pause menu in a game. |

A and B follow your handheld's own controller style (for example on Odin, Xbox style places A at the bottom while Odin style places A on the right). Inside games, the right face button always maps to the console's A button.

The volume buttons adjust volume everywhere using pocket-ui's own level bar at the top instead of Android's panel. Hold HOME or START and press a volume button to adjust screen brightness; the shelf remembers the brightness level you set.

## Handheld or Mobile

You are using the **Handheld view**, designed for built-in controls. Open Settings → System → **View** to switch to the **Mobile view** with touch-friendly phone pages. Both views share the same games, saves and play time, so your progress carries straight over between them.

## Pages

1. [Quick manual](quick-manual.md): games, buttons, saving, box art, updates and the TV remote in two minutes.
2. [Playing](playing.md): starting games, emulator app setup cards, the pause menu, saving, Continue (including launcher widgets) and which systems play where.
3. [Settings](settings.md): what each Settings category offers on Android, plus Save backup and RetroAchievements.
