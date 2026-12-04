<!-- The first page of the manual in Android's handheld view (manual::ANDROID_PAGES, in place of the Linux guide).
     Its "Pages" list names the Android pages after this one, in their order (checked by doc_checks). -->

# pocket-ui on your Android handheld

pocket-ui shows your games on a shelf, in their real boxes, and plays them with the built-in pad. It picks up where you
quit. Everything works with the pad: the hints at the bottom of each page show the buttons it uses.

This guide is in English; the menus themselves can be German, Spanish, Portuguese, French, Italian, Korean, Simplified Chinese, Vietnamese or Japanese (Settings → System → **Language**).

## Your games

- **Where they go:** a folder called `ROMs`, in the device's storage or on a memory card, with one folder per system inside it,
  for example `ROMs/gba` or `ROMs/psx`. pocket-ui reads every `ROMs` folder it finds and leaves your files where they are.
- **BIOS files** go in `ROMs/bios`. Dreamcast's `dc_boot.bin` and `dc_flash.bin` may also be in `ROMs/bios/dc`, as many
  handhelds keep them, so a card or folder copied over from one plays the same.
  The Console boot screen's Game Boy files (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`) go in `ROMs/bios` too.
- **Access:** pocket-ui needs Android's access to all files to read those folders. Until it has it, a page says what
  for: **A** opens Android's page to allow it, **X** switches to the Mobile view, where you pick a folder instead (or
  tap either at the bottom). Update prompts wait until this page closes. Come back with the access allowed and the
  page is gone.
- **Not found?** Settings → Games → **Game check** tells you which files can't start and why. Settings → Games → **Add games**
  shows the folder names.

## The buttons

| Button | What it does |
|---|---|
| D-pad | Move on the shelf and in every menu. |
| A | Play the game, or choose. |
| B | Back. |
| X | The game's card: facts, play status, your note. |
| Y | Star the game. Starred games are in Favourites. |
| START | Settings. |
| SELECT | Recent games. |
| HOME | Quick settings on the shelf (brightness, volume); the pause menu in a game. |

A and B follow your handheld's own setting: on the Odin its Controller style (Xbox style: A at the bottom, Odin style:
A on the right). In a game the right button is the console's A in both.

The volume buttons change the volume everywhere, with pocket-ui's own level bar at the top instead of Android's volume
panel, on the shelf and in a game. On the shelf and in a game, HOME or START held with a volume button sets the
brightness, and the shelf keeps the level you set.

## Handheld or Mobile

This is the **handheld view**, made for the built-in pad. Settings → System → **View** switches to the **Mobile view**, with
touch pages for a phone. Your games and saves are the same in both. A game you played in the Mobile view keeps its play
time here: the shelf says when you last played it and how long in all, and your time goes on from there.

## Pages

1. [Quick manual](quick-manual.md): games, buttons, saving, box art and updates in two minutes, and the TV remote.
2. [Playing](playing.md): starting a game, emulator apps' setup cards, the pause menu, saving, Continue (also on your launcher), which systems play where.
3. [Settings](settings.md): what each category has on Android, Save backup and RetroAchievements.
