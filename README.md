<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-on-dark.png">
    <img src="docs/media/logo-on-light.png" width="300" alt="pocket-ui">
  </picture>
</h1>

<p align="center">
  <strong>Your retro games, back on a real shelf.</strong><br>
  Pick a box, hear the cartridge click and play.<br>
  Next time, choose <strong>Continue</strong> and carry on where you left off.
</p>

<p align="center">
  <a href="https://pocketui.xyz/try"><img src="docs/media/hero.webp" width="600" alt="The pocket-ui shelf with Axelay beside a Super Nintendo and a small TV, above a row of game boxes."></a><br>
  <a href="https://pocketui.xyz/try"><strong>Try it in your browser</strong></a> ·
  <a href="https://pocketui.xyz/#watch-trailer">Watch the trailer (2:45)</a> ·
  <a href="https://discord.gg/sDqUV4M49g">Join Discord</a> ·
  <a href="https://www.youtube.com/@robbycz">YouTube</a>
</p>

## Quick start

| Your handheld | Get this | Then |
|---|---|---|
| **Android** 8 or later, 64-bit ARM | [Download the APK](https://pocketui.xyz/install.html#android) | Install it, choose your games folder, press A |
| **Anbernic** RG35XX, RG28XX, RG34XX, RG40XX, CubeXX | [Pick your model](https://pocketui.xyz/install.html#anbernic) | Flash a spare microSD card and power on |
| **TrimUI Brick** | [Get the card package](https://pocketui.xyz/install.html#brick) | Unzip it onto an empty FAT32 card and power on |
| **Miyoo Mini** Flip, Plus, v4 | [Get the app ZIP](https://pocketui.xyz/install.html#miyoo-mini) | Unzip it onto your card and open it from Apps |

Retroid, AYN Odin, R36S or something else? [Find your handheld](https://pocketui.xyz/install.html).

Free and [open source](LICENSE). No ads, no account. Bring your own games and any BIOS files they need, and back up your saves first.
Want real spines and box backs? Turn on ScreenScraper in **Settings → Games → Box art & downloads** on Linux or Android.

## Install notes

- **[Linux handhelds](https://pocketui.xyz/install.html#linux) · pocket-ui OS 1.0.1.**
  Choose your exact model. For [Anbernic H700](https://pocketui.xyz/install.html#anbernic), flash the matching image to a spare microSD card.
  For [TrimUI Brick](https://pocketui.xyz/install.html#brick), unzip the whole package onto an empty FAT32 card, including the hidden `.tmp_update` folder.
  Insert the card and power on. Some models need [extra boot steps](docs/INSTALL-DUAL-BOOT.md).
- **[pocket-ui for Android](https://pocketui.xyz/install.html#android) · [1.0.1](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v1.0.1-android.1).**
  On Android 8 or later with a 64-bit ARM chip and built-in controls, install `pocket-ui-android.apk` or **[install with Obtainium](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522xyz.pocketui.app%2522%252C%2522url%2522%253A%2522https%253A%252F%252Fgithub.com%252Frobbyczgw-cla%252Fpocket-ui%2522%252C%2522author%2522%253A%2522robbyczgw-cla%2522%252C%2522name%2522%253A%2522pocket-ui%2522%252C%2522preferredApkIndex%2522%253A0%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522fallbackToOlderReleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255Epocket-ui%2520for%2520Android%2520%255C%2522%252C%255C%2522filterReleaseNotesByRegEx%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522verifyLatestTag%255C%2522%253Afalse%252C%255C%2522dontSortReleasesList%255C%2522%253Afalse%252C%255C%2522useLatestAssetDateAsReleaseDate%255C%2522%253Afalse%252C%255C%2522trackOnly%255C%2522%253Afalse%252C%255C%2522versionExtractionRegEx%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522matchGroupToUse%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522versionDetection%255C%2522%253Atrue%252C%255C%2522releaseDateAsVersion%255C%2522%253Afalse%252C%255C%2522useVersionCodeAsOSVersion%255C%2522%253Afalse%252C%255C%2522apkFilterRegEx%255C%2522%253A%255C%2522%255Epocket-ui-android%255C%255C%255C%255C.apk%2524%255C%2522%252C%255C%2522invertAPKFilter%255C%2522%253Afalse%252C%255C%2522autoApkFilterByArch%255C%2522%253Afalse%252C%255C%2522appName%255C%2522%253A%255C%2522pocket-ui%255C%2522%252C%255C%2522shizukuPretendToBeGooglePlay%255C%2522%253Afalse%252C%255C%2522allowInsecure%255C%2522%253Afalse%252C%255C%2522exemptFromBackgroundUpdates%255C%2522%253Afalse%252C%255C%2522skipUpdateNotifications%255C%2522%253Afalse%252C%255C%2522about%255C%2522%253A%255C%2522Cozy%2520retro%2520handheld%2520frontend%2520and%2520built-in%2520player%2520for%2520Android%255C%2522%257D%2522%257D)** for automatic updates.
  Grant All files access (or pick a games folder) and press A to play. The app includes a built-in player for classic consoles. Arcade, Neo Geo, PS2, GameCube, Wii, 3DS and Xbox games open in emulator apps you install yourself.
- **[Miyoo Mini family](https://pocketui.xyz/install.html#miyoo-mini) · [pocket-ui mini 1.0](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/mini-v1.0.0).**
  Use Allium on the Mini Flip, Plus or v4, or OnionOS on the Plus or v4.
  Unzip `pocket-ui-mini-1.0.0.zip` at the root of your card, next to `Roms`. Open **Apps → pocket-ui mini**.
  New installs start with the built-in player turned on, with four save slots, screenshots and 60 fps **Pixel Transparency** (**Subtle**, **Authentic** and **Strong**). Change it any time in Settings under **Games & player → Built-in player**.

**Anbernic H700:** start with **BaseOS H700 Edition**, our recommended choice. Flash it to a spare microSD card. There is one image per model for 12 Anbernic H700 handhelds (RG35XX 2024 and Plus share one). BaseOS system updates install from **Settings → System → Updates**, over Wi-Fi or from an offline `.bosupd` file. Prefer ROCKNIX? The ROCKNIX image for your model is there as an alternative.

**Pre-alpha builds:** TrimUI Smart Pro S and the OS images for RG556, RG Rotate and RG Vita Pro are test builds. Use them at your own risk, with no warranty, on a spare microSD card.

<a href="https://pocketui.xyz/install">All downloads</a> · [Supported systems](https://pocketui.xyz/systems.html) · [First evening with your card](https://pocketui.xyz/guide.html) · [Update without Wi-Fi](https://pocketui.xyz/install.html#offline-updates)

## Flip the box over

<p align="center">
  <img src="docs/media/readme-spines-snes.webp" width="260" alt="Harvest Moon picked on the Super Nintendo shelf, above a row of boxes with their original spines.">
  <img src="docs/media/readme-back-pokemon.webp" width="260" alt="The back of the Pokémon Crystal box shows six badges and a level 44 Typhlosion from the save file.">
  <img src="docs/media/readme-manual-gba.webp" width="260" alt="The Metroid Fusion instruction booklet, open to page one of 44.">
</p>

On **Linux and Android**, press **SELECT** in Game details to turn any game's **3D Box**, then press **Y** to read the back at full width. When a game has a scanned ScreenScraper back, it fills the back cleanly; press **L2** (or tap the save card hint) to switch to your Living Box Back save card.
With **Living Box Backs**, 70+ games show your progress straight from your in-game save, even offline. 16 new classics join in 1.0, across PlayStation, Mega Drive, NES and more. [See all supported games](docs/CASE-KNOWS.md).
PlayStation games now sit in clear jewel cases. Arcade games get their own **Arcade Cabinet** in Cabinet view, on Linux and Android.

- **Find a game for tonight.** Pick a mood, a play style or the time you have, and [Lens](docs/user/curator.md#lens) narrows down the games you already own. It works offline, and you can keep any search as a shelf that updates itself.
- **Fill the shelf.** Turn on ScreenScraper in **Settings → Games → Box art & downloads** for original spines, cartridge labels, box backs and manuals where available.
- **Sharp 60 fps looks & tuned profiles.** Pick **CRT Phosphor** on 4:3 home consoles or **Pixel Transparency** (**Subtle**, **Authentic**, **Strong**) on handhelds under **Pause menu → Options → Picture → Look**. Built-in per-game performance profiles tune N64, PSP, Dreamcast and Linux PS2 games automatically while always letting your choices win.
- **Cozy extras & ambient lighting.** Press **Y** on Just Play for a 5-minute **Mystery Box** surprise, let an idle shelf play **Pocket TV** (muted CRT gameplay screensaver), and match stick rings or handheld LEDs to your game's cover with **Cover & console** ambient LEDs and **Desk charge candlelight** on Linux and TrimUI.
- **Make it yours in Web companion.** Turn on **Settings → Connections → Web companion** on Linux or Android to browse your library, rate games, upload games, and install **custom JSON themes** (with automatic WCAG AA contrast protection) and **community PNG bezels**. On Linux handhelds (ROCKNIX, BaseOS H700 and TrimUI Brick), Web companion also exports your in-game saves, favourites, play history and supported settings in a **Migration bundle** (copy games and save states separately). Sign in to **RetroAchievements** and optional **ScreenScraper** from your browser under **More → Accounts**.
- **Save the moment & sync.** Eight screenshot save slots, **Earlier** moments, and **Pocket Sync** between handhelds (plus Syncthing and RomM).

### Two screens, TV mode and fan translations

- **Live maps & guides on two screens.** On dual-screen **Android and Linux** handhelds, play Nintendo DS across both screens or open **Settings → Screen & sound → While playing → Manual & notes** to browse multi-map sets, shared charts, booklets, notes and Markdown walkthroughs with touch zoom and bookmarks right beside the game.
- **Auto-Dock TV mode.** Plug into a TV or monitor to switch automatically to larger text, TV layout, external wireless or USB controller as Player 1, and HDMI audio on supported Linux outputs (**Settings → Screen & sound → TV dock mode**). BaseOS H700 and Android manage HDMI audio automatically; ROCKNIX H700 keeps audio on the handheld. Unplugging restores your handheld settings untouched.
- **Fan translations and ROM hacks.** Keep [separate saves for each patch](docs/user/patches-msu1.md) so your original game keeps its own progress.

[All features](https://pocketui.xyz/features.html) · [Release notes and checksums](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v1.0.1) · [Changelog](CHANGELOG.md)

## Quick answers

- **Do I lose my stock system?** No. On the TrimUI Brick and Anbernic H700 models, put your original card back in.
  On compatible Retroid and AYN handhelds, choose Android in the boot menu. Some models need a bootloader change for Linux.
  Read the [boot and backup instructions](docs/INSTALL-DUAL-BOOT.md) first.
- **Moving from another card or system?** Put your old card in Slot 2 for a read-only first-start scan (or run **Settings → System → Advanced → Import existing library** on Linux or Android) to bring over in-game saves, favourites, ratings, missing BIOS files and covers while your games stay where they are and the original card stays untouched. On Linux handhelds (ROCKNIX, BaseOS H700 and TrimUI Brick), download a **Migration bundle** ZIP in **Web companion → Saves** (in-game saves, favourites, play history and supported settings; copy games and save states separately) and restore it onto a fresh card with automatic **Before restore** backups. On Android, **Settings → System → Save backup** keeps a visible `pocket-ui/` mirror for reinstalls.
- **Missing a game?** On Linux or Android, open **Settings → Games → Game check** to look for missing files.
- **Updating over Wi-Fi?** Open **Settings → System → Updates** on Linux or Android. In mini's Settings, choose **System & updates → Updates**.
- **Privacy.** On Linux and Android, you can turn off the default [anonymous device count](https://pocketui.xyz/legal.html#app-online) in **Settings → System → Updates**.

See the [manual](https://pocketui.xyz/docs/index.html), the [FAQ](https://pocketui.xyz/faq.html) or ask on [Discord](https://discord.gg/sDqUV4M49g).
To [report a bug](https://github.com/robbyczgw-cla/pocket-ui/issues) or email robby@robbyczesany.com, include your model, version and steps to reproduce it.
On Linux and Android, **Settings → Help & tools → Report a problem** collects logs for you.

If pocket-ui earned a spot on your handheld, **star this repository** so you can find it again.
[Join the Discord](https://discord.gg/sDqUV4M49g) for help, updates and testers, or share your setup in [Discussions](https://github.com/robbyczgw-cla/pocket-ui/discussions).

## Build and contribute

The shelf and menus live in `pocket-ui`. The built-in player, `pocket-core`, runs libretro cores. The Miyoo Mini edition lives in [mini/](mini/README.md). All of them are written in Rust.
Start with the [development guide](docs/DEVELOPING.md) and [architecture](docs/ARCHITECTURE.md).

[Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [Documentation](docs/README.md)

## Licence and credits

Copyright (C) 2026 Robby Czesany. Released under the [GNU General Public License, version 2 or later](LICENSE)
(`GPL-2.0-or-later`), without warranty. No games, ROMs or BIOS files are included.

Third-party components keep their own licences. Some cores allow only non-commercial use.
Read [NOTICE.md](NOTICE.md) before redistributing an image. Thank you to the [people and projects behind pocket-ui](CREDITS.md).
