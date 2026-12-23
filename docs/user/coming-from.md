# Coming from ROCKNIX, dArkOS or Android

Already have a library of games, saves and favourites? Here is what carries straight over to pocket-ui, what needs a
quick copy, and what stays behind. Anything not yet verified on real hardware is clearly marked.

## The short answer

| You have | What happens |
|---|---|
| **In-game saves** (`.srm`, `.sav`) | Work right away when sitting next to the game with the same filename and running on the same core. |
| **Memory cards** (PS2, GameCube, Wii, 3DS) | Work as-is on ROCKNIX; from Android, copy them into the matching folders below. |
| **Save states** | Tied to a specific emulator. They don't move between RetroArch, pocket-ui's own player or Android; use in-game saves before switching. |
| **Favourites and ratings** (`gamelist.xml`) | Importable any time via Settings → System → Advanced → **Existing game lists** (never imported without asking). |
| **Names, descriptions, box art** (`gamelist.xml`) | Read automatically and never changed, except that deleting a game from the card removes its entry. |
| **Recent games** | On a fresh card, your previous `gamelist.xml` timestamps populate Recent games so **Continue** starts with your last game. Your pocket-ui history always takes priority. |
| **Settings, play time, achievements** | From other systems, these don't transfer (first-start setup helps you get dialled in quickly). From an earlier pocket-ui card, play history and supported settings carry over with the import or Migration bundle. |

## 1-click migration walkthrough

Moving your collection from another card, setting up a fresh microSD card, or switching between **pocket-ui OS (ROCKNIX,
stable)** and **BaseOS H700 Edition (New in 1.0)** takes one of two paths. Before you start, back up your cards on a
computer and save inside your games using their own save menus (in-game saves transfer cleanly; old save states depend
on the emulator).

### Option A: Two-card switch (Slot 2 / TF2) or existing library on the handheld

Best for dual-slot handhelds (such as Anbernic H700 or R36S) and existing Android game folders. Keep a backup of every
card before you plug it in.

1. **ROCKNIX system card in Slot 2 (TF2) on BaseOS H700:** BaseOS recognizes an old ROCKNIX system card and mounts it
   read-only. Boot BaseOS in **Slot 1 (TF1)**, then choose **Your games → Move from another card** during setup or
   **Settings → Games → Move from another card** later. Review and copy your games, BIOS files, covers and in-game
   saves. Then run **Settings → System → Advanced → Import existing library** for favourites and play history.
2. **Regular TF2 games card (Linux):** A regular games card in Slot 2 is actively used and writable so your games can
   save progress on it. It is not read-only. Back it up first.
3. **Android:** Keep your existing games folder where it is, grant access during setup, and run
   **Settings → System → Advanced → Import existing library** to read from those granted folders. Android does not
   promise blanket TF2 card detection or write protection.
4. **What `Import existing library` brings over:** It scans for in-game saves (matching only unique games already in
   your library, so it does not replace copying games onto an empty BaseOS card), missing BIOS files, covers,
   `gamelist.xml` favourites and ratings, and skips incompatible save states automatically. From an earlier pocket-ui
   card it also brings play history, supported settings, hidden games, notes, statuses and stickers.

### Option B: Single-card switch via Web companion Migration bundle ZIP (Linux: ROCKNIX, BaseOS H700, TrimUI Brick & dArkOS)

Best for single-slot Linux handhelds (such as TrimUI Brick), reusing one card, or moving cleanly between pocket-ui
setups on a fresh card. Copy your games separately and keep the old card for save states; save inside your games first.
*(On Android, Web companion has no Migration bundle panel. Use **Settings → System → Save backup** for a visible
`pocket-ui/` mirror and **Import existing library** instead.)*

1. **Open Web companion on your current card:** Turn on **Settings → Connections → Web companion** and open the shown
   address in a browser on your phone or computer (pair once with the 6-digit code).
2. **Download your migration bundle:** Open the **Saves** tab and select **Download migration bundle**. Save
   `pocket-migration-YYYY-MM-DD.zip` and verify it opens cleanly with `manifest.json` inside. It packs your in-game saves,
   favourites, play history and supported settings (no ROMs and no save states), while leaving out Wi-Fi passwords, SSH
   keys, accounts, logs and caches. Before reflashing a card, keep a separate copy of your `roms` (or `Roms`) folder and
   original card data until you confirm everything on the new card.
3. **Prepare the new card:**
   - **ROCKNIX / BaseOS H700:** Flash your fresh pocket-ui OS image onto a blank microSD card and boot once so its
     folders are ready. On BaseOS, hold **MENU while plugging in the USB cable** for USB Storage Mode.
   - **TrimUI Brick:** Unzip the card package to the root of a FAT32 card, including the hidden `.tmp_update` folder,
     and boot once.
   - **Copy your games separately:** Use USB Storage Mode (where supported), File sharing, or the Web companion's
     **Upload** tab.
4. **Restore in one click:** Open **Web companion → Saves** on the new card, choose **Restore migration bundle**, and pick
   your ZIP file. Each save goes where the new system looks for it, including between ROCKNIX, BaseOS H700 and dArkOS.
   Bundles can be up to **64 MiB** uploaded, **256 MiB** unpacked, and **4096 entries**; for larger collections, copy
   files individually. If the bundle holds two different saves for one game, the one you played with is used and the
   other is kept in a folder named `other-saves`. Use a pocket-ui version on the new card that is at least as new as
   the one that made the bundle.
5. **Automatic safety net:** Existing saves that would be replaced are backed up first. Keep a separate backup of your
   card.

## Before you switch

1. **Save inside the game itself** using its own save menu, not just save states. In-game saves transfer cleanly; save
   states don't.
2. **Quit your old emulator cleanly** so it flushes its save files to disk before you copy anything.
3. **Back up your saves first** and hang on to that backup until you've loaded each game once and confirmed your
   progress.
4. **Keep filenames matched.** Saves pair by filename (`Pokemon Emerald.gba` and `Pokemon Emerald.srm`). Rename both if
   you rename a ROM.
5. **Favourites in non-gamelist Android launchers** can't be read automatically, so jot down your must-plays before
   switching.

## Coming from stock ROCKNIX (default menu and RetroArch)

### On the same card

pocket-ui replaces ROCKNIX's menu and nothing else. The package for a card that already runs ROCKNIX puts pocket-ui on
it and keeps games, saves and settings; see the [install guide](../INSTALL-DUAL-BOOT.md#install-on-a-rocknix-card-you-already-use).
It has run on an AYN Odin 2 Mini, not yet on a Mini V2, so tell us how it goes. Your `roms` folder stays where it
is, so everything in the table is already in place.

| What | Where | File |
|---|---|---|
| In-game save | `roms/<system>/`, next to the game | `<game>.srm`, for Nintendo DS `<game>.sav` (DraStic's `<game>.dsv` is taken over once) |
| Cartridge clock (Pokémon Gold, Silver, Crystal) | next to the save | `<game>.rtc` |
| RetroArch's save state | `roms/savestates/<system>/` | `<game>.state`, and `<game>.state.auto` for where you quit |
| pocket-ui's own host: states | `roms/savestates/<system>/` | `<game>.pstate` to `.pstate7` (slots 1 to 8), `.pstate.auto.z` |
| Screenshots (HOME + A) | `roms/screenshots/<system>/` | `<game> <date> <time>.png` |
| Backups of pocket-ui's settings | `roms/backup/pocket-ui/` | one folder per backup |

pocket-ui's own host keeps its battery saves in the same place and format RetroArch uses, so a save made by one is
read by the other. This was tried on the device with a Nintendo 64 game saved in RetroArch; the other systems use the same code, so they
should work the same way ([Continuing where you left off](playing.md#continuing-where-you-left-off)).

### Which emulator now plays what

The table below reflects **pocket-ui OS (ROCKNIX) on Retroid Pocket Mini V2**. Most of the common systems start on
**pocket-ui's own host** (pocket-core) with the **same core** ROCKNIX uses by default, so the saves stay compatible.
On Anbernic H700 handhelds the setup differs: **ROCKNIX H700** uses gpSP for GBA and defaults to RetroArch for N64
(Mupen64Plus-Next) and Dreamcast (Flycast 2021), while **BaseOS H700 Edition** runs N64 and Dreamcast in the built-in
player; DS (DSperate) and PSP (PPSSPP) run in the built-in player on both. The full list is on [Systems](systems.md).

| System | ROCKNIX played it with | pocket-ui's own host plays it with | Your save |
|---|---|---|---|
| Game Boy, Game Boy Color | RetroArch · Gambatte | Gambatte | `.srm` works |
| Game Boy Advance | RetroArch · mGBA (gpSP on H700) | mGBA (gpSP on H700) | `.srm` works |
| NES, Super Nintendo | RetroArch · Nestopia, Snes9x | the same | `.srm` works |
| Mega Drive, Master System, Game Gear | RetroArch · Genesis Plus GX, Gearsystem | the same | `.srm` works |
| PC Engine | RetroArch · Beetle PCE Fast | the same | `.srm` works |
| Nintendo 64 | RetroArch · Mupen64Plus-Next | the same on Mini V2 and BaseOS H700 (RetroArch on ROCKNIX H700) | `.srm` works |
| PlayStation | RetroArch · PCSX ReARMed (32-bit) | PCSX ReARMed (64-bit) | should work, see below |
| PSP | PPSSPP | PPSSPP | `roms/psp/PSP/SAVEDATA`, shared |
| Dreamcast | Flycast | Flycast on Mini V2 and BaseOS H700 (RetroArch Flycast 2021 on ROCKNIX H700) | each game's memory card, shared |
| Nintendo DS | melonDS / DraStic | DSperate (melonDS DS on Android and a few other handhelds) | `.sav`, shared |
| Sega Saturn | YabaSanshiro | YabaSanshiro, if a Saturn BIOS is in `roms/bios` | **not shared**, see below |

- **PlayStation:** ROCKNIX's default core is the 32-bit PCSX ReARMed, pocket-ui's host runs the 64-bit one. The same
  core family should read the same save, but a card made by the 32-bit core was not tried.
- **Nintendo DS:** the host reads and writes `<game>.sav`, the file standalone melonDS uses. If a game has only a
  `.srm` (RetroArch's name), the host reads it the first time and keeps the save as `.sav` from then on.
  If it has only a DraStic `.dsv`, that is taken over into `.sav` the first time ([DraStic](#standalone-emulators)).
- **Sega Saturn:** saves made in standalone YabaSanshiro are not seen by the host, and the other way round.
- **A game that fails on the host** starts again with ROCKNIX's emulator by itself and says so
  ([Systems](systems.md#when-a-game-does-not-start-on-the-own-host)). Its save stays where it was.

### Runs on: RetroArch

Every other system and anything you choose yourself plays on RetroArch (cartridge games packed as `.zip` or `.7z` open directly in pocket-core). START on a game's card opens
Game options with [Runs on](options.md#runs-on), where you can pick RetroArch for one game or a whole console, or go back to what ROCKNIX
used. This is the same setting ROCKNIX's own menu uses, in the same file, so a choice you made there is used here.

- A game on RetroArch keeps using its own files: the save next to the game, the state `<game>.state` in
  `roms/savestates/<system>/`, and the moment you quit (RetroArch's `.state.auto`). It continues where you left off.
- RetroArch has **one** save in the pause menu. The eight slots, Options, run-ahead and the fast game switch belong to
  the own host.
- **Changing the emulator of a game** (RetroArch to the own host or back) keeps the in-game save and does **not** keep
  the state: the game starts from its in-game save ([Runs on](options.md#runs-on)). RetroArch's `.state` and
  `.state.auto` are different files from the host's `.pstate` and the host does not read them. They stay on the card,
  unused, until you go back to RetroArch (Storage's clean-up of old automatic states can remove a `.state.auto` that
  nobody has used for months, see [Storage](storage.md)).

### The newer save wins

When the own host starts a game it continues from the moment you quit. If the in-game save on the card differs from the
one inside that moment, the game starts from the in-game save instead and says **In-game save is newer: not resumed**.
That happens after you played the game in RetroArch, in standalone melonDS or on another device in between. The
contents decide, not the file dates. So the older moment does not write over your newer in-game save
([HOST.md](../HOST.md#pause-menu-features)).

### PlayStation 2, GameCube, Wii and 3DS

These stay on ROCKNIX's standalone emulators (ARMSX2, Dolphin, Azahar), with pocket-ui's save slots on top. Their
saves live in the emulators' own folders, so they carry over on the same card:

- **PlayStation 2:** `roms/ps2/Mcd001.ps2` and `Mcd002.ps2`.
- **GameCube:** `roms/bios/GC/MemoryCardA.USA.raw` and the like, or the `.gci` folders next to them.
- **Wii:** `/storage/.config/dolphin-emu/Wii/title`.
- **3DS:** `roms/3ds/azahar/sdmc/Nintendo 3DS`.

The slots of the pause menu are states in `roms/savestates/ps2`, `gamecube`, `wii` and `3ds`; the 3DS has one slot.

The full list of state files is in [Where the states are](pause-menu-saves.md#where-the-states-are-for-players-coming-from-android).
PlayStation 2 on **AetherSX2** (ROCKNIX has it as another choice for PS2) and the other standalone emulators keep their
own saves and settings; save in the game before you quit.

### Favourites, ratings and names from existing gamelists

ROCKNIX's own menu keeps favourites, ratings, descriptions and picture paths in each system's `gamelist.xml`. On the same
card the files are already there.

- pocket-ui reads them and **never changes them** (deleting a game from the card removes that game's entry). Cryptic file names show their real names, the game card shows the
  description, developer and genre, and a game without box art shows the picture the gamelist names.
- Settings → System → Advanced → **Existing game lists** counts your favourites and ratings. **A** adds the favourites to
  Favourites, or uses the ratings as My rating (0.1 to 1.0 becomes one to five stars). It only adds: what is in
  Favourites stays, and a rating you gave here is kept.
- Play counts and hidden flags in a gamelist are not read. "Last played" dates only fill Recent games on a fresh card.

More: [Your gamelists](library-files.md#your-gamelists).

## Coming from dArkOS or an R36S stock card

dArkOS (and community builds for the R36S) and the card an R36S comes with keep the
games on a partition called **EASYROMS** (or on a second card), with one folder per system right at the top: `gba`,
`snes`, `psx`, `n64`, `fbneo`, `bios` and so on. Back up your card before you start. pocket-ui OS reads this R36S/dArkOS
layout **as it is**.

**How:** put the pocket-ui OS card in the first slot (TF1) and your old card, or your games card, in the **second slot**
(TF2). Switch on. That's all: no copying, no renaming.

| What | What happens |
|---|---|
| **Games** | Read where they are, by dArkOS's folder names. A folder for a system ROCKNIX has no emulator for (Apple II, TI-99, Love2D …) stays unread and is named in Settings → Games → Game check. |
| **In-game saves** (`.srm`, `.sav`, `.rtc` next to the game) | Used as they are. When you play, the game writes its save there too, exactly as under dArkOS, so your progress is on the card if you go back. |
| **BIOS** (the card's `bios` folder) | Copied once into pocket-ui's own `bios` folder on the new card. Files that are already there are kept. |
| **Recent games** | The card's "last played" timestamps become your recent games on a fresh start, so Continue offers your last game. |
| **Box art and names** | Read from the `gamelist.xml` and `images` folders on the card. |
| **Save states** (RetroArch's `.state` files) | Stay on the card, but pocket-ui does not load them: they belong to the old RetroArch build. Use the in-game save once. |
| **Ports** (the card's `ports` folder) | Not shown: they start that system's own programs, which pocket-ui OS doesn't have. |

**What pocket-ui avoids changing on this TF2 layout:** it creates no folder on it, renames or moves nothing, writes no
pictures, lists or states there, and doesn't "check" it by writing a test file (ROCKNIX on its own would create a
`roms` folder with a hundred empty folders on it; pocket-ui OS keeps it from doing that). Games still write their own
in-game saves next to themselves, so keep a backup of the card before you play.

**Going back:** switch off, put your old card back in the first slot. Your old system starts as before, with your games and the
in-game progress you made in pocket-ui.

**The R36S's own card:** since 0.7.0 there is a pocket-ui card for genuine R36S handhelds, as a beta, tested on an original R36S. It goes in TF1 and plays from your original card in TF2. Steps and download: [pocketui.xyz/install#r36s](https://pocketui.xyz/install.html#r36s).

### Which one is for you?

On an R36S, R36XX or similar 640×480 handheld, you can run pocket-ui in two ways: as **pocket-ui OS** on its own microSD card (built on ROCKNIX), or as **pocket-ui beta for dArkOS** launched from Ports on your existing card.

| | pocket-ui OS (own card, ROCKNIX) | pocket-ui beta for dArkOS (from Ports) |
|---|---|---|
| **Getting started** | Flash a spare card, put it in TF1, and boot straight to the shelf. | Copy the port folder into `ports`. No flashing; dArkOS and your games stay untouched. |
| **Games** | Reads your original or dArkOS card in TF2 as it is, without changing its layout. | Uses your existing dArkOS card directly (game folders stay read-only). |
| **In-game picture** | Screen frames, in-game Picture options, the Pixel Path strip and achievement cards. | Software picture only: no screen frames, in-game Picture options, Pixel Path strip or achievement cards (volume, brightness, battery, save warnings and FPS still show). |
| **Wi-Fi & clock** | Clock in pocket-ui. A genuine R36S has no built-in Wi-Fi and needs a USB adapter for online features. | Set Wi-Fi, clock and Bluetooth in dArkOS. When dArkOS is online, pocket-ui uses that Wi-Fi connection. |
| **Updates** | Single update zip on your games card ([Updates](updates.md)); Wi-Fi updates need a USB adapter on a genuine R36S. | Own update channel when dArkOS is online, or a single update zip on `EASYROMS` ([Updates](updates.md)). |
| **Going back** | Power off and put your old card back in TF1. | Hold **SELECT + START** to return to dArkOS anytime. To uninstall, first back up the entire `ports/pocket-ui/` folder (saves, save states and config live in `ports/pocket-ui/storage/`) and any external emulator saves, verify the copy is readable, then remove the launcher and folder. |
| **Boards & clones** | Beta for genuine R36S units; the R36XX uses the same card. Other clones aren't covered. Newer screens need a panel file, picked automatically from your original card in TF2 or copied by hand from the [panel table](other-handhelds.md#r36s-beta). | dArkOS handles its own hardware: runs on 640×480 R36S, R36XX, R36H and clones already running dArkOS. The 720×720 Plus, Max and Ultra models run it as a beta, not yet tested on one. |

Want the full pocket-ui? Use [the card](https://pocketui.xyz/install.html#r36s). Want to keep your dArkOS setup and just try it? Use [the beta from Ports](https://pocketui.xyz/install.html#darkos).

## Bringing a games card from another system

If you are switching on a dual-card handheld and keeping your previous system's second card (TF2), back up the card on
your computer before you start. pocket-ui reads common console folder names in place under `roms`, but systems that keep
their saves or BIOS outside the game folders need a quick copy. Which layouts work as they are, how to rename the saves
and where the BIOS files go: [Bringing your games and saves from another setup](bring-your-games.md).

## Coming from Android

Use a backup on your computer to copy your games and saves over. Access to internal storage depends on the
[boot path](../INSTALL-DUAL-BOOT.md#internal-storage-on-the-sd-cards).

### Getting the files onto the Pocket

| Way | Good for | Not for |
|---|---|---|
| **File sharing** (Settings → Games → Add games, X) | Everything under `roms`: games, `.srm`, `.sav`, `.rtc` next to a game, PS2 memory cards in `roms/ps2`, `bios`, `savestates`, `ports`, `PortMaster` | needs the handheld on Wi-Fi |
| **Remote access (SSH)** (Settings → Connections) | Everything, also outside `roms` | needs a computer that can log in over the network |
| **SD card in a computer** | Everything, but STORAGE uses Linux's ext4, which Windows and macOS cannot write | Windows and macOS without extra software |
| **Syncthing** | Keeping saves in step with a computer or another handheld, after the first copy ([Syncthing](sync.md)) | a first copy out of Android's storage: copy to your computer first |
| **Web companion** | Games, BIOS and PortMaster files, and a game's saves from its page | needs the handheld on Wi-Fi |

Copy the games first and start each one once, so the folders exist. Use the folder names of ROCKNIX, not your
launcher's: `roms/gba`, `roms/snes` and so on ([Add games](getting-started.md#5-add-games)). Add games names a folder
that no system reads. Settings → Games → Add games shows each system's folder.

### RetroArch on Android

- **Saves usually work.** RetroArch names a save `<game>.srm`. Copy it into the game's folder on the Pocket, beside the
  game, with the same name as the game file. It works when the same core played the game, which is the case for the
  systems in the table above that say "the same". Find them where RetroArch's Directory settings point for saves;
  if RetroArch sorts them into a folder per core, take the file out of that folder.
- **States do not work.** RetroArch states (`.state`) from Android are not read by pocket-ui's own host. On a RetroArch
  on the Pocket they only load when the core is the same version, and a state from a newer core may not load on an older
  one ([Sync](sync.md#what-is-shared)). Load the game on Android, save in the game, and copy that save.
- **Playlists, history, overlays, shaders and core options** are not read. pocket-ui's own host has its own
  [Options](options.md). On RetroArch games, the settings in
  [Runs on](options.md#runs-on) and RetroArch's own menu apply.

### Standalone emulators

- **AetherSX2, NetherSX2, ARMSX2 (PlayStation 2):** bring the memory card files (`.ps2`). Copy one to `roms/ps2` as
  `Mcd001.ps2` (keep a copy of the card that is there first); ROCKNIX's ARMSX2 keeps its cards there. The format should be the same as PCSX2's, but a card from
  AetherSX2 was not tried. States (`.p2s`) depend on the emulator version and may not load.
- **Dolphin (GameCube, Wii):** bring the GameCube memory cards and the Wii save data. The cards belong in
  `roms/bios/GC`, Wii saves in Dolphin's `Wii/title` folder, laid out as on a computer. Not tried from Android. States
  do not carry over: Dolphin here names them after the game file.
- **Azahar, Citra, Lime3DS (3DS):** bring the save data of each game. It belongs in `roms/3ds/azahar/sdmc/Nintendo 3DS`.
  Not tried from Android; the folders inside have to match.
- **DraStic (Nintendo DS):** copy each game's `<game>.dsv` next to the game in `roms/nds`, with the game's name. The first
  time the game starts on pocket-ui's own host (melonDS DS or DSperate) with no `<game>.sav` yet, the save is taken over into
  `<game>.sav` and the screen says "Took over the DraStic save". Your `.dsv` stays untouched. A `.sav` that is already
  there is never overwritten, and a game that already has a `.srm` keeps that. A `.dsv` that is not a DS save (an odd
  size) is left alone and the game starts without a save. Tried with built test files, not with a save from a real
  Android phone.
- **PPSSPP (PSP):** the `SAVEDATA` folders go to the same place as here: `roms/psp/PSP/SAVEDATA`.
- **Flycast (Dreamcast):** each game's memory card is kept here as `roms/bios/dc/<game id>_vmu_save_A1.bin`.

### Favourites and your collection

- **Gamelist-based launchers** on Android: copy your `gamelist.xml` files alongside the games (see
  [Existing gamelists](getting-started.md#existing-gamelists)), then use **Existing game lists**
  for the favourites.
- **Other Android launchers:** their lists are not read. Mark your favourites again; pocket-ui's
  [Curator](curator.md#curator) and the search help with a large collection.

## What does not come over (from other systems)

When switching from another launcher or emulator (rather than from an earlier pocket-ui card or Migration bundle),
these items stay behind:

- **Save states** from any other emulator or core, and the "moment you quit" of an emulator you used before.
- **Settings:** controller layouts, shaders, overlays, core options, per-game settings, bezels. pocket-ui has its own
  [Options](options.md) and [Controls](controls.md) pages.
- **Play time, play counts and favourites** kept by a launcher or by RetroArch's history. Only favourites, ratings and
  "last played" entries in a `gamelist.xml` are taken over.
- **RetroAchievements:** sign in again on the Pocket ([Achievements](achievements.md)). Your unlocks stay with your
  account.
- **Wi-Fi networks** of Android.
- **The apps themselves.** pocket-ui plays games with the emulators ROCKNIX ships. An emulator that ROCKNIX does not
  have is not there.

## If a save does not show up

1. Check the save's file name against the game file. They match up to the dot: `Game.gba` and `Game.srm`.
2. Check the folder. The save goes where the game is, in its `roms/<system>` folder, not in `savestates`.
3. Look at [Runs on](options.md#runs-on) (START on the game's card, then Runs on). A save from RetroArch needs the same core.
4. If the game starts from the beginning and says nothing, the save is not found. Quit, copy again, and start it.
5. When you are unsure, keep the copy you made before you switched, and ask for help with the game and the emulator you
   came from ([Troubleshooting](troubleshooting.md)).
