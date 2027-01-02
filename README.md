<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-on-dark.png">
    <img src="docs/media/logo-on-light.png" width="300" alt="pocket-ui">
  </picture>
</h1>

<p align="center">
  <strong>Your retro games, back on a real shelf.</strong><br>
  Pick a box, hear the cartridge click and play. Next time, choose <strong>Continue</strong> to pick up right where you left off.
</p>

<p align="center">
  <a href="https://pocketui.xyz/try"><img src="docs/media/hero.webp" width="600" alt="The pocket-ui shelf with Axelay beside a Super Nintendo and a small TV, above a row of game boxes."></a><br>
  <a href="https://pocketui.xyz/try"><strong>Try in browser</strong></a> ·
  <a href="https://pocketui.xyz/android">Android</a> ·
  <a href="https://pocketui.xyz/romm">RomM</a> ·
  <a href="https://pocketui.xyz/docs/index.html">Manual</a> ·
  <a href="https://www.youtube.com/watch?v=b0yBdDBSrOc">Trailer (2:45)</a> ·
  <a href="https://youtu.be/pDtxym_G5fM">New in 1.1 (1:25)</a> ·
  <a href="https://discord.gg/sDqUV4M49g">Discord</a>
</p>

## Quick start

| Your handheld | Get this | Then |
|---|---|---|
| **Android** 8+, 64-bit ARM, OpenGL ES 3.0 | [Android page & APK](https://pocketui.xyz/android) | Install the APK, choose your games folder, press A |
| **Anbernic H700** (RG35XX, RG28XX, RG34XX, RG40XX, CubeXX) | [Pick your model](https://pocketui.xyz/install.html#baseos-h700) | Flash **BaseOS H700 Edition** (~400 MB, recommended) to a spare microSD card |
| **TrimUI Brick** | [Card package](https://pocketui.xyz/install.html#brick) | Unzip onto an empty FAT32 card (keep `.tmp_update`) and power on |
| **Miyoo Mini** Flip, Plus, v4 | [App ZIP](https://pocketui.xyz/install.html#miyoo-mini) | Unzip onto your Allium or OnionOS card and open **Apps → pocket-ui mini** |

Retroid, AYN Odin, R36S or something else? [Find your handheld](https://pocketui.xyz/install.html) · [Supported systems](https://pocketui.xyz/systems.html) · [Compare editions](https://pocketui.xyz/compare.html).

Free and [open source](LICENSE). No ads, no account. Bring your own games and any BIOS files they need, and back up your saves before changing cards.

> **Looking for the Android APK on GitHub Releases?** GitHub's **Latest** release points to Linux (`v1.1.0`). Android APKs ship under their own tag right alongside it: **[v1.1.0-android.1](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v1.1.0-android.1)**.

<p align="center">
  <img src="docs/media/real-family.webp" width="600" alt="Five handhelds running pocket-ui side by side: Retroid Pocket Mini V2, Anbernic RG35XX Plus, Retroid Pocket Duo, Miyoo Mini Flip and Anbernic RG35XX SP."><br>
  <sub>Tested on real handhelds: Retroid Pocket Mini V2, Anbernic RG35XX Plus, Retroid Pocket Duo, Miyoo Mini Flip and Anbernic RG35XX SP.</sub>
</p>

## Install notes

- **[Linux handhelds (pocket-ui OS 1.1.0)](https://pocketui.xyz/install.html#linux):** On **Anbernic H700**, **BaseOS H700 Edition** ships 11 fresh 1.1.0 images for 12 models (RG35XX 2024 and Plus share one), with offline updates on all models and Wi-Fi updates where available in **Settings → System → Updates**. Stable ROCKNIX images stay on 1.0.0 or 0.12.1 and update to 1.1.0 over Wi-Fi or from the card. See [boot & backup steps](docs/INSTALL-DUAL-BOOT.md) for Retroid/AYN.
- **[pocket-ui for Android](https://pocketui.xyz/install.html#android) ([v1.1.0-android.1](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v1.1.0-android.1)):** Universal APK (Android 8+, 64-bit ARM, OpenGL ES 3.0) with 24 built-in cores, or **[install with Obtainium](https://apps.obtainium.imranr.dev/redirect?r=obtainium%3A%2F%2Fapp%2F%257B%2522id%2522%253A%2522xyz.pocketui.app%2522%252C%2522url%2522%253A%2522https%3A%2F%2Fgithub.com%2Frobbyczgw-cla%2Fpocket-ui%2522%252C%2522author%2522%253A%2522robbyczgw-cla%2522%252C%2522name%2522%253A%2522pocket-ui%2522%252C%2522preferredApkIndex%2522%253A0%252C%2522additionalSettings%2522%253A%2522%257B%255C%2522includePrereleases%255C%2522%253Atrue%252C%255C%2522fallbackToOlderReleases%255C%2522%253Atrue%252C%255C%2522filterReleaseTitlesByRegEx%255C%2522%253A%255C%2522%255Epocket-ui%2520for%2520Android%2520%255C%2522%252C%255C%2522filterReleaseNotesByRegEx%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522verifyLatestTag%255C%2522%253Afalse%252C%255C%2522dontSortReleasesList%255C%2522%253Afalse%252C%255C%2522useLatestAssetDateAsReleaseDate%255C%2522%253Afalse%252C%255C%2522trackOnly%255C%2522%253Afalse%252C%255C%2522versionExtractionRegEx%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522matchGroupToUse%255C%2522%253A%255C%2522%255C%2522%252C%255C%2522versionDetection%255C%2522%253Atrue%252C%255C%2522releaseDateAsVersion%255C%2522%253Afalse%252C%255C%2522useVersionCodeAsOSVersion%255C%2522%253Afalse%252C%255C%2522apkFilterRegEx%255C%2522%253A%255C%2522%255Epocket-ui-android%255C%255C%255C%255C.apk%2524%255C%2522%252C%255C%2522invertAPKFilter%255C%2522%253Afalse%252C%255C%2522autoApkFilterByArch%255C%2522%253Afalse%252C%255C%2522appName%255C%2522%253A%255C%2522pocket-ui%255C%2522%252C%255C%2522shizukuPretendToBeGooglePlay%255C%2522%253Afalse%252C%255C%2522allowInsecure%255C%2522%253Afalse%252C%255C%2522exemptFromBackgroundUpdates%255C%2522%253Afalse%252C%255C%2522skipUpdateNotifications%255C%2522%253Afalse%252C%255C%2522about%255C%2522%253A%255C%2522Cozy%2520retro%2520handheld%2520frontend%2520and%2520built-in%2520player%2520for%2520Android%255C%2522%257D%2522%257D)**. Allow access to your games (or pick a folder) and press A. Arcade, Neo Geo, PS2, GameCube, Wii, 3DS and Xbox launch in emulator apps you install yourself.
- **[Miyoo Mini (pocket-ui mini 1.1)](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/mini-v1.1.0):** Allium (Flip, Plus, v4) and OnionOS (Plus, v4). Unzip next to `Roms` and open **Apps → pocket-ui mini** (built-in player with 4 save slots and 60 fps **Pixel Transparency**).
- **Pre-alpha builds:** TrimUI Smart Pro S and OS images for RG556, RG Rotate and RG Vita Pro are test builds (spare microSD, own risk, no warranty).

<a href="https://pocketui.xyz/install">All downloads</a> · [First evening guide](https://pocketui.xyz/guide.html) · [Offline updates](https://pocketui.xyz/install.html#offline-updates) · [Device status](docs/STATUS.md) · [Hardware measurements](docs/MEASURED.md)

## Highlights

<p align="center">
  <img src="docs/media/readme-spines-snes.webp" width="260" alt="Harvest Moon picked on the Super Nintendo shelf, above a row of boxes with their original spines.">
  <img src="docs/media/readme-back-pokemon.webp" width="260" alt="The back of the Pokémon Crystal box shows six badges and a level 44 Typhlosion from the save file.">
  <img src="docs/media/readme-manual-gba.webp" width="260" alt="The Metroid Fusion instruction booklet, open to page one of 44.">
</p>

- **3D Boxes, themes & Living Box Backs:** Press **SELECT** in Game details to open the 3D Box (**L1**/**R1** turn, **Y** Full back). [80 classics](docs/CASE-KNOWS.md) show your progress from in-game saves. With original back art, press **L2** to open the **Save card**. 16 themes including **Night Express** and **Firefly**, clear PS1 jewel cases and an **Arcade Cabinet**.
- **ScreenScraper, Lens & smart shelves:** Turn on ScreenScraper in **Settings → Games → Box art & downloads** for original spines, console logos, labels, backs and manuals. Filter offline in [Lens](docs/user/curator.md#lens) (**X** excludes values or saves a smart shelf), edit smart shelves in **Web companion → Shelves**, or press **Y** on **Just Play** for a 5-minute **Mystery Box**.
- **Pocket Media:** Watch your own films (with a CRT look on **Y**) and play music, read-only. Built into Android (**Settings → System → Pocket Media**) and a signed add-on (**Settings → System → Add-ons**) on **BaseOS H700**, **pocket-ui OS (ROCKNIX)** and TrimUI handhelds with pocket-ui's own card (**Brick**; **Brick Pro** and **Smart Pro**, experimental).
- **Built-in player & 60 fps looks:** Pause (**MENU** on H700/Brick, **HOME** on Retroid/ROCKNIX, **FN** on R36S, **BACK** on Android) for 8 screenshot save slots, rewind, cheats (including Saturn on Linux and Android), **Restart game**, **Earlier** snapshots, **CRT Phosphor**, **Pixel Transparency** and per-game 3D profiles.
- **Two screens & TV mode:** Play DS across both screens or keep **Console desk** and **Manual & notes** below. Plug supported handhelds into a TV for couch layout, wireless Player 1 and HDMI audio where supported (automatic on BaseOS H700 and Android; ROCKNIX H700 keeps audio on the handheld).
- **Web companion, RomM, Pocket Sync & extras:** Upload games, patches, custom JSON themes and PNG bezels over Wi-Fi, sync saves via **Pocket Sync** or [RomM 5.0+](https://pocketui.xyz/romm) (QR pairing), keep [separate saves per patch](docs/user/patches-msu1.md), match cover LEDs (plus **Desk charge candlelight**) and run **Pocket TV** on idle shelves.

[All features](https://pocketui.xyz/features.html) · [Release notes](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v1.1.0) · [Changelog](CHANGELOG.md)

## Quick answers

- **Do I lose my stock system?** No. Swap your original SD card back in on TrimUI Brick and Anbernic H700, or boot Android on dual-boot Retroid/AYN models ([boot notes](docs/INSTALL-DUAL-BOOT.md)).
- **Moving saves?** Use Slot 2 import, **Settings → System → Advanced → Import existing library**, or a **Migration bundle** ZIP from **Web companion → Saves** on Linux. On Android, **Settings → System → Save backup** mirrors saves to `pocket-ui/`.
- **Missing a game?** Run **Settings → Games → Game check** (read-only) to find missing BIOS files or broken discs.
- **Updates & privacy:** Update in **Settings → System → Updates** (or **System & updates → Updates** in mini). Turn off the default [anonymous device count](https://pocketui.xyz/legal.html#app-online) on the same page.

Help: [Manual](https://pocketui.xyz/docs/index.html) · [FAQ](https://pocketui.xyz/faq.html) · [Discord](https://discord.gg/sDqUV4M49g) · [GitHub Issues](https://github.com/robbyczgw-cla/pocket-ui/issues) or email robby@robbyczesany.com (pack logs with **Settings → Help & tools → Report a problem**).

## Build, licence and credits

Written in Rust (`pocket-ui`, `pocket-core` and [mini/](mini/README.md)): see [DEVELOPING.md](docs/DEVELOPING.md), [ARCHITECTURE.md](docs/ARCHITECTURE.md), [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

Copyright (C) 2026 Robby Czesany. [GPL-2.0-or-later](LICENSE), without warranty. No games, ROMs or BIOS files are included. Third-party components keep their own licences; some cores are non-commercial only. Read [NOTICE.md](NOTICE.md) and [CREDITS.md](CREDITS.md).

*Built by Robby Czesany with AI coding agents; see [how pocket-ui is made](https://pocketui.xyz/faq.html#ai) and [NOTICE.md](NOTICE.md).*
