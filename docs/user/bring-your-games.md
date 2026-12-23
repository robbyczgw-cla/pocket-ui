# Bringing your games and saves from another setup

Moving to pocket-ui OS from another system on your handheld? Your games, in-game saves, BIOS files and box art can come
with you. This page shows what to copy and where, based on how the folders on your old card are laid out.

## Before you switch

1. In your old setup, save inside each game you care about, using the game's own save menu. Save states don't come
   over ([What stays behind](#what-stays-behind)).
2. Quit the game the normal way so the save is written to the card, then power off.
3. Put the old card in a computer and copy everything on it to a folder there. Keep that copy until you have loaded
   each game once in pocket-ui and seen your progress.

## Which layout does your card have?

Open the card on a computer and look at the folders at the top.

| What you see | What to do |
|---|---|
| A `roms` folder with one folder per system inside: `gba`, `snes`, `psx` and so on | Nothing. Put the card in the second slot as it is. |
| A `Roms` or `ROMS` folder with folders such as `GBA`, `SFC`, `MD`, `Game Boy Advance (GBA)` or `Nintendo Game Boy Advance` | Usually nothing. pocket-ui reads these names where they are ([Folder names](#folder-names)). |
| The system folders right at the top of the card (`gba`, `psx`, `bios` …) and no `roms` folder | Nothing. pocket-ui OS reads the card as it is and only writes the saves your games make ([more about these cards](coming-from.md#coming-from-darkos-or-an-r36s-stock-card)). |
| Saves or BIOS files in a folder of their own next to the games folder (`saves`, `Saves`, `bios`, `Bios`, `BIOS`) | Your games work as they are. The saves and BIOS files need a quick copy: [Move from another card](#move-from-another-card) does it in one go, or by hand: [Moving your saves](#moving-your-saves) and [BIOS files](#bios-files). |

## Move from another card

Want everything from your old card on this handheld, so you can put the old card away? pocket-ui OS copies it for you:

1. Put the old card in the second slot, or connect it with a USB card reader.
2. Open Settings → Games → **Move from another card**. pocket-ui looks at the card's folders and shows what it found
   before anything is copied: games, saves, BIOS files and box art per system, the space it needs and the space that is
   free.
3. Press **A** on **Copy to this handheld**. **B** stops after the current file. Open the page again to copy the rest.

A ROCKNIX card in the second slot works too. On a new card without games, the first start finds it and offers **Move from
another card** right on **Add your games**. Once the games are here, it asks whether to bring over favourites and play time.

What it does:

- **Games** go into this handheld's own system folders (`roms/gba`, `roms/snes` …). A game in a folder of its own, like a
  disc with its tracks, keeps that folder.
- **Saves** go next to their games with the name pocket-ui looks for (`Pokemon Emerald.sav` becomes
  `Pokemon Emerald.srm`), from saves next to the games, from a `saves` folder sorted by system or by emulator, and from
  `PSP/SAVEDATA`.
- **BIOS files** go into `roms/bios`. Files your old card sorts into a folder per system (`Bios/PS/scph1001.bin`) go
  straight into `roms/bios`, Dreamcast files into `roms/bios/dc`.
- **Box art** next to your games (`Imgs`, `.media`, `covers` …) or in `media/<system>/covers` becomes the game's cover.

It never replaces anything:

- A save or game that is already here and is different stays as it is. The page tells you how many, and they are listed
  in the receipt (below). Copy the one you want by hand if you need it.
- A file that is already here and is the same is skipped, so running it again only copies what is still missing.
- When there isn't enough free space for everything, nothing is copied and the page says how much is needed.
- The old card is only read. Folders that are links are left alone.
- If the old card already is your games card in the second slot, its games are on the shelf already. The page says so
  and only copies what is still missing: saves from its `saves` folder go next to its games on that card, where pocket-ui
  keeps them, and BIOS files go into `roms/bios`.
- A save never goes next to a different game of the same name that is already here.

Every copy writes a receipt: a list of each copied file with its size and checksum, in the `card-imports` folder inside
pocket-ui's data folder. Saves and BIOS files are read back and checked before they are put in place.


## Using your old card in the second slot

On a handheld with two card slots, such as every Anbernic H700 model:

1. Put the pocket-ui OS card in the first slot (TF1) and your games card in the second slot (TF2).
2. Switch on. Your games show up on the shelf within seconds.
3. Open Settings → Games → **Game check**. It lists any folder or file pocket-ui can't use and tells you how to fix it.

Good to know:

- The second slot is for a card that holds only games. If your old system and your games are on the same card, copy
  the games folder (and the saves and BIOS folders) to a separate card on your computer first.
- The card should be larger than 8 GB and formatted as exFAT, FAT32 or ext4.
- When the card has a `roms` folder, the saves, save states and backups you make in pocket-ui go there too, next to
  your games. Your settings stay on the first card.
- pocket-ui OS adds an empty folder inside `roms` for each of its systems that doesn't have one yet, with its own short
  names (`gba`, `snes` …). Your own folders and files stay as they are.
- You can also copy everything onto the pocket-ui OS card itself, into `roms/<system>`, over File sharing or onto the
  GAMES drive where your handheld has one ([Add games](getting-started.md#5-add-games),
  [The GAMES drive](games-drive.md)).

### Folder names

pocket-ui knows most system folders under the names other setups give them, so you rarely need to rename anything:

- **Short names** in capitals or not: `gba`, `GBA`, `FC`, `SFC`, `MD`, `PS`.
- **Names with a tag in brackets:** `Game Boy Advance (GBA)`, `Super Nintendo Entertainment System (SFC)`. The tag
  decides, so a folder you renamed still works as long as the tag stays.
- **Full names:** `Nintendo Game Boy Advance`, `Sega Genesis`.

Two folders for the same system show as one list. A folder name pocket-ui doesn't know shows up in Game check. Rename
it to the folder name on [Systems](systems.md) or in Settings → Games → **Add games**.

The `roms` folder itself can be called `Roms` or `ROMS` on an exFAT or FAT32 card, because those cards don't tell
capitals from small letters. On an ext4 card it has to be `roms` in small letters.

## Moving your saves

pocket-ui looks for a game's in-game save right next to the game, with the same name as the game file. Only the ending
is different:

| System | Save file next to the game |
|---|---|
| Nintendo DS | `<game>.sav` |
| PSP | Not next to the game: the game folders inside `roms/psp/PSP/SAVEDATA` |
| Cartridge systems and PlayStation | `<game>.srm`, plus `<game>.rtc` for games with a clock (Pokémon Gold, Silver and Crystal) |

If your old card keeps its saves in a folder of their own, sorted by system (like `saves/gba` or `Saves/GBA`) or by
emulator, pocket-ui can copy them for you right on the handheld:

1. Open Settings → Games → **Import saves**.
2. Press **A**. pocket-ui matches saves to your games, renames `.sav` to `.srm` where needed (keeping `.sav` and `.dsv`
   for Nintendo DS, `.rtc` for clock games and `PSP/SAVEDATA` folders for PSP) and copies only saves that are missing.
   Existing saves beside your games are never overwritten and the originals stay untouched.

Prefer to copy them by hand on a computer?

1. Copy each save into the folder that holds its game.
2. Rename it to the name of the game file without its ending, then add `.srm` (`.sav` for Nintendo DS).
3. Start the game and load your save from the game's own menu.

| Old save | Game file | New name |
|---|---|---|
| `Pokemon Emerald.gba.sav` | `Pokemon Emerald.gba` | `Pokemon Emerald.srm` |
| `Pokemon Emerald.sav` | `Pokemon Emerald.gba` | `Pokemon Emerald.srm` |
| `Mario Kart DS.nds.sav` | `Mario Kart DS.nds` | `Mario Kart DS.sav` |
| `Super Metroid.srm` | `Super Metroid.sfc` | stays `Super Metroid.srm` |

- **Nintendo DS saves that end in `.dsv`** only need the game's name. The first time the game starts without a `.sav`,
  pocket-ui copies the save into `<game>.sav` and leaves the `.dsv` as it is.
- **PSP:** if your old card has a `PSP/SAVEDATA` folder, copy the folders inside it to `roms/psp/PSP/SAVEDATA`.
- **The game starts as if new?** Then pocket-ui didn't find the save, or your old emulator stored it in another way.
  Check the name and the folder again. Your copy on the computer is still there, and for games on pocket-ui's own
  player the game card keeps earlier versions of a save ([Older saves](storage.md#older-saves)). Still stuck? See
  [Troubleshooting](troubleshooting.md).

## BIOS files

pocket-ui reads BIOS files from the `bios` folder inside `roms`. A card with its system folders right at the top is the
one exception: its `bios` files are copied over for you.

1. Copy the files from your old `bios`, `Bios` or `BIOS` folder into `roms/bios`.
2. If your old card sorts them into a folder per system (like `Bios/PS/scph1001.bin`), copy the files themselves, not
   the folders. Dreamcast files are the exception: they go in `roms/bios/dc`.
3. Open Settings → Games → **Game check**. It tells you about any BIOS that is missing, in the wrong folder or not the
   right file.

## Box art, names and favourites

- **Box art already on the card comes first.** pocket-ui uses the pictures in folders such as `images`, `Imgs`,
  `.media`, `covers` or `box` inside a system folder, and the pictures a `gamelist.xml` points to. Only games with no
  box picture get one downloaded.
- **Names and descriptions** come from `gamelist.xml` files next to your games. pocket-ui never changes these files.
- **Favourites and ratings** saved in `gamelist.xml` files can be added in one go ([Your
  gamelists](library-files.md#your-gamelists)). Lists kept anywhere else aren't read, so write down your favourites
  before you switch.

## What stays behind

- **Save states** from other emulators. Save inside the game before you switch.
- **Settings:** button layouts, shaders, overlays and core options. pocket-ui has its own [Options](options.md) and
  [Controls](controls.md).
- **Play time, play history** and favourites that aren't in a `gamelist.xml`.
- **RetroAchievements:** sign in again ([Achievements](achievements.md)). Your unlocks stay with your account.

## After the move

- **Back up your saves** once everything works: Settings → System → **Backup & reset** → **Back up saves**. The backup
  goes into `backup/pocket-ui-saves` inside the `roms` folder. Copy it to your computer as well
  ([Backup & reset](settings-system.md#backup--reset)).
- **Going back:** your old games card still works with your old system. Progress you made in pocket-ui is in the save
  next to each game. If your old setup keeps saves in a folder of their own, copy the save back there and give it its
  old name.
