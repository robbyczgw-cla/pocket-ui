# Credits

- [ROCKNIX](https://rocknix.org) and its contributors: the operating system pocket-ui runs on.
- **BaseOS.** BaseOS provides the system underneath our H700 pre-alpha image. Thank you to its developers.
- [libretro](https://www.libretro.com) and the authors of the cores pocket-core and RetroArch load.
- The [libretro thumbnail collection](https://thumbnails.libretro.com) for the box art.
- [Wikidata](https://www.wikidata.org) for the game facts on the game card (year, developer, publisher, genre,
  series, players, review scores). They are CC0 (public domain); `assets/gamedb.bin` is a compact copy built by
  `scripts/build-gamedb.py`.
- [Wikipedia](https://en.wikipedia.org) for the game descriptions, under
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). They are not part of pocket-ui: the device
  loads an article's lead when a card is opened and names the article and the licence under the text.
- [PortMaster](https://portmaster.games) for the ports catalogue.
- ARMSX2, Dolphin and Azahar, the standalone emulators for PlayStation 2, GameCube and Wii, and 3DS.
- [hakuX-lr](https://github.com/portare-ch/hakuX-lr) by portare-ch (PortareOS), based on [hakuX](https://github.com/rfandango/hakuX)
  by rfandango, for Xbox (experimental); pocket-ui ships its 0.38.0 release core
  (GPL-3.0-or-later, see [NOTICE.md](NOTICE.md)).
- [arqGBA](https://github.com/Arqulation/arqGBA) (formerly armGBA) with [Arqulators](https://github.com/Arqulation/Arqulators)
  by Magnominus (GPL-2.0-or-later), with code from mGBA by Jeffrey Pfau
  and contributors (MPL-2.0) and SameBoy by Lior Halphon (MIT), as an optional Game Boy Advance, Game Boy and Game Boy Color
  emulator; pocket-ui ships its v2.6.1 core (see [NOTICE.md](NOTICE.md)).
- [RetroAchievements](https://retroachievements.org) and its rcheevos library (MIT), in `vendor/rcheevos`.
- **SkyWalker541** for [PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541) (MIT), which inspired the native Pixel Transparency handheld look in `pocket-ui` and `pocket-ui mini` (see [NOTICE.md](NOTICE.md)).
- Retroid's [u-boot for the Pocket devices](https://github.com/RetroidPocket/u-boot), used by the dual-boot setup.
- [plorpOS](https://github.com/thwonp/plorpOS) and [base618](https://github.com/thwonp/base618) by Thwonp (MIT) for the
  RG Rotate's findings and the low-battery levels (warn at 10 %, save and switch off at 5 %); pocket-ui's code is its own.
- [NextUI](https://github.com/LoveRetro/NextUI) and MinUI for the ideas behind the interface.
- Barlow, by Jeremy Tribby, for the interface font, and Titillium Web for the test store's font package.
- [Galmuri](https://github.com/quiple/galmuri), by Lee Minseo, and [Noto Sans KR](https://github.com/notofonts/noto-cjk)
  (both SIL OFL 1.1), for the Korean letters of the Retro and Barlow styles.
- [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font), by TakWolf (made from Ark Pixel Font, Cubic 11 and
  Galmuri), and [Noto Sans SC and JP](https://github.com/notofonts/noto-cjk) (both SIL OFL 1.1), for the Chinese and
  Japanese letters of the Retro and Barlow styles.
- Caveat Brush, by Impallari Type (SIL OFL 1.1), for the handwriting on the home-made label of a game without box art,
  and Manjil Aryal's CC0 photo of a roll of masking tape (WordPress Photo Directory) for its tape
  ([assets/media/tape/SOURCES.md](assets/media/tape/SOURCES.md)).
- [Evan Amos](https://commons.wikimedia.org/wiki/User:Evan-Amos), whose public-domain console photographs on Wikimedia
  Commons are the base of the system pictures ([assets/systems/SOURCES.md](assets/systems/SOURCES.md)).
- Freesound contributors XenosNS, lartti, ottoojala, ryanharding95 and ewellis for CC0 recordings of cartridges, trays
  and disc cases. The NES door is adapted from "NES door slam.mp3" by florn, trimmed, mixed to mono, filtered, faded and
  levelled. [Recording](https://freesound.org/s/454468/) · [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) · [All sound sources](assets/ui-sounds/SOURCES.md)
