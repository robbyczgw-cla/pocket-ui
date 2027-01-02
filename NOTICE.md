# Notice: what pocket-ui contains and uses

pocket-ui's own code, documents and drawings are licensed under the **GNU General Public License,
version 2 or (at your option) any later version** (see [LICENSE](LICENSE)).
Copyright (C) 2026 Robby Czesany, the author of pocket-ui (GitHub: [robbyczgw-cla](https://github.com/robbyczgw-cla)).

This file lists everything that is *not* ours, or that pocket-ui starts or downloads: under which licence, and
where it comes from. Every entry was checked against the repository or the upstream source in October 2026. Where
something could not be established it says **UNKNOWN**; nothing is guessed.

Like ROCKNIX, pocket-ui is made of and works with many open-source components, and **each keeps its own licence**.
Some of the emulators that ROCKNIX ships, and that pocket-ui starts or loads, are licensed for **non-commercial use
only**. pocket-ui itself contains none of them.

Contents: [ROCKNIX](#rocknix) | [BaseOS](#baseos) | [Emulators and cores](#emulators-and-libretro-cores) |
[System pictures](#system-pictures) | [Fonts](#fonts) | [Sounds, shaders, test files](#sounds-shaders-and-test-files) |
[Data sources](#data-sources) | [Rust crates](#rust-crates) | [No games, no BIOS](#no-games-no-bios)

## ROCKNIX

pocket-ui runs on top of [ROCKNIX](https://rocknix.org) ([source](https://github.com/ROCKNIX/distribution)),
the Linux distribution for handheld game consoles, and is **based on ROCKNIX**. It is an independent project and
is **not endorsed by, or affiliated with, the ROCKNIX team**. ROCKNIX is itself a fork of
[JELOS](https://github.com/JustEnoughLinuxOS/distribution); its README says that all licences apply and that the
JELOS team is credited.

Licences, as ROCKNIX states them in its `README.md` and `LICENSE.md` (read 2026-10-22):

| Part | Licence |
|---|---|
| ROCKNIX's original software and scripts | GNU GPL version 2 (ROCKNIX's text says "GNU GPL Version 2"; the file adapted below carries `GPL-2.0-or-later`) |
| ROCKNIX branding and images (name, logo, splash, artwork) | CC BY-NC-SA 4.0 |
| All other software in the distribution | each component's own licence; "includes components licensed for non-commercial use only" |

What this repository takes from ROCKNIX:

- No ROCKNIX image, branding or artwork. `docker/` and `scripts/vdev.sh` unpack an image the developer supplies
  into a local virtual device; the unpacked parts are git-ignored and are not ours to share.
- `deploy/portmaster-setup.sh` is a shortened adaptation of ROCKNIX's `start_portmaster.sh`
  (`SPDX-License-Identifier: GPL-2.0-or-later`, Copyright (C) 2022-present JELOS). It keeps the same steps
  without opening the PortMaster GUI. The original is GPL-2.0-or-later, the same licence as pocket-ui, so it is
  used here under the same terms; the file carries the original SPDX line and copyright notice.
- Test fixtures `src/fixtures/dolphin-wii-{classic,hremote,nunchuck,vremote}.ini` and
  `src/fixtures/dolphin-gcpad-{south,east}.ini` are unchanged copies of ROCKNIX 20261001's Dolphin controller profiles
  (`/usr/config/dolphin-emu/WiiControllerProfiles/*.ini`, `GamecubeControllerProfiles/GCPadNew.ini.{south,east}.stacked`),
  ROCKNIX's software under the GPL like pocket-ui. The unit tests read them to prove that pocket-ui's button chords
  never press a Wiimote button; they are not shipped.
- At run time pocket-ui starts ROCKNIX's own scripts (`runemu.sh`, `start_es.sh`) and emulators. They stay
  ROCKNIX's and are not part of this repository.

## BaseOS

The Anbernic H700 pre-alpha image is built on top of [BaseOS](https://github.com/pvaibhav/BaseOS).
BaseOS userspace components are licensed under the MIT License and its out-of-tree H700 kernel modules are licensed
under the GNU General Public License, version 2.0 (`GPL-2.0`). The accompanying licence and source notices are kept in
`deploy/baseos/LICENCES/` ([BaseOS-MIT.txt](deploy/baseos/LICENCES/BaseOS-MIT.txt) and
[NOTICE-GPL.txt](deploy/baseos/LICENCES/NOTICE-GPL.txt)).

## Emulators and libretro cores

None of the programs in this section is part of this repository, and pocket-ui does not ship them. They come
with ROCKNIX; `pocket-core` loads libretro cores at run time from `/usr/lib/libretro`, and pocket-ui starts the
other emulators as separate programs through ROCKNIX's `runemu.sh`.

**Libretro cores that pocket-core loads** (`src/hostsys.rs`: `HANDHELD_CORES` and `SYSTEMS`). The verdicts below come
from the source of each core at the commit ROCKNIX 20261001 builds (`PKG_VERSION` in
[`projects/ROCKNIX/packages/emulators/libretro/<core>-lr/package.mk`](https://github.com/ROCKNIX/distribution/tree/20261001/projects/ROCKNIX/packages/emulators/libretro)):
the upstream licence file and the licence lines in the source files, not only the tag in ROCKNIX's package file.
Checked 2026-10-22; the same table is machine-readable in `scripts/core-licences.txt`
(`scripts/check-core-licences.sh` lists the cores that are GPL-2.0-only). "Default" means pocket-ui routes the system
to pocket-core out of the box (`verified` in `hostsys.rs`; the rest stay on RetroArch unless a test switch is set).
The source archives were read without their submodules.

Verdicts: **GPL-2.0-or-later** (the files say "version 2 ... or (at your option) any later version"),
**GPL-3.0-or-later**, **permissive** (MIT, MPL-2.0, zlib), **non-commercial**, **GPL-2.0-only** or **mixed, with
GPL-2.0-only code** (a project that is mostly "or later" but has files that say "version 2" only).

| Core | Systems | ROCKNIX 20261001 builds | Verdict | Evidence (file: licence line) | Default |
|---|---|---|---|---|---|
| [gambatte](https://github.com/libretro/gambatte-libretro/tree/d9d6cd06382d1ced30de34d56d3609452323dab1) | Game Boy, Game Boy Color | `d9d6cd0` | **GPL-2.0-only** | `libgambatte/include/inputgetter.h`: "GNU General Public License version 2 as published by the Free Software Foundation"; `COPYING` is GPLv2, no file says "or later". Libretro glue part MIT (blipper) | yes |
| [mgba](https://github.com/libretro/mgba/tree/e31759b24e7a4e3899285ff720d7b573ac328ae7) | Game Boy Advance | `e31759b` | permissive (MPL-2.0) | `src/core/core.c`: "subject to the terms of the Mozilla Public License, v. 2.0"; bundled libpng, zlib, inih, lzma, sqlite3 are permissive | yes |
| [nestopia](https://github.com/libretro/nestopia/tree/b08b473f961e057216bc9e8c9d61054b1ab116cf) | NES | `b08b473` | GPL-2.0-or-later | `source/core/NstFds.hpp`: "version 2 of the License, or (at your option) any later version"; 618 files like it. The libretro glue has no header, `COPYING` is GPLv2 | yes |
| [snes9x](https://github.com/libretro/snes9x/tree/890b5d445538fe790aa3add3d5702c80f551e0ae) | SNES | `890b5d4` | **non-commercial** | `LICENSE`: "Snes9x is freeware for PERSONAL USE only" | yes |
| [genesis_plus_gx](https://github.com/libretro/Genesis-Plus-GX/tree/b7e79b3641eb2e322c5ba29903352e115887e83c) | Mega Drive / Genesis, Sega CD | `b7e79b3` | **non-commercial** | `LICENSE.txt`: "Redistributions may not be sold, nor may they be used in a commercial product or activity" | yes for Mega Drive and Sega CD |
| [gearsystem](https://github.com/drhelius/Gearsystem/tree/2c725424715dd41a5d6f8e97a4d318316cf9dbad) | Master System, Game Gear, SG-1000 | `2c72542` | GPL-3.0-or-later | `platforms/libretro/libretro.cpp`: "either version 3 of the License, or any later version"; blargg's `Stereo_Buffer` GPL-2+, `Blip_Buffer`/`Sms_Apu` LGPL-2.1+ | yes |
| [picodrive](https://github.com/libretro/picodrive/tree/733c711a477a642fd2006d5a7a581b2790ec36b4) | Sega 32X | `733c711` | **non-commercial** | `COPYING`: "Redistributions may not be sold, nor may they be used in a commercial product or activity" (MAME-style); a few GPL-2+ parts (DrZ80) | no |
| [beetle_pce_fast](https://github.com/libretro/beetle-pce-fast-libretro/tree/bebe2b13a840fbfd45cb501f5cd0efe01bdb1735) | PC Engine / TurboGrafx-16 (+CD) | `bebe2b1` | GPL-2.0-or-later | `mednafen/mednafen-endian.c`: "either version 2 of the License, or (at your option) any later version"; `COPYING` is GPLv2, `libretro.c` has no header | PC Engine yes, CD no |
| [beetle_supergrafx](https://github.com/libretro/beetle-supergrafx-libretro/tree/3c6fcd3deded54ebecd69408f108407ac03d11b5) | SuperGrafx | `3c6fcd3` | GPL-2.0-or-later | `libretro.cpp`, `mednafen/pce_fast/pce.cpp`: "either version 2 of the License, or (at your option) any later version"; `COPYING` is GPLv2; sampled, not a full audit | yes |
| [beetle_vb](https://github.com/libretro/beetle-vb-libretro/tree/83ed42608601fb7b01d41e4f8fb2007a37b8c84e) | Virtual Boy | `83ed426` | GPL-2.0-or-later | `libretro.cpp`, `mednafen/hw_cpu/v810/v810_cpu.cpp`: "either version 2 of the License, or (at your option) any later version"; `COPYING` is GPLv2; sampled, not a full audit | yes |
| [beetle_ngp](https://github.com/libretro/beetle-ngp-libretro/tree/a50d5ac288a81f2104ddf43195a4efdd15c72227) | Neo Geo Pocket | `a50d5ac` | GPL-2.0-or-later | `libretro.c`: "either version 2 of the License, or (at your option) any later version" | no |
| [beetle_wswan](https://github.com/libretro/beetle-wswan-libretro/tree/4b01295838ea89e3f1355bbe4cb5cf98aa6108cd) | WonderSwan | `4b01295` | GPL-2.0-or-later | `mednafen/state.c`: "either version 2 of the License, or (at your option) any later version"; `v30mz.c` is permissive (credit the author) | yes |
| [handy](https://github.com/libretro/libretro-handy/tree/bc55d462f0b2d6b073ea93dc552ebd73cec60fd1) | Atari Lynx | `bc55d46` | permissive (zlib) | `lynx/ram.h`: "Permission is granted to anyone to use this software for any purpose"; blip parts LGPL-2.1+ / GPL-2+; no top-level licence file | no |
| [stella](https://github.com/stella-emu/stella/tree/c1ffb833c8b180433b0cad76bb6b55f8dfbc46ee) | Atari 2600 | `c1ffb83` | GPL-2.0-or-later | `Copyright.txt`: "either version 2 of the License, or any later version"; source files only point to `License.txt` (the GPLv2 text) | yes |
| [prosystem](https://github.com/libretro/prosystem-libretro/tree/8a88014287c7a01cd568067e5a557d0a2b2a051f) | Atari 7800 | `8a88014` | GPL-2.0-or-later | `core/Sally.h`: "either version 2 of the License, or (at your option) any later version"; `License.txt` is GPLv2 | no |
| [pokemini](https://github.com/libretro/pokemini/tree/132111b76343559860532a1ccc094f93f1ed5650) | Pokemon Mini | `132111b` | GPL-3.0-or-later | `LICENSE`: "either version 3 of the License, or (at your option) any later version" | no |
| [pcsx_rearmed](https://github.com/libretro/pcsx_rearmed/tree/da2cb8ecd17fd0932ab6d94774c0522beebce6e3) | PlayStation | `da2cb8e` | GPL-2.0-or-later (+ LGPL-3.0-or-later part) | `frontend/main.h`: "either version 2 of the License, or (at your option) any later version"; bundles GNU Lightning (LGPL-3.0-or-later, used by the lightrec dynarec), so a binary with it is GPLv3 only | yes |
| [fbneo](https://github.com/libretro/FBNeo/tree/f3b774987e009d07f1322ebc4910532ed5b8c808) | Neo Geo, CPS1-3, arcade | `f3b7749` | **non-commercial** | `src/license.txt`: "You may not sell, lease, rent or otherwise seek to gain monetary profit"; also subject to the MAME licence | no |
| [mupen64plus_next](https://github.com/libretro/mupen64plus-libretro-nx/tree/f275caf4b2bfa1e6d1c51636746ea793f3d80320) | Nintendo 64 | `f275caf` | **mixed, with GPL-2.0-only code** | `GLideN64/LICENSE`: "GLideN64 is licensed under the GNU General Public License version 2" (its own files carry no header). Glue and `mupen64plus-core` files are "version 2 ... or any later version"; also GPL-3.0-only xBRZ, LGPL-3.0 gles2n64 and CC0/MIT parts | yes |
| [flycast](https://github.com/flyinghead/flycast/tree/c3763d8fc4208dd6f8f0bc456383543b8406a8a0) | Dreamcast | `c3763d8` | GPL-2.0-or-later (+ GPL-3.0 parts) | `core/cheats.cpp`, `shell/libretro/libretro.cpp`: "either version 2 of the License, or (at your option) any later version"; bundles GPL-3.0-only xBRZ and GPL-3+ `iso9660.h`, so a binary with it is GPLv3 only | yes |
| [nodosumi](https://github.com/cloudwithax/nodosumi/tree/70c5be7b1cd0a2a0d497ad7fcae735784dbbe8a5) | Dreamcast (TrimUI Brick) | `70c5be7` | GPL-3.0-or-later | `LICENSE.txt` and `COPYRIGHT.md` specify GNU General Public License v3 or later. Bundles BSD-3-Clause (`vixl`, `capstone`, `libchdr`, `inih`) and MIT/Public Domain (`glad`) components. Built with upstream stability patches `scripts/nodosumi/pr-3.patch` to `pr-7.patch` | Brick standalone only |
| [ppsspp](https://github.com/hrydgard/ppsspp/tree/facf1f401c5fe1cf56c66463352c80ec1f2f7419) | PSP | `facf1f4` | **mixed, with GPL-2.0-only code** | `Common/CPUDetect.cpp`: "the Free Software Foundation, version 2.0." (no "or later"; Dolphin-derived, also `Arm64Emitter.cpp`, `PrxDecrypter.h`); most other files say "version 2.0 or later versions"; upstream xBRZ excluded from the Android and Brick builds | yes |
| [melondsds](https://github.com/JesseTG/melonds-ds/tree/bc4e4b67d2d470d7c682810a1e892cafd6f9082b) | Nintendo DS | `bc4e4b6` | GPL-3.0-or-later | `src/libretro/exceptions.cpp`: "either version 3 of the License, or (at your option) any later version" | yes |
| [yabasanshiro](https://github.com/libretro/yabause/tree/39535a6abcad5abf9f71c8b2a7975f005ee12ed6) | Sega Saturn | `39535a6` | GPL-2.0-or-later | `yabause/src/yabause.c`: "either version 2 of the License, or (at your option) any later version"; GPL-2-only files are macOS/Qt-only | yes |
| [yabause (Brick software build)](https://github.com/libretro/yabause/tree/8926b0c6c347f8c5c755911ddb0ac695420ffbf8) | Sega Saturn (experimental) | `8926b0c` | GPL-2.0-or-later | `yabause/src/vidsoft.c`: version 2 or later; software renderer, interpreter; dependencies retain their notices | Brick standalone only |
| [dosbox_pure](https://github.com/schellingb/dosbox-pure/tree/7f6e8fb7385fa446d1444d671063268520bf9b54) | DOS | `7f6e8fb` | GPL-2.0-or-later | `dosbox_pure_libretro.cpp`: "either version 2 of the License, or (at your option) any later version"; README: "version 2 or later" | yes |
| [scummvm](https://github.com/libretro/scummvm/tree/292e409938384ac0b3819a336c61fbb71dcbb9c3) | ScummVM | `292e409` | GPL-3.0-or-later | `video/avi_decoder.h`: "either version 3 of the License, or (at your option) any later version" | yes |
| [fake08](https://github.com/jtothebell/fake-08/tree/814991a2571ad3970e386cef48f3b148aa1c27b9) | PICO-8 | `814991a` | permissive (MIT) | `LICENSE.MD`: "License: MIT" | yes |
| [tic80](https://github.com/nesbox/TIC-80/tree/7020500a6e88f6ee91301933bb77f082a10e10f5) | TIC-80 | `7020500` | permissive (MIT) | `LICENSE`: "MIT License" | yes |

What the table shows:

- ROCKNIX's `PKG_LICENSE` does not match the source for three cores it tags GPL-2.0-or-later: gambatte is GPL-2.0-only in every file,
  and mupen64plus_next and ppsspp contain GPL-2.0-only files (GLideN64, Dolphin-derived `CPUDetect.cpp` and
  `Arm64Emitter.cpp`). libretro's "GPLv2" for the others is only the licence text's version; their files say "or later".
- The upstream trees include xBRZ in flycast, ppsspp and mupen64plus_next, and GNU Lightning in pcsx_rearmed.
  The components linked into a core depend on its build. See the platform patches for exclusions.
- The TrimUI Brick standalone card includes mupen64plus_next, ppsspp, flycast and nodosumi. Flycast is the Dreamcast
  default. Nodosumi is a separate choice. The PPSSPP source archive includes the patches from
  `scripts/ppsspp/`. `no-xbrz-aarch64.patch` removes xBRZ and replaces cpu_features with Linux hardware
  capability flags. mupen64plus_next, ppsspp and flycast
  link the Brick's own libGLESv2/libEGL (not shipped) and compile against the Khronos EGL/GLES headers (MIT/Apache-2.0, not shipped); nodosumi
  loads GLES 3 dynamically through libretro's `get_proc_address`. ppsspp's bundled ffmpeg
  (linux/aarch64 static libraries, LGPL-2.1-or-later, built by `ffmpeg/linux_arm64.sh`) is part of the binary; its source and that script are in the ppsspp source archive.
- The check is `scripts/check-core-licences.sh` (table: `scripts/core-licences.txt`); see "How the licences fit
  together" below.

**Standalone emulators and frontends that pocket-ui starts or talks to** (`src/standalone.rs`,
`src/emu_settings.rs`, `deploy/pine.py`), licence as ROCKNIX tags them:

| Program | Used for | Licence |
|---|---|---|
| [ARMSX2](https://github.com/ARMSX2/ARMSX2) | PlayStation 2 | GPL-3.0-or-later |
| [Dolphin](https://github.com/dolphin-emu/dolphin) | GameCube, Wii | GPL-2.0-or-later |
| [Azahar](https://github.com/azahar-emu/azahar) | Nintendo 3DS | GPL-2.0-or-later |
| [RetroArch](https://github.com/libretro/RetroArch) | every system pocket-ui does not host itself | GPL-3.0-or-later |
| [hakuX-lr](https://github.com/portare-ch/hakuX-lr) core 0.38.0 (portare-ch, based on rfandango's [hakuX](https://github.com/rfandango/hakuX)) | Xbox, in RetroArch (`src/hakux.rs`, experimental) | GPL-3.0-or-later (with FEX and other parts under their own licences, texts in `/storage/pocket-ui/hakux/licenses`) |
| [PortMaster](https://github.com/PortsMaster/PortMaster-GUI) | PC game ports (`src/ports.rs`) | MIT (each port has its own licence) |

Every other emulator ROCKNIX ships (and pocket-ui can start through `runemu.sh`) keeps its own licence; see
ROCKNIX.

**DraStic (Nintendo DS) by Exophase, closed source.** Not part of pocket-ui and not in this repository. The pocket-ui OS
images for the Allwinner H700 handhelds carry it unchanged inside ROCKNIX's SYSTEM (`usr/config/drastic`), exactly as
ROCKNIX does. The basis is the author's 2017 forum statement that there is no real harm in keeping it distributed
(`LICENSE.pdf` in that folder; ROCKNIX's `licenses/DRASTIC.pdf`): a tolerance, not a formal licence. There is no source
code to offer. We remove it from the images on the author's request. Its BIOS replacement is BSD-licensed (Gilead
Kutnick, `usr/config/drastic/system/drastic_bios_readme.txt`).

**Xbox: hakuX-lr 0.38.0 by portare-ch (PortareOS), based on hakuX by rfandango (GPL-3.0-or-later), release `linux-v0.38.0` built from
`dbc8b167782a84d20c41be7feb9d0f19e5f9a4a8`** pocket-ui ships that release's core unchanged (`hakux_libretro.so`, renamed from
`hakux-lr_libretro.so`) in its own folder, `/storage/pocket-ui/hakux`; it is loaded by ROCKNIX's RetroArch,
a separate GPL-3.0-or-later program that pocket-ui starts, as ARMSX2 or Dolphin are. pocket-ui and the core do not share
a process. Source of the shipped binary: <https://github.com/portare-ch/hakuX-lr> at that commit (GPL-3.0-or-later); `SOURCE.txt` beside
the core says the same, with the checksums. The licence texts of the core and its parts travel with it.

**How the licences fit together.** pocket-ui is GPL-2.0-or-later, so it can be combined with GPL-2.0 code and,
by the "or later", with GPL-3.0 code. The cores are not part of this repository or of the pocket-ui programs:
`pocket-core` loads the ones ROCKNIX installs, at run time, the same arrangement as RetroArch and other libretro
frontends. Three of them contain GPL-2.0-only code (gambatte, parts of mupen64plus_next and ppsspp). Six Rust crates
that pocket-ui and pocket-core link (`winit`, `glutin`, `glutin_egl_sys`, `dpi`, and the 7z reader's `sevenz-rust2` and
`lzma-rust2`) are Apache-2.0, which the FSF
counts as compatible with GPLv3 but not with GPLv2-only code. We state this so you can judge it yourself. If you hold
rights in one of these components and see a problem, please open an issue; we would rather change a default than
argue.

**Non-commercial cores.** snes9x, genesis_plus_gx, picodrive and fbneo may not be used commercially. pocket-ui
itself is not restricted by them, since it does not contain them, but an image or a device that bundles them
cannot be sold, and anyone who redistributes such an image must keep to those terms. A release image meant for
anything beyond private and non-commercial use has to be built without them.

## Save media pictures

The memory cards in `assets/save_media/` (the pause menu's Save and Load, `src/save_media.rs`) are described file by
file in [assets/save_media/SOURCES.md](assets/save_media/SOURCES.md): the PlayStation, PS2 and Dreamcast VMU pictures
were converted with PixelLab from three **public-domain** photographs by Evan Amos on Wikimedia Commons, the GameCube
memory card, Xbox memory unit and Memory Stick Duo generated with PixelLab from text alone. No logo or lettering is on
them.

## The room's props and window

The plant, lamp, cactus, bookend, trophy, framed "100 %", figurines, the window with its four skies and the pieces on its
sill (`assets/media/props/`) were generated with PixelLab from text alone; how each was made is in
[assets/media/props/pixellab-assets.json](assets/media/props/pixellab-assets.json). No photograph, logo or lettering is
in them.

The season pieces (garland, bow, wreaths, advent wreath, sparklers, snow globe, pine-cone candle,
`assets/media/seasons/`) were generated with PixelLab from text alone too: [assets/media/seasons/SOURCES.md](assets/media/seasons/SOURCES.md).

## Consoles at a game's start

The consoles with their lids and trays that take a game in Cozy's launch (`assets/media/rig/`) are PixelLab conversions of
public-domain photos (Evan Amos, Wikimedia Commons) and one CC0 photo of a disc tray, all logos and lettering painted out:
file by file in [assets/media/rig/SOURCES.md](assets/media/rig/SOURCES.md).

## Cartridge backs at a game's start

The derived images below are **modified via PixelLab** (cropped, lettering removed with the
photograph's own plastic, brightness/colour adjusted, converted to pixel art and cut out).
Each derived PNG is marked with the stated licence, separately from the program's GPL;
its author, source and licence are also recorded in its PNG text metadata. For the GBA
CC BY-SA image keep the attribution and licence, identify further changes, and share
adaptations under CC BY-SA 4.0. The other four derived images are released under CC0 1.0.
The photographers do not endorse this application.

| Derived asset (in `assets/media/game/`) | Author | Photograph / source | Licence of source and derived asset | Modification |
| --- | --- | --- | --- | --- |
| `gba-back.png` | ITEagle Europe (Sebastiaan Broekhoven) | [Game Boy Advance game cartridges - rear view.jpg](https://commons.wikimedia.org/wiki/File:Game_Boy_Advance_game_cartridges_-_rear_view.jpg) | [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) | modified via PixelLab |
| `gb-back.png` | Christopher Wells | [Baseball cartridge (JP), 02_cartridge_back.jpg](https://archive.org/details/baseball-cartridge-jp) | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) | modified via PixelLab |
| `gbc-back.png` | Christopher Wells | [Harvest Moon 3 GBC cartridge (JP), 02_cartridge_back.jpg](https://archive.org/details/harvest-moon-3-gbc-cartridge-jp) | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) | modified via PixelLab |
| `ds-back.png` | Christopher Wells | [Lux-Pain cartridge (NA), 02_cartridge_back.jpg](https://archive.org/details/lux-pain-cartridge-na) | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) | modified via PixelLab |
| `gg-back.png` | AOMAF2024 (Wikimedia Commons user) | [Game gear cartridge.jpg](https://commons.wikimedia.org/wiki/File:Game_gear_cartridge.jpg) (the front; no free photo of the back was found) | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) | the front picture `gg.png` (modified via PixelLab) with its label and SEGA oval filled with its own shell plastic, mirrored as seen from behind |
| `ngp-back.png` | Joho345 (photo), Hic et nunc (cut-out) | [DonkeyKongAtari2600-(white background).JPG](https://commons.wikimedia.org/wiki/File:DonkeyKongAtari2600-(white_background).JPG) (the plain cartridge picture `cart.png`; no free photo of a Neo Geo Pocket cartridge was found) | [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) | `cart.png` (modified via PixelLab) with its label filled with its own shell plastic, mirrored as seen from behind, coloured to the system plastic |

Full preparation and attribution: [assets/media/game/REAR-SOURCES.md](assets/media/game/REAR-SOURCES.md).

## Masking tape

The masking tape on the home-made label of a game without box art (`assets/media/tape/tape.png`, `src/tape_label.rs`)
is cut from a CC0 photo: "A roll of beige masking tape partially unwound" by Manjil Aryal,
[WordPress Photo Directory](https://wordpress.org/photos/photo/38768c59e6/),
[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/); straightened, cut, recoloured cream and mirrored to
repeat. The derived picture is CC0 1.0 as well. How it was made: [assets/media/tape/SOURCES.md](assets/media/tape/SOURCES.md).

## Real box pictures examples

The four examples on the Real box pictures card ("New in this version" 0.8.0, `assets/screenscraper-samples/`, `features::SAMPLES`)
are the real print art of Tobu Tobu Girl's 2017 cartridge release: its box spine, box back, cartridge label and manual
page 5, cut and resized from the print files in Tangram Games' own download (https://tangramgames.itch.io/tobutobugirl).
Box, label and manual art © 2017 Tangram Games, artwork by Lukas Erritsø Hansen,
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) (the page's "Asset license"). The card names the game, the
holder and the licence under the picture. Sources, hashes and cuts: [assets/screenscraper-samples/SOURCES.md](assets/screenscraper-samples/SOURCES.md);
the licence text: `assets/screenscraper-samples/CC-BY-4.0.txt`.

## System pictures

### Console colours (Game Boy Advance, Game Boy Color, Nintendo 64, GameCube, Nintendo DS)

Each file is a **PixelLab** image-to-pixelart conversion of a photograph of the real console in that colour, with the
brand lettering painted out, or (where the table says so) such a file with its plastic laid onto another colour; no
console was drawn from code. The pictures are photos by Evan-Amos, public domain; the Nintendo 64 and GameCube colours also name the photo their plastic colour was measured from. Licence of
the derived files: as the general system-picture licence below.

| Derived asset | Photo | Original licence | Changes |
|---|---|---|---|
| `assets/systems/colours/gba-milky.png`, `assets/media/rig/gba-milky/base.png` | [Nintendo-Game-Boy-Advance-Milky-Blue-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Milky-Blue-FL.jpg) | Public domain | modified via PixelLab; stickers, emboss and button lettering painted out |
| `assets/systems/colours/gba-pink.png`, `assets/media/rig/gba-pink/base.png` | [Nintendo-Game-Boy-Advance-Pink-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-Pink-FL.jpg) | Public domain | as above |
| `assets/systems/colours/gbc-dandelion.png`, `assets/media/rig/gbc-dandelion/base.png` | [Game-Boy-Color-Yellow.jpg](https://commons.wikimedia.org/wiki/File:Game-Boy-Color-Yellow.jpg) | Public domain | modified via PixelLab; lettering and emboss painted out, turned onto the original rig's pose |
| `assets/systems/colours/n64-iceblue.png`, `assets/media/rig/n64-iceblue/` | [N64-Console-Orange.jpg](https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg) (Evan-Amos, public domain); plastic colour measured from [N64 Clear Blue with Super Mario 64](https://commons.wikimedia.org/wiki/File:N64_Clear_Blue_with_Super_Mario_64_20100603.jpg) by Noa Kosanovic | Public domain; colour source CC BY 3.0 | modified via PixelLab; recoloured, lettering painted out |
| `assets/systems/colours/n64-jungle.png`, `assets/media/rig/n64-jungle/` | as above; plastic colour measured from [Jungle green Nintendo 64](https://commons.wikimedia.org/wiki/File:Jungle_green_Nintendo_64_(10448842084).jpg) by Valentin Kozin | Public domain; colour source CC BY 2.0 | as above |
| `assets/systems/colours/gamecube-jetblack.png`, `assets/media/rig/gamecube-jetblack/` | [GameCube-Set.jpg](https://commons.wikimedia.org/wiki/File:GameCube-Set.jpg) and the GameCube rig photos (Evan-Amos, public domain); plastic colour measured from [12 Gamecubes](https://commons.wikimedia.org/wiki/File:12_Gamecubes.JPG) by Ursinx | Public domain; colour source CC BY-SA 4.0 | modified via PixelLab; recoloured, lettering painted out |
| `assets/systems/colours/gba-arctic.png`, `assets/media/rig/gba-arctic/base.png` | [Nintendo-Game-Boy-Advance-White-FL.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-Game-Boy-Advance-White-FL.jpg) | Public domain | modified via PixelLab; stickers, emboss and button lettering painted out |
| `assets/systems/colours/n64-fireorange.png`, `assets/media/rig/n64-fireorange/` | [N64-Console-Orange.jpg](https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg) (Evan-Amos, public domain); the insert scene's pictures are the Nintendo 64 rig photos with this photo's plastic colour | Public domain | modified via PixelLab; recoloured, lettering painted out |
| `assets/systems/colours/n64-watermelon.png`, `assets/media/rig/n64-watermelon/` | as n64-iceblue; plastic colour measured from [Nintendo 64 Rouge Translucide](https://commons.wikimedia.org/wiki/File:Nintendo_64_Rouge_Translucide.JPG) by Aurélien POUZAT | Public domain; colour source CC BY-SA 3.0 | as n64-iceblue |
| `assets/systems/colours/n64-grape.png`, `assets/media/rig/n64-grape/` | the n64-fireorange files above (public domain) | Public domain | its orange plastic laid onto a grape purple chosen by hand (no colour photo), pixel for pixel; no new conversion |
| `assets/systems/colours/gamecube-spice.png`, `assets/media/rig/gamecube-spice/` | as gamecube-jetblack; plastic colour from the orange plastic of [N64-Console-Orange.jpg](https://commons.wikimedia.org/wiki/File:N64-Console-Orange.jpg) (Evan-Amos) | Public domain | modified via PixelLab; recoloured, lettering painted out |
| `assets/systems/colours/gamecube-platinum.png`, `assets/media/rig/gamecube-platinum/` | as gamecube-jetblack; plastic colour from the silver console of [GameCube-Silver-Optional-Set.jpg](https://commons.wikimedia.org/wiki/File:GameCube-Silver-Optional-Set.jpg) (Evan-Amos) | Public domain | as above |
| `assets/systems/colours/gamecube-pearl.png`, `assets/media/rig/gamecube-pearl/` | as gamecube-jetblack; plastic colour measured from [12 Gamecubes](https://commons.wikimedia.org/wiki/File:12_Gamecubes.JPG) by Ursinx | Public domain; colour source CC BY-SA 4.0 | as above |
| `assets/systems/colours/nds-red.png`, `assets/media/rig/nds-red/base.png` | the DS rig photo [Nintendo-DS-Fat-Blue.jpg](https://commons.wikimedia.org/wiki/File:Nintendo-DS-Fat-Blue.jpg) (Evan-Amos, public domain); plastic colour measured from [NDS-12.16.2005_161430](https://commons.wikimedia.org/wiki/File:NDS-12.16.2005_161430_(74274542).jpg) by Lordcolus | Public domain; colour source CC BY 2.0 | modified via PixelLab; recoloured, lettering painted out |
| `assets/systems/colours/gbc-teal.png`, `assets/media/rig/gbc-teal/base.png` | the gbc-dandelion files above (public domain) | Public domain | its yellow plastic laid onto a teal chosen by hand (no colour photo), pixel for pixel; no new conversion |

The colour files take only the **colour** of the plastic from the CC BY / CC BY-SA photos (named above, credited here);
their pictures are the public-domain photos, changed.

### Optional Game Boy Advance SP pictures

Four of these derived assets are dedicated under **[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)**,
an exception to the general system-picture licence below; `assets/media/rig/gba-sp/top.png` is licensed under
**[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)** (its source photo's licence). Each was **modified via PixelLab**.

| Derived asset | Photo author | Source | Original licence | Changes |
|---|---|---|---|---|
| `assets/systems/gba-sp.png` | Evan-Amos; photo retouch SerhioMagpie | [Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg) | Public domain (PD-self) | modified via PixelLab; inserted cartridge removed by masked inpainting, lettering removed, cut out |
| `assets/media/rig/gba-sp/base.png` | Evan-Amos; photo retouch SerhioMagpie | [Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg) | Public domain (PD-self) | modified via PixelLab; inserted cartridge removed by masked inpainting, lower shell separated |
| `assets/media/rig/gba-sp/over.png` | Evan-Amos; photo retouch SerhioMagpie | [Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg) | Public domain (PD-self) | modified via PixelLab; empty-port edit, photographed shell and slot rim separated as occlusion layer |
| `assets/media/rig/gba-sp/under.png` | Evan-Amos; photo retouch SerhioMagpie | [Gameboy-Advance-SP-Mk2.jpg](https://commons.wikimedia.org/wiki/File:Gameboy-Advance-SP-Mk2.jpg) | Public domain (PD-self) | modified via PixelLab; photographed screen panel registered to hinge |
| `assets/media/rig/gba-sp/top.png` | PiaCarrot | [Game Boy Advance SP Close.jpg](https://commons.wikimedia.org/wiki/File:Game_Boy_Advance_SP_Close.jpg) | [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/) (the derived picture too) | modified via PixelLab; the closed lid's face warped onto the lid's shape, Nintendo plate left out, recoloured Pearl Blue |

**Flame Red** and **Cobalt Blue** (`assets/systems/colours/gba-sp-flame.png`, `gba-sp-cobalt.png`,
`assets/media/rig/gba-sp-flame/`, `gba-sp-cobalt/`): the Pearl Blue SP's pixel-art picture and rig frames
(`assets/systems/gba-sp.png`, `assets/media/rig/gba-sp/pixel_*.png`) with only their palette recoloured to a colour
chosen by hand (no colour photo, no new conversion). They share the licence of those pixel-art files (the pixel-art
console pictures, below).

The SP reuses the GBA cartridge faces, including the **CC BY-SA 4.0** rear asset credited above;
the console picture's CC0 dedication does not change that cartridge licence.

The pixel-art console pictures in `assets/systems/` (compiled into pocket-ui by `src/system_art.rs`) are
described in full, file by file, in [assets/systems/SOURCES.md](assets/systems/SOURCES.md). In short:

- **Photos:** 36 photographs by Evan Amos (and, from 2026-11-02, public-domain photos of an Amiga 500 Plus and a ZX Spectrum +2, from 2026-11-11 one of an arcade cabinet, see SOURCES.md) on Wikimedia Commons, each marked **public domain** on its Commons file
  page (licence read from the Commons API and the file pages on 2026-10-22, for the last 15 on 2026-10-27).
- **Conversion:** each photo was converted to pixel art with [PixelLab](https://www.pixellab.ai)
  (`image-to-pixelart`), then cut out and cleaned with our own scripts in `assets/systems/tools/`. Every logo,
  brand name and model lettering was painted over, so the pictures carry no trademarks.
- **NEC PC-98:** `pc-9800.png` was generated from text with OpenAI GPT Image 2 and retouched at sprite size.
- **Generated from text:** `supergrafx.png` and `pokemini.png`: no public-domain photo of these two exists, so they were
  made with PixelLab (`create-image-pixflux`) from text prompts alone, no photo and no input image, on 2026-10-27
  (prompts and seeds in `assets/systems/SOURCES.md` and `pixellab-assets.json`). They are in the style of the others
  and not exact pictures of the hardware; they carry no logo.
- **Drawn for this project:** `pico-8.png` and `ports.png` (a generic cartridge and a folder of cartridges), made
  with `tools/draw_generic.py`. They copy no real product.
- **PixelLab's terms** ([Terms of Service](https://www.pixellab.ai/termsofservice), last updated 2025-11-23, read
  2026-10-22): the user owns the copyright in what is created with PixelLab and may use, modify and distribute
  it for any purpose, commercial use included (sections 1.3 and 3.3). The exception is training other models on
  the output without PixelLab's written permission (sections 1.2 and 3.3). The user is responsible for the
  rights in the input images (here: public-domain photos). By using the service the user also agrees to the
  Open RAIL-M licence (section 4.1).
- **Licence of the result:** the pictures are the project's own derivative work of public-domain photos and ship
  with pocket-ui under GPL-2.0-or-later. PixelLab's restriction on training other models is a term between
  PixelLab and its user; it is not part of the GPL and is not passed on to recipients.

The raw material of the first experiments (converted photos with their logos still on, and text-generated console
props) is not part of the public repository, and nothing in the program uses it.

## Interface pictures

The small pixel-art pictures of the interface in `assets/ui-art/` (compiled into pocket-ui by `src/ui_art.rs`) are
described file by file in [assets/ui-art/SOURCES.md](assets/ui-art/SOURCES.md). In short:

- **Generated from text prompts:** the empty pages' vignettes and the Year in review's stickers were made with
  PixelLab (`create-image-pixflux`) from text prompts alone, no input image; the prompts and seeds are in
  `assets/ui-art/pixellab-assets.json`. PixelLab's terms as above: the user owns what is created and may
  distribute it for any purpose.
- **Made from photographs:** Just Play's emblem (`emblem-justplay.png`): Evan Amos's Atari 5200 cartridge photo (public
  domain on Wikimedia Commons, Atari label painted over) and a CC0 photo of dice (Ready Elements), converted with
  PixelLab `image-to-pixelart`; file pages and licences in SOURCES.md.
- **Drawn for this project:** the handhelds (`tools/draw_devices.py`, from their published proportions, no photo
  traced, no logos) and the Settings icons (`tools/draw_icons.py`).
- **pocket-ui's mark** (`logo.png`, the cartridge): PixelLab `create-image-pixflux` from a text prompt alone, then
  finished by hand (warm greys, the label's stripes and "p", the gold contacts).
- **The photo album's case and instant photo** (`assets/media/album/`, `src/album_paint.rs`): from photos converted with
  PixelLab `image-to-pixelart`, file pages and licences in [assets/media/album/SOURCES.md](assets/media/album/SOURCES.md).
  The instant photo's frame (Polaroid fd01.png, CC0) and the open plastic case (Amaray-case.jpg, public domain) carry no
  conditions. **`case-cardboard.png` is CC BY-SA 4.0:** it is made from "Flipper Zero Video Game Module opened retail box
  and manual" by Siarhei V ([Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Flipper_Zero_Video_Game_Module_opened_retail_box_and_manual.jpg),
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)), its print left out, combined with a CC0 cardboard photo and
  modified via PixelLab; this derived picture is shared under CC BY-SA 4.0.
- **Licence of the result:** GPL-2.0-or-later, like pocket-ui (the cardboard case above: CC BY-SA 4.0). No logo, brand name or lettering of anyone else is in any
  of them; the only letter is the "p" on pocket-ui's own mark.

## Fonts

| Font | Where | Licence | Notes |
|---|---|---|---|
| Barlow Medium, Barlow Condensed SemiBold (version 1.408) | `assets/fonts/`; compiled into the binaries (`src/text.rs`, `src/font_style.rs`) | SIL Open Font License 1.1 | Copyright 2017 The Barlow Project Authors ([source](https://github.com/jpt/barlow)), designer Jeremy Tribby. Licence text: `assets/fonts/OFL.txt` |
| Pixelify Sans SemiBold and Regular | `assets/fonts/`; compiled into the binaries (`src/font_style.rs`), used by Settings → Theme → Font (Pixel) | SIL Open Font License 1.1 | Copyright 2021 The Pixelify Sans Project Authors ([source](https://github.com/eifetx/Pixelify-Sans)). Static Latin instances of the official variable fonts; the Pixelify Sans files are modified: the letters C and c (the original's read as O and o), Z and 5 are redrawn (`scripts/pixelify-glyphs.py`), advance widths and spacing unchanged, no Reserved Font Name is declared. Licence texts: `assets/fonts/OFL.txt` |
| Departure Mono Regular (version 1.500) | `assets/fonts/DepartureMono-Regular.otf`; compiled into the binaries (`src/font_style.rs`), the Retro style's letters (Settings → Look → Style → Retro) | SIL Open Font License 1.1 | Copyright 2022–2024 Helena Zhang ([source](https://github.com/rektdeckard/departure-mono), release `DepartureMono-1.500.zip`). The release's OTF file with the 76 Vietnamese letters it lacks added from its own pixels (`scripts/departure-vietnamese.py`, no original glyph changed); no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Caveat Brush Regular | `assets/fonts/CaveatBrush-Regular.ttf`; compiled into the binaries (`src/tape_label.rs`), the handwriting on the label of a game without box art | SIL Open Font License 1.1 | Copyright 2015 Google Inc. ([source](https://github.com/googlefonts/caveat), designer Impallari Type; the file of google/fonts `ofl/caveatbrush`). Cut down to Latin with fonttools (U+0020-007E, U+00A0-017F, punctuation), hinting dropped, no glyph changed; no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Titillium Web Regular, Bold | `store/test-catalog/src/fonts/`; packed into the test store's `type-titillium` package only, not compiled in | SIL Open Font License 1.1 | Copyright (c) 2009-2011 Accademia di Belle Arti di Urbino and students of MA course of Visual design. Licence text: `store/test-catalog/src/fonts/OFL.txt` (also inside the package as `Titillium-OFL.txt`) |
| Galmuri11 Regular (version 2.40.4) | `assets/fonts/Galmuri11-KSX1001.ttf`; compiled into the binaries (`src/text_fallback.rs`), the Korean letters of the Retro style | SIL Open Font License 1.1 | Copyright (c) 2019-2025 Lee Minseo ([source](https://github.com/quiple/galmuri), release `Galmuri-v2.40.4.zip`). Cut down with fonttools to the 2,350 hangul syllables of KS X 1001, the compatibility jamo and a few marks (`scripts/korean-fonts.py`), hinting dropped, no glyph changed; no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Noto Sans KR Regular (version 2.004) | `assets/fonts/NotoSansKR-Regular-KSX1001.otf`; compiled into the binaries (`src/text_fallback.rs`), the Korean letters of the Barlow style | SIL Open Font License 1.1 | Copyright 2014-2021 Adobe ([source](https://github.com/notofonts/noto-cjk), `Sans/SubsetOTF/KR`). Cut down the same way; no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Fusion Pixel Font 12px proportional zh_hans (version 2026.11.10) | `assets/fonts/FusionPixel12-zh_hans-CJK.otf`; a file next to the programs (`src/text_fallback.rs`), the Chinese and Japanese letters of the Retro style | SIL Open Font License 1.1 | Copyright (c) 2022 TakWolf ([source](https://github.com/TakWolf/fusion-pixel-font), release `fusion-pixel-font-12px-proportional-otf-v2026.11.10.zip`); made from Ark Pixel Font (Copyright (c) 2021 TakWolf, OFL 1.1), Cubic 11 (OFL 1.1, with the M+ fonts' notices) and Galmuri (Copyright (c) 2019-2025 Lee Minseo, OFL 1.1). Cut down with fonttools to GB 2312's hanzi, JIS X 0208's kanji, the kana, CJK punctuation and the full-width forms (`scripts/cjk-fonts.py`), hinting dropped, no glyph changed; no Reserved Font Name is declared. Licence texts: `assets/fonts/OFL.txt` |
| Noto Sans SC Regular (version 2.004) | `assets/fonts/NotoSansSC-Regular-CJK.otf`; a file next to the programs (`src/text_fallback.rs`), the Chinese and Japanese letters of the Barlow style | SIL Open Font License 1.1 | Copyright 2014-2021 Adobe ([source](https://github.com/notofonts/noto-cjk), `Sans/SubsetOTF/SC`). Cut down the same way; no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Fusion Pixel Font 12px proportional ja (version 2026.11.10) | `assets/fonts/FusionPixel12-ja-CJK.otf`; a file next to the programs (`src/text_fallback.rs`), the Japanese letter forms of the Retro style | SIL Open Font License 1.1 | Copyright (c) 2022 TakWolf ([source](https://github.com/TakWolf/fusion-pixel-font)), made from Ark Pixel Font, Cubic 11 and Galmuri as above. Cut down with fonttools to JIS X 0208's kanji, the kana, CJK punctuation and the full-width forms (`scripts/cjk-fonts.py --ja`), no glyph changed; no Reserved Font Name is declared. Licence texts: `assets/fonts/OFL.txt` |
| Noto Sans JP Regular (version 2.004) | `assets/fonts/NotoSansJP-Regular-CJK.otf`; a file next to the programs (`src/text_fallback.rs`), the Japanese letter forms of the Barlow style | SIL Open Font License 1.1 | Copyright 2014-2021 Adobe ([source](https://github.com/notofonts/noto-cjk), `Sans/SubsetOTF/JP`). Cut down the same way; no Reserved Font Name is declared. Licence text: `assets/fonts/OFL.txt` |
| Noto Sans CJK SC Regular | Not shipped: pocket-ui uses the system's copy if present (ROCKNIX installs it at `/usr/share/fonts/truetype/noto-cjk/`), for Japanese, Chinese and Korean letters (`src/text_fallback.rs`) | SIL Open Font License 1.1 (ROCKNIX's package) | Nothing of it is in this repository or our binaries |
| 8x8 bitmap glyphs (crate `font8x8` 0.3.1) | linked as a Rust crate | MIT | The crate says the glyph data comes from public-domain IBM VGA fonts |

The OFL requires the copyright notice and licence text to travel with every copy of the fonts. For an image,
that means shipping `assets/fonts/OFL.txt` with it.

## Sounds, shaders and test files

- **UI sounds:** short sample files (`assets/ui-sounds/`, the menu sounds and the sounds of the cases and of a disc
  going in) generated with ElevenLabs sound effects under a paid plan, which allows commercial use and
  redistribution; edited by us. Sources: [assets/ui-sounds/SOURCES.md](assets/ui-sounds/SOURCES.md).
- **Hardware sounds** (`assets/ui-sounds/`, the cartridges, cards, lids, CRT TV and power switches of the insert and the
  way back): real recordings from Freesound, all CC0 1.0 (public domain dedication), cut, filtered and levelled by us:
  `cart-in.wav` from "Cartridge" by CrimsonGalaxies ([Freesound 723363](https://freesound.org/s/723363/));
  `cart-out.wav` from "pop in / pop out" by Mafon2 ([Freesound 218938](https://freesound.org/s/218938/));
  `hh-cart-in.wav` from "Inserting and Removing GBA Cartridge" by DexD73 ([Freesound 677386](https://freesound.org/s/677386/));
  `hh-cart-out.wav` from "Inserting and Removing GBA Cartridge" by DexD73 ([Freesound 677386](https://freesound.org/s/677386/));
  `card-in.wav` from "Nintendo DS cartridge removal and insertion" by rothgarblue ([Freesound 504658](https://freesound.org/s/504658/));
  `card-out.wav` from "Nintendo DS cartridge removal and insertion" by rothgarblue ([Freesound 504658](https://freesound.org/s/504658/));
  `lid-open.wav` from "GameCube Disc Drive Open and Close" by steeltowngaming ([Freesound 538507](https://freesound.org/s/538507/));
  `disc-shut.wav` from "GameCube Disc Drive Open and Close" by steeltowngaming ([Freesound 538507](https://freesound.org/s/538507/));
  `umd-open.wav` from "old psp opening and closing" by KeeganLab ([Freesound 708404](https://freesound.org/s/708404/));
  `umd-shut.wav` from "old psp opening and closing" by KeeganLab ([Freesound 708404](https://freesound.org/s/708404/));
  `crt-on.wav` from "CRT TV Switches On" by Fission9 ([Freesound 693860](https://freesound.org/s/693860/));
  `tv-static.wav` from "TV static" by MieckevanHoek ([Freesound 765159](https://freesound.org/s/765159/));
  `tv-off.wav` from "CRT TV turn on and off" by Sanderboah ([Freesound 838726](https://freesound.org/s/838726/));
  `switch-on.wav` from "Toggle switch On Off" by cookies+policy ([Freesound 556636](https://freesound.org/s/556636/));
  `switch-off.wav` from "Toggle switch On Off" by cookies+policy ([Freesound 556636](https://freesound.org/s/556636/));
  `floppy-in.wav` from "Floppy Disk Insert" by JoBot__ ([Freesound 795758](https://freesound.org/s/795758/));
  `floppy525-in.wav` from "Inserting floppy disk and closing drive latch" by micropolis ([Freesound 636260](https://freesound.org/s/636260/));
  `tape-in.wav` from "cassette tape action 2.wav" by cognito perceptu ([Freesound 98329](https://freesound.org/s/98329/)). Each file with its cut in `assets/ui-sounds/SOURCES.md`.
- **NES, motorized tray and plastic disc case recordings** (`assets/ui-sounds/`). `nes-door-shut.wav` is adapted
  from "NES door slam.mp3" by florn ([Freesound 454468](https://freesound.org/s/454468/), [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)).
  It was trimmed, mixed to mono, filtered, faded and levelled. The other clips are CC0 1.0. XenosNS recorded the NES
  cartridge, lartti the CD player's tray, ottoojala the jewel case, and ryanharding95 and ewellis the DVD cases.
  See [SOURCES.md](assets/ui-sounds/SOURCES.md) for each file and its source.
- **The film tearing off a sealed case** (`assets/ui-sounds/wrap-tear.wav`): cut from "sound saran plastic wrap unroll
  tear wrap put down - homemade.wav" by buzzatsea ([Freesound 431217](https://freesound.org/people/buzzatsea/sounds/431217/)),
  CC0 1.0 (public domain dedication), a real recording, not generated; cut, filtered and levelled by us.
- **The film over a sealed case** (`assets/media/shrink-wrap/glare.png`): the glare of shrink film measured in the photo
  "Cellofan.jpg" by Holger.Ellgaard ([Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Cellofan.jpg)), marked
  public domain; how in `assets/media/shrink-wrap/SOURCES.md`.
- **Shaders** (`src/shaders/`, `src/picture_fx.rs`, `mini/src/core_video.rs`): written for the project. The native **Pixel Transparency** look (`EFFECT 8` in `src/shaders/video.frag`, constants in `src/picture_fx.rs`, and the ARMv7 NEON software renderer in `mini/src/core_video.rs`) is inspired by and adapted from [PT-SkyWalker541](https://github.com/SkyWalker541/PT-SkyWalker541) by **SkyWalker541**, licensed under the **MIT License** (compatible with GPLv2):

  > MIT License
  >
  > Copyright (c) 2026 SkyWalker541
  >
  > Permission is hereby granted, free of charge, to any person obtaining a copy
  > of this software and associated documentation files (the "Software"), to deal
  > in the Software without restriction, including without limitation the rights
  > to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  > copies of the Software, and to permit persons to whom the Software is
  > furnished to do so, subject to the following conditions:
  >
  > The above copyright notice and this permission notice shall be included in all
  > copies or substantial portions of the Software.
  >
  > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  > IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  > FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  > LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  > OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  > SOFTWARE.
- **Test ROMs:** `scripts/testroms.py` writes small original test ROMs (colour bars and a tone) for systems with
  no free game. They are generated, not stored, and are ours.
- **Test store catalog** (`store/test-catalog/`): our own test pattern core (`testpattern.c`), a screen-frame
  pack made by our code, a small shell tool, the Titillium fonts above, and a catalog signed with the store key (the private key lives outside the
  repository).
  The catalog's own metadata still says MIT for the packages we wrote; they are ours and fall under
  GPL-2.0-or-later like the rest.
- **Screenshots** in `docs/` show pocket-ui itself. Some of them show frames of a Game Boy Color game, uCity
  (Antonio Niño Díaz, [AntonioND/ucity](https://github.com/AntonioND/ucity)), licensed GPL-3.0-or-later with
  art and music under CC BY-SA 4.0 (its readme, recorded in `assets/starter-pack.json`). Whether the screenshots meet the
  art licence (attribution, share-alike) has not been assessed.

## RetroAchievements

- **rcheevos** (`vendor/rcheevos/`): the RetroAchievements client library, version 12.5.0 from
  [RetroAchievements/rcheevos](https://github.com/RetroAchievements/rcheevos), **MIT** (`vendor/rcheevos/LICENSE`,
  compatible with GPLv2). Compiled into `pocket-ui` and `pocket-core` by `build.rs`; `vendor/rcheevos/UPSTREAM` says
  which files were taken. `vendor/rcheevos/libretro/libretro.h` is rcheevos' own test copy of the libretro structures,
  same licence.
- **The RetroAchievements service** (`retroachievements.org`): used only when the user signs in with their own
  account (Settings → RetroAchievements). Achievement sets, badges and the player's data come from the site at run
  time and are cached on the device (`/storage/.config/pocket-ui/achievements/`). **Not shipped**; they belong to
  RetroAchievements and its contributors.

## Data sources

- **libretro thumbnails** (box art): downloaded by the user's device at run time from
  `thumbnails.libretro.com` (`src/covers.rs`) and cached there. **Not shipped** with pocket-ui or any image. The
  artwork belongs to its rights holders; the collection states no licence.
- **No-Intro game lists** (recognising a cartridge game by its CRC-32, `src/rom_id.rs`): downloaded by the user's
  device at run time from [libretro-database](https://github.com/libretro/libretro-database) (`metadat/no-intro`,
  CC BY-SA 4.0 as a repository; the lists come from [No-Intro](https://datomatic.no-intro.org)) and kept on the
  card as CRC → name tables. **Not shipped** with pocket-ui or any image.
- **PortMaster catalog** (`ports.json`, `src/ports.rs`): downloaded at run time from
  [PortMaster-New](https://github.com/PortsMaster/PortMaster-New) (MIT) and cached on the device. Ports are
  installed through PortMaster; each port has its own licence. pocket-ui lists ports that need no extra
  game files and ports that need the player's own files (it explains where to copy them and never downloads them).
- **Cheat files** (`.cht`, `src/cheats.rs`): read from `/usr/share/libretro-database/cht`, which ROCKNIX
  ships. The Brick card and its OTA also carry an unchanged subset for the card's systems, under CC BY-SA 4.0,
  pinned by `scripts/brick-cheats-data.py` to commit `4de37d2c8042d9d0f608c43006c9b35438c536ce`.
  The package includes upstream LICENSE and README.md plus subset attribution in `app/licences/libretro-database/`,
  with source URL, archive checksum and inventory in `app/database/MANIFEST.json`. The files are stored unchanged, each
  compressed on its own, in one file (`app/cores/cht.pack`, `src/cheat_pack.rs`). The data is fetched at card
  build time; it is not checked into this repository.
- **Wikidata** (game facts: year, developer, publisher, genre, series, players, review scores):
  `assets/gamedb.bin`, built by `scripts/build-gamedb.py` from the [Wikidata](https://www.wikidata.org) query
  service. Wikidata's data is released under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/); the
  game card still names it ("Facts: Wikidata, CC0", scores "via Wikidata").
- `assets/curatordb.bin` and `assets/data/curator-tags.json` (Curator's feel tags) are our own data, derived at
  build time from those CC0 facts, under pocket-ui's licence. No Wikipedia or other copyrighted text is included.
- **Wikipedia** (the game card's description): **not shipped**. The device fetches the article's lead text when a
  card is opened and caches it under the data folder (`src/wiki_text.rs`). The card shows the article and licence
  ("Text: Wikipedia, CC BY-SA 4.0"). Opening a card lets Wikipedia see which article was asked for.

## Rust crates

131 crates end up in the aarch64 build (119 linked into the programs, 12 only run at build time), 253 in the full
dependency graph (all platforms, including a macOS development build). For every crate with a choice, the
GPLv2-compatible option is the one used: MIT, BSD, ISC, Zlib, Unlicense, 0BSD and Unicode-3.0 qualify; for
`MIT OR Apache-2.0` the MIT side is used. There is no copyleft or non-commercial crate among them.

The photo album's small JPEGs are written with `jpeg-encoder` (MIT OR Apache-2.0, with parts under the IJG licence):
this software is based in part on the work of the Independent JPEG Group.

**Not compatible with GPLv2 (Apache-2.0 only), linked into `pocket-ui` and `pocket-core`:** `winit` 0.30.13,
`glutin` 0.32.3, `glutin_egl_sys` 0.7.1, `dpi` 0.1.2 (Apache-2.0 AND MIT), and `sevenz-rust2` 0.25.0 and `lzma-rust2`
0.25.0, which read 7z games. Apache-2.0 is fine with
GPL-3.0-or-later but not with GPL-2.0-only (see "How the licences fit together" above). `gl_generator` and
`khronos_api` (also Apache-2.0) only run in a build script of `glutin_egl_sys`; they are not linked, and the EGL
bindings they generate are compiled in.

- The list with name, version and licence: [docs/THIRD-PARTY-CRATES.md](docs/THIRD-PARTY-CRATES.md), generated by
  `scripts/third-party.sh` from `Cargo.lock` (run it again after any dependency change).
- The licence and notice files that the crates' licences require to accompany a binary:
  `scripts/third-party.sh --texts FILE` collects them from the sources of the crates. `gl_generator` and
  `khronos_api` ship no licence file in their packages.

## No games, no BIOS

The pocket-ui source repository contains no game, ROM, BIOS or firmware file, key or third-party emulator binary. The
source names BIOS files (`src/hostsys.rs`) only so it can tell the user which one is missing; the user supplies
them. `scripts/check-release-tree.py` enforces this before a release.

pocket-ui does not include games, ROMs, BIOS files or ROCKNIX itself, and nothing here offers any. Game footage and
box art on pocketui.xyz, in `docs/media/hero.webp` and in the manual's screenshots (`docs/user/pictures/`) belong
to their owners. `scripts/check-release-tree.py` checks a tree, a tar or an image for them.

## Optional bundled gpSP for H700

The H700 GBA update includes gpSP (GPL-2.0-or-later), revision
5819380c2ffb0900219d700a382ee68c464ebb99 from https://github.com/libretro/gpsp.
The release's `cores/gpsp/` folder contains COPYING, the corresponding source, the ARM64 build recipe and the
instruction-cache synchronization header used by that build. The emulator remains a separate dynamically loaded library.

## Bundled bsnes-hd for Mode 7 HD

The ROCKNIX packages and app updates include bsnes-hd by DerKoun (GPL-3.0), revision
fc26b25ea236f0f877f0265d2a2c37dfd93dfde9 from https://github.com/DerKoun/bsnes-hd (the revision ROCKNIX 20261001
builds), for Options > Picture > Mode 7 on cards whose system has no bsnes-hd of its own. Its Game Boy part comes from
SameBoy by Lior Halphon (MIT). The release's `cores/bsnes-hd/` folder contains both licence texts, the corresponding
source and the build recipe (`scripts/build-bsnes-hd.sh`). The emulator remains a separate dynamically loaded library.

## Bundled arqGBA

The ROCKNIX packages, images and app updates, the TrimUI Brick card and the dArkOS port include arqGBA (formerly armGBA) by
Magnominus (GPL-2.0-or-later), revision 06ce1ec11cfb9dccd05b7ca287f622b181f3310a (v2.6.1) from
https://github.com/Arqulation/arqGBA, as an optional Game Boy Advance, Game Boy and Game Boy Color emulator. As arqGBA credits
them, it contains code from mGBA by Jeffrey Pfau and contributors (MPL-2.0) and from SameBoy by Lior Halphon (MIT), and the Mega
Duck laptop parts from Super Junior SameDuck by bbbbbr (Expat). Built into it is Arqulators (GPL-2.0-or-later), revision
ff0bf482daabb1fe4439c324e0b5d67ee6b1a89b from https://github.com/Arqulation/Arqulators, the code shared by the Arqulation
emulators. Its source carries parts under BSD-3-Clause (MAME, SGSR, ymfm), ISC (ares), MIT (emu2413, SameBoy) and the SIL Open Font
License 1.1, and files of libretro-common by the RetroArch team (MIT, with two public domain notices by Alexander Peslyak) whose 41
different notices stand in the source files. zlib 1.3.1 by Jean-loup Gailly and Mark Adler (zlib licence, revision
51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf) is linked into it. The release's `cores/armgba/` folder contains the licence texts,
the libretro-common notices (`NOTICES-libretro-common.txt`), the written offer for the corresponding source of all three and the
build recipe (`scripts/build-armgba.sh`). The emulator remains a separate dynamically loaded library. pocket-ui for Android carries
the same revisions in its APK, built with the Android NDK as its other cores (`android/cores.lock.json`,
`scripts/android/build-cores.py`) against Android's own zlib; Android lists its licence texts under Licences and its corresponding
source is part of the APK's core source offer.

## Controller mapping data

`assets/controllers/gamecontrollerdb.txt` is an altered subset of the Linux records from
[SDL_GameControllerDB](https://github.com/mdqinc/SDL_GameControllerDB), retrieved 2026-11-06.
It retains its **zlib licence**, Copyright (C) 1997-2025 Sam Lantinga; the unchanged licence is in
`assets/controllers/LICENSE`. These are SDL joystick indices, translated using each evdev node's capabilities.

## DSperate

DSperate by beebono and contributors, with the dsperate-lr libretro wrapper by thwonp,
uses GPL-3.0-or-later. Wrapper revision: 27b9d76fb4c900d29f9629806f316527b5da90c2;
engine revision: 286f72107917b5842ee2e8d4da7ed80c0a4fec2b (v4.4.1), with pocket-ui's patches in scripts/dsperate/.
Its build uses the Khronos Vulkan headers (Vulkan-Headers 6802bb4, Apache-2.0 or MIT), which its source archive includes with
their licence; nothing links against libvulkan.
Sources: https://github.com/beebono/DSperate and https://github.com/thwonp/dsperate-lr.
The libretro API header retains its MIT notice; the FreeBIOS replacement by Gilead
Kutnick uses BSD-2-Clause. The embedded Noto Sans font data retains OFL-1.1, and
WenQuanYi Micro Hei retains GPL-3+ with its font exception. All notices accompany
the core, including the complete patched corresponding source and the build recipe.
The codes for analog sticks that DSperate links in (`usrcheat-analog.dat`) have no licence. Neither the core nor its
source archive has them.
Our changes provide a shared cross-toolchain build, Clang/API-26 portability,
remappable stylus and layout actions, physical pointer mapping and presentation
state restoration. No proprietary BIOS or game content is supplied.
The player supplies libretro audio-buffer feedback for automatic frame skipping;
skipped pictures are reported as repetitions.
Linux releases carry these files in cores/dsperate; Android lists them under Licences.
