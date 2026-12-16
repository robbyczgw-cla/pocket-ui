<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-on-dark.png">
    <img src="docs/media/logo-on-light.png" width="300" alt="pocket-ui">
  </picture>
</h1>

<p align="center">
  <strong>A shelf for your retro games.</strong><br>
  Pick a box, hear the cartridge click into place and play.<br>
  Next time, choose <strong>Continue</strong> to pick up where you left off.
</p>

<p align="center">
  <a href="https://pocketui.xyz/install.html#linux"><strong>Linux handhelds</strong></a> ·
  <a href="https://pocketui.xyz/install.html#android"><strong>Android APK</strong></a> ·
  <a href="https://pocketui.xyz/install.html#miyoo-mini"><strong>Miyoo Mini ZIP</strong></a>
</p>

<p align="center">
  <a href="https://pocketui.xyz/try"><img src="docs/media/hero.webp" width="600" alt="Try the shelf in your browser. The Cabinet layout shows Axelay beside a Super Nintendo and a CRT, above a row of game boxes."></a><br>
  <a href="https://pocketui.xyz/try">Try it in your browser</a> ·
  <a href="https://www.youtube.com/watch?v=nSJVrwJLN4Q">Watch the tour</a> ·
  <a href="https://discord.gg/sDqUV4M49g"><strong>Join Discord</strong></a>
</p>

## Choose your download

Free and [open source](LICENSE). No ads. No account required. Bring your own games and any BIOS files they need.
Back up your saves before you start.

- **[Linux handhelds](https://pocketui.xyz/install.html#linux) · pocket-ui OS 0.11.1.**
  Choose your exact model. For [Anbernic H700](https://pocketui.xyz/install.html#anbernic), flash the matching image to a spare microSD card.
  For [TrimUI Brick](https://pocketui.xyz/install.html#brick), unzip the whole package onto an empty FAT32 card, including the hidden `.tmp_update` folder.
  Insert the card and power on. Some models need [extra boot steps](docs/INSTALL-DUAL-BOOT.md).
- **[pocket-ui for Android](https://pocketui.xyz/install.html#android) · [0.11.1](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v0.11.1-android.1).**
  On Android 8 or later with a 64-bit ARM chip and built-in controls, install `pocket-ui-android.apk`.
  Allow file access, choose your games folder and press A to play. The app includes a player for classic consoles.
- **[Miyoo Mini family](https://pocketui.xyz/install.html#miyoo-mini) · [pocket-ui mini 0.11.1](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/mini-v0.11.1).**
  Use Allium on the Mini Flip, Plus or v4, or OnionOS on the Plus or v4.
  Unzip `pocket-ui-mini-0.11.1.zip` at the root of your card, next to `Roms`. Open **Apps → pocket-ui mini**.
  The optional built-in player is off by default. To try its four save slots with screenshots, open Settings and choose **Games & player → Built-in player**.

The OS images for the Anbernic RG556, RG Rotate and RG Vita Pro are pre-alpha test builds: use them at your own risk, with no warranty, and keep a spare microSD card at hand.

<a href="https://pocketui.xyz/install">All downloads</a> · [Supported systems](https://pocketui.xyz/systems.html) · [First evening with your card](https://pocketui.xyz/guide.html) · [Update without Wi-Fi](https://pocketui.xyz/install.html#offline-updates)

## Flip the box over

<p align="center">
  <img src="docs/media/readme-back-pokemon.webp" width="380" alt="The back of the Pokémon Crystal box shows six badges and a level 44 Typhlosion from the save file.">
  <img src="docs/media/readme-manual-gba.webp" width="380" alt="The Metroid Fusion instruction booklet, open to page one of 44.">
</p>

On **Linux and Android**, the back of a [supported game](https://pocketui.xyz/features.html#case-knows-games) shows progress from your save.
In Pokémon Crystal, you can check your badges and your team before you even start the game.

- **Fill the shelf.** Turn on ScreenScraper in **Settings → Games → Box art & downloads** for original spines, cartridge labels, box backs and manuals where available.
- **Find a favourite.** Browse over 70 recognized systems with 60 unified pixel-art consoles, or keep a whole series together.
- **Save the moment.** The built-in player shows a screenshot for each of eight save slots. Use **Earlier** to revisit a recent moment in supported games.
- **Take a save with you.** Pair two handhelds in **Settings → System → Pocket Sync**. Keep the Android app open while they sync.

### Manuals, two screens and fan translations

- **On pocket-ui OS**, pause and open [Manual & notes](https://pocketui.xyz/features.html#manual-notes). Read a booklet, check a guide or jot down where to go next.
- **On dual-screen Android handhelds**, [play Nintendo DS across both screens](https://pocketui.xyz/features.html#two-screens) and use the lower screen for touch controls.
- **For fan translations and ROM hacks**, keep [separate saves for each patch](docs/user/patches-msu1.md). Your original game keeps its own progress.

[All features](https://pocketui.xyz/features.html) · [Release notes and checksums](https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v0.11.1) · [Changelog](CHANGELOG.md)

## Quick answers

- **Do I lose my stock system?** No. On the TrimUI Brick and Anbernic H700 models, put your original card back in.
  On compatible Retroid and AYN handhelds, choose Android in the boot menu. Some models need a bootloader change for Linux.
  Read the [boot and backup instructions](docs/INSTALL-DUAL-BOOT.md) first.
- **Missing a game?** On Linux or Android, open **Settings → Games → Game check** to look for missing files.
- **Updating over Wi-Fi?** Open **Settings → System → Updates** on Linux or Android. In mini’s Settings, choose **System & updates → Updates**.
- **Moving to another device?** Back up in-game saves first. Save states can depend on the emulator. On Android, export your saves before uninstalling.
- **Privacy.** On Linux and Android, you can turn off the default [anonymous device count](https://pocketui.xyz/legal.html#app-online) in **Settings → System → Updates**.

See the [manual](https://pocketui.xyz/docs/index.html), the [FAQ](https://pocketui.xyz/faq.html) or ask on [Discord](https://discord.gg/sDqUV4M49g).
To [report a bug](https://github.com/robbyczgw-cla/pocket-ui/issues) or email robby@robbyczesany.com, include your model, version and steps to reproduce it.
On Linux and Android, **Settings → Help & tools → Report a problem** collects logs for you.

If pocket-ui earned a spot on your handheld, **star this repository** so you can find it again.
[Join the Discord](https://discord.gg/sDqUV4M49g) for help, updates and testers, or share your setup in [Discussions](https://github.com/robbyczgw-cla/pocket-ui/discussions).

## Build and contribute

The shelf and menus live in `pocket-ui`. The built-in player, `pocket-core`, runs libretro cores. Both are written in Rust.
Start with the [development guide](docs/DEVELOPING.md) and [architecture](docs/ARCHITECTURE.md).

[Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [Documentation](docs/README.md)

## Licence and credits

Copyright (C) 2026 Robby Czesany. Released under the [GNU General Public License, version 2 or later](LICENSE)
(`GPL-2.0-or-later`), without warranty. No games, ROMs or BIOS files are included.

Third-party components keep their own licences. Some cores allow only non-commercial use.
Read [NOTICE.md](NOTICE.md) before redistributing an image. Thank you to the [people and projects behind pocket-ui](CREDITS.md).
