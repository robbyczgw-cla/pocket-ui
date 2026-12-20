# Android core package evidence

The APK bundles every core of the lock except heavy optional download cores (Azahar and Dolphin, delivered through the optional core channel so the base APK stays slim): PPSSPP (with its system files), melonDS DS, Mupen64Plus-Next, DSperate, mGBA, Nestopia (NES and Famicom Disk System), bsnes, Gearsystem, Beetle WonderSwan, Stella, ClownMDEmu, Gambatte, Beetle PCE Fast (PC Engine and PC Engine CD), Beetle NGP, Handy, PCSX ReARMed, SwanStation (optional PlayStation core), Flycast, YabaSanshiro, armGBA (the GBA default, a choice for GB/GBC), GBA DS (optional dual-screen GBA choice), PicoDrive (Sega 32X and Sega CD), FAKE-08 (PICO-8) and DOSBox Pure (DOS). Optional channel downloads add Azahar (Nintendo 3DS) and Dolphin (GameCube and Wii, with its pinned `Data/Sys` files). Build success and runtime smoke evidence are recorded separately.
No Snes9x, Genesis Plus GX, FBNeo or old MAME binary (including MAME 2003-Plus, whose classic MAME 0.78 licence prohibits commercial distribution) is bundled.

| Core | Source revision | Licence evidence | Package |
|---|---|---|---|
| mGBA (GB/GBC/GBA) | [libretro/mgba 7a12d6d4b9acb14c0ae62c9166b6a2f3d08007f6](https://github.com/libretro/mgba/tree/7a12d6d4b9acb14c0ae62c9166b6a2f3d08007f6) | [LICENSE: MPL 2.0](https://github.com/libretro/mgba/blob/7a12d6d4b9acb14c0ae62c9166b6a2f3d08007f6/LICENSE); source notices retain their own copyright | ARM64 API 26, NDK 27.2, `libmgba_libretro.so` |
| Nestopia (NES / FDS) | [2110d21b7174455ec98948bb474147dea0e3cad0](https://github.com/libretro/nestopia/tree/2110d21b7174455ec98948bb474147dea0e3cad0) | [COPYING](https://github.com/libretro/nestopia/blob/2110d21b7174455ec98948bb474147dea0e3cad0/COPYING) plus [NstFds.hpp: GPL 2 or later](https://github.com/libretro/nestopia/blob/2110d21b7174455ec98948bb474147dea0e3cad0/source/core/NstFds.hpp); libretro-common MIT notices retained | `libnestopia_libretro.so`; FDS reads user-supplied `disksys.rom` |
| bsnes (SNES) | [63ee22f7af8f5d1ada295c2c98fd7bf261fa62a7](https://github.com/libretro/bsnes/tree/63ee22f7af8f5d1ada295c2c98fd7bf261fa62a7) | [LICENSE.txt: GPL 3 only; support libraries ISC](https://github.com/libretro/bsnes/blob/63ee22f7af8f5d1ada295c2c98fd7bf261fa62a7/LICENSE.txt), [internal GB: MIT](https://github.com/libretro/bsnes/blob/63ee22f7af8f5d1ada295c2c98fd7bf261fa62a7/bsnes/gb/LICENSE). The full GPL 3 text also accompanies Gearsystem | `libbsnes_libretro.so` |
| Gearsystem (SMS/GG) | [6032d9d722707ce08ccac2462b021b77173ab1d4](https://github.com/drhelius/Gearsystem/tree/6032d9d722707ce08ccac2462b021b77173ab1d4) | [LICENSE: GPL 3](https://github.com/drhelius/Gearsystem/blob/6032d9d722707ce08ccac2462b021b77173ab1d4/LICENSE) plus [GearsystemCore.cpp: or later](https://github.com/drhelius/Gearsystem/blob/6032d9d722707ce08ccac2462b021b77173ab1d4/src/GearsystemCore.cpp); miniz MIT notice retained | `libgearsystem_libretro.so` |


| Beetle WonderSwan | [4b01295838ea89e3f1355bbe4cb5cf98aa6108cd](https://github.com/libretro/beetle-wswan-libretro/tree/4b01295838ea89e3f1355bbe4cb5cf98aa6108cd) | [COPYING](https://github.com/libretro/beetle-wswan-libretro/blob/4b01295838ea89e3f1355bbe4cb5cf98aa6108cd/COPYING) and `mednafen/state.c`: GPL 2 or later | `libmednafen_wswan_libretro.so` |
| Stella (2600) | [ba52c43b9eda950eb0c0eec69cda9b17dee8c39b](https://github.com/libretro/stella/tree/ba52c43b9eda950eb0c0eec69cda9b17dee8c39b) | [Copyright.txt](https://github.com/libretro/stella/blob/ba52c43b9eda950eb0c0eec69cda9b17dee8c39b/Copyright.txt), `License.txt`: GPL 2 or later | `libstella_libretro.so`; NDK uses `-pthread`, no separate `libpthread` |
| ClownMDEmu (Mega Drive cartridges) | [d43c2708b0a31c285ce16724b6c4a2e92af07346](https://github.com/Clownacy/clownmdemu-libretro/tree/d43c2708b0a31c285ce16724b6c4a2e92af07346) | [LICENCE.txt](https://github.com/Clownacy/clownmdemu-libretro/blob/d43c2708b0a31c285ce16724b6c4a2e92af07346/LICENCE.txt), `README.md`: AGPL 3 or later; recursive pinned dependencies and their notices accompany the exact source | `libclownmdemu_libretro.so` (Mega Drive cartridges; Sega CD uses PicoDrive) |
| PCSX ReARMed (PlayStation) | [libretro/pcsx_rearmed 7b0e8f8fadfbce3d170d195b9d9eecaabfa08c8e](https://github.com/libretro/pcsx_rearmed/tree/7b0e8f8fadfbce3d170d195b9d9eecaabfa08c8e) | [COPYING: GPL 2](https://github.com/libretro/pcsx_rearmed/blob/7b0e8f8fadfbce3d170d195b9d9eecaabfa08c8e/COPYING); `frontend/libretro.c`, `libpcsxcore/psxbios.c`: GPL 2 or later; libchdr BSD-3-Clause, lzma public domain, zstd BSD, miniz MIT and libretro-common MIT notices retained | `libpcsx_rearmed_libretro.so`; `Makefile.libretro`, ARM64 dynarec, NEON GPU, CHD; no BIOS bundled (HLE without one) |
| Gambatte (optional GB/GBC) | [d9d6cd06382d1ced30de34d56d3609452323dab1](https://github.com/libretro/gambatte-libretro/tree/d9d6cd06382d1ced30de34d56d3609452323dab1) | [COPYING](https://github.com/libretro/gambatte-libretro/blob/d9d6cd06382d1ced30de34d56d3609452323dab1/COPYING), `libgambatte/src/gambatte.cpp`: **GPL 2 only**, not relabelled or later | `libgambatte_libretro.so`; separate state namespace from mGBA |
| Flycast (Dreamcast) | [flyinghead/flycast c3763d8fc4208dd6f8f0bc456383543b8406a8a0](https://github.com/flyinghead/flycast/tree/c3763d8fc4208dd6f8f0bc456383543b8406a8a0) | `LICENSE` and `core/emulator.cpp`: GPL 2 or later; linked `core/deps/xbrz/xbrz.cpp`: GPL 3 only (the later-version option of the host selects GPL 3); pinned libchdr, rcheevos, asio and tinygettext notices retained | `libflycast_libretro.so`; GLES3, AArch64 dynarec, Vulkan/standalone audio/UI disabled |
| armGBA (GBA default; GB/GBC choice) | [MagnominusGit/armGBA a70182ade0ff4e8eef3f0c987627739e0aa12401](https://github.com/MagnominusGit/armGBA/tree/a70182ade0ff4e8eef3f0c987627739e0aa12401) (v2.1.1) | [LICENSE: GPL 2 or later](https://github.com/MagnominusGit/armGBA/blob/a70182ade0ff4e8eef3f0c987627739e0aa12401/LICENSE); parts from mGBA [MPL 2.0](https://github.com/MagnominusGit/armGBA/blob/a70182ade0ff4e8eef3f0c987627739e0aa12401/LICENSES/MPL-2.0.txt) and SameBoy [MIT](https://github.com/MagnominusGit/armGBA/blob/a70182ade0ff4e8eef3f0c987627739e0aa12401/LICENSES/SameBoy.txt); Mega Duck laptop parts [Expat](https://github.com/MagnominusGit/armGBA/blob/a70182ade0ff4e8eef3f0c987627739e0aa12401/libretro/megaduck/LICENSE) | `libarmgba_libretro.so` (upstream's own CMake Android path: `ARMGBA_JIT=ON`, no SDL app); Android's own `libz.so`; separate state namespace (`.cores/armgba`); the Game Boy Advance default since 05.12.2026 (mGBA keeps games it made a moment for) |
| GBA DS (optional dual-screen GBA) | [kyannon/gba-ds 5ddf748744a1bcdbff874d65918e950919d66413](https://github.com/kyannon/gba-ds/tree/5ddf748744a1bcdbff874d65918e950919d66413) (v1.9) with pinned [mgba-emu/mgba 143adf5aa2a60c6036810b0cd72445e13d74b0e6](https://github.com/mgba-emu/mgba/tree/143adf5aa2a60c6036810b0cd72445e13d74b0e6) | [LICENSE: GPL 3 only](https://github.com/kyannon/gba-ds/blob/5ddf748744a1bcdbff874d65918e950919d66413/LICENSE); [wiki/Licenses.md](https://github.com/kyannon/gba-ds/blob/5ddf748744a1bcdbff874d65918e950919d66413/wiki/Licenses.md); linked libmgba [MPL 2.0](https://github.com/mgba-emu/mgba/blob/143adf5aa2a60c6036810b0cd72445e13d74b0e6/LICENSE) (with bundled zlib and LZMA notices retained); [third_party/rzstd/LICENSE.txt: MIT](https://github.com/kyannon/gba-ds/blob/5ddf748744a1bcdbff874d65918e950919d66413/third_party/rzstd/LICENSE.txt) | `libgba_ds_libretro.so` (upstream `Makefile` `core` target against position-independent static `libmgba.a` and bundled `zlibstatic`); separate state namespace (`.cores/gba_ds`); optional choice for Game Boy Advance |
| YabaSanshiro (Saturn) | [libretro/yabause 39535a6abcad5abf9f71c8b2a7975f005ee12ed6](https://github.com/libretro/yabause/tree/39535a6abcad5abf9f71c8b2a7975f005ee12ed6) | `LICENSE` and `yabause/src/yabause.c`: GPL 2 or later; libchdr, libretro-common, LZMA, FLAC and zlib notices retained | `libyabasanshiro_libretro.so`; GLES3.1, AArch64 dynarec; same pinned core as ROCKNIX |
| SwanStation (optional PlayStation) | [libretro/swanstation 631f0fb31b809e0f889d7c551fe695788e39c1d3](https://github.com/libretro/swanstation/tree/631f0fb31b809e0f889d7c551fe695788e39c1d3) | [LICENSE: GPL 3 only](https://github.com/libretro/swanstation/blob/631f0fb31b809e0f889d7c551fe695788e39c1d3/LICENSE); [dep/openbios/LICENSE.txt: MIT](https://github.com/libretro/swanstation/blob/631f0fb31b809e0f889d7c551fe695788e39c1d3/dep/openbios/LICENSE.txt); libchdr, vixl, xbyak (BSD-3-Clause), xxhash (BSD-2-Clause), glad, stb, libretro-common (MIT) and vulkan-loader (Apache-2.0) notices retained | `libswanstation_libretro.so`; CMake ARM64, AArch64 JIT, GLES3/Vulkan renderer, built-in OpenBIOS fallback, separate state namespace (`.cores/swanstation`) |
| FAKE-08 (PICO-8) | [jtothebell/fake-08 814991a2571ad3970e386cef48f3b148aa1c27b9](https://github.com/jtothebell/fake-08/tree/814991a2571ad3970e386cef48f3b148aa1c27b9) | [LICENSE.MD: MIT, Zlib, ISC and WTFPL](https://github.com/jtothebell/fake-08/blob/814991a2571ad3970e386cef48f3b148aa1c27b9/LICENSE.MD); pinned `libs/z8lua`, lodepng and miniz notices retained | `libfake08_libretro.so`; no BIOS required |
| DOSBox Pure (DOS) | [schelling/dosbox-pure 34362414999c5cf55e1481d93c3332d460df539d](https://codeberg.org/schelling/dosbox-pure/src/commit/34362414999c5cf55e1481d93c3332d460df539d) | [LICENSE](https://codeberg.org/schelling/dosbox-pure/src/commit/34362414999c5cf55e1481d93c3332d460df539d/LICENSE) and `dosbox_pure_libretro.cpp`: GPL 2 or later | `libdosbox_pure_libretro.so`; 16 KB aligned dynarec page size, no BIOS required |
| Azahar (optional Nintendo 3DS) | [azahar-emu/azahar b354888d38e94d3d0df487ffa8be5759b1741ff4](https://github.com/azahar-emu/azahar/tree/b354888d38e94d3d0df487ffa8be5759b1741ff4) (2127.1) | [LICENSE.txt: GPL 3](https://github.com/azahar-emu/azahar/blob/b354888d38e94d3d0df487ffa8be5759b1741ff4/LICENSE.txt) and `src/citra_libretro/citra_libretro.cpp`: GPL 2 or later / GPL 3 or later; embedded dependency notices retained | Optional core-channel download (`libazahar_libretro.so`, not bundled in the base APK); Vulkan 1.1 with GLES 3.2 fallback; one-line `azahar-android-strerror.patch` selects GNU `strerror_r` on Android API 23+ with `_GNU_SOURCE` |
| Dolphin (optional GameCube / Wii) | [libretro/dolphin 66244e60306b33616efd2026ed7f4a8ca9704d46](https://github.com/libretro/dolphin/tree/66244e60306b33616efd2026ed7f4a8ca9704d46) | [COPYING](https://github.com/libretro/dolphin/blob/66244e60306b33616efd2026ed7f4a8ca9704d46/COPYING) and [LICENSES/GPL-2.0-or-later.txt](https://github.com/libretro/dolphin/blob/66244e60306b33616efd2026ed7f4a8ca9704d46/LICENSES/GPL-2.0-or-later.txt): GPL 2 or later; embedded dependency notices retained | Optional core-channel download (`libdolphin_libretro.so` plus pinned `Data/Sys` assets under `system/dolphin-emu/Sys/`, not bundled in the base APK); Vulkan negotiation v2 (`create_device2`) with GLES 3.2/3.0 fallback |
| PicoDrive (Sega 32X / Sega CD) | [libretro/picodrive 733c711a477a642fd2006d5a7a581b2790ec36b4](https://github.com/libretro/picodrive/tree/733c711a477a642fd2006d5a7a581b2790ec36b4) | [COPYING: non-commercial MAME-style](https://github.com/libretro/picodrive/blob/733c711a477a642fd2006d5a7a581b2790ec36b4/COPYING); pinned libchdr (BSD-3-Clause), emu2413 (MIT), dr_libs (MIT/unlicense), libpicofe and zlib notices retained | `libpicodrive_libretro.so`; `Makefile.libretro`, `ARCH=aarch64`, AArch64 SH2 dynarec (`use_sh2drc=1`), libchdr CHD support; Sega CD reads user-supplied `bios_CD_U.bin`, `bios_CD_E.bin` or `bios_CD_J.bin`; 4:3 default aspect on Android |

`scripts/android/build-cores.sh` builds from the immutable revision. `android/cores.lock.json` is the package list and build recipe. The Python builder records licence-file/inline-header evidence, static NDK runtime notices, the binary's SHA-256 manifest,
full upstream licence and an exact corresponding-source archive in `android/build/cores/` when `ANDROID_RELEASE_SOURCES=1` is selected. Normal test builds skip source tarballs. The APK contains the
manifest and licence. For a public release, distribute the exact source archives next to the APK; do not replace them with moving branch links. Internal test checkpoints keep the generated archives on the build machine.
Before anything is packed, `scripts/android/core_licences.py check` (called by `build-apk.sh` and `release-apk.sh`) asserts that every
core, the optional downloads too, has its licence texts, a full pinned commit, its source archive and its recorded patches, and that every
download package carries its `licences/` (with `PATCH--*`). The APK contains `licences/SOURCE-OFFER.txt` (the written offer, from
`android/SOURCE-OFFER.txt.in`), `licences/CORES.tsv` (what Settings → Help & tools → Licences shows) and `licences/patches/`. The release carries the
same offer, the source archives and the patches. `apk_audit.py` repeats the checks on the finished APK. No core binary or source checkout is committed. All builds run locally, without GitHub Actions.

The player is a **separate native library and private `:player` process**, in the same APK. It does not link the
launcher's winit/NativeActivity/softbuffer code. `scripts/third-party.sh --manifest-path android/player/Cargo.toml
--target aarch64-linux-android --check` audits this actual dependency graph, independently of the launcher.
All 92 linked Rust crates in the first split build have a GPL-2.0-or-later-compatible licence option. The missing
registry-package MIT notices are supplemented from exact upstream commits in `android/licences/`.

This addresses the known Apache-only frontend dependency boundary; it does not by itself audit a core's licence,
third-party code, BIOS, build configuration or distribution obligations. The requested extra cores still need
individual pinned-source review and Android build. The existing core audit's GPLv2-only/mixed files in Gambatte,
PPSSPP and Mupen64Plus-Next are recorded rather than relabelled "or later". Those cores must remain in the separate
GPL-compatible player process if enabled. mGBA is the first runtime-proven core; the other three have built successfully and their per-system smoke is recorded separately.
ClownMDEmu is the GPL-compatible Mega Drive cartridge choice; PicoDrive handles Sega 32X and Sega CD with user-supplied BIOS files and multi-file disc staging.
Only one core is loaded in a player process. GPLv2-only Gambatte does not link the launcher or another core.
Beetle PCE Fast and Beetle NGP are GPL-2.0-or-later. Handy combines Zlib, LGPL-2.1-or-later (Blip_Buffer) and GPL-2.0-or-later (Stereo_Buffer); the complete LGPL text is included in supplementary notices. The exact revisions and source-header evidence are pinned in `cores.lock.json`. These three cores are included in the test APK; each receives a quick emulator launch before being reported as runtime-tested.
The optional downloads for Azahar and Dolphin use immutable store packages with checksums, licences and corresponding-source references. The catalog is signed separately before publication.

The smoke game's ROM is fetched separately from the existing `assets/starter-pack.json` with its pinned hash
and licence. It is not shipped in the APK. The audio diagnostic ROM is generated from our own test program.

AAudio binding note: `ndk` 0.9's `AudioStream::write` uses the status-code decoder for its positive frame-count
return. The Android sink recovers the original signed result (`i32::from(AudioError)`) and accepts only a positive
count no larger than requested. Negative native error codes still trigger recovery. This avoids interpreting every
successful write as a disconnection. The source is the pinned `ndk` 0.9.0 crate's `src/audio.rs` (`write`,
`AudioError::from_result`); this is API adaptation, not a licence change or vendored crate patch.

## PPSSPP, melonDS DS and Mupen64Plus-Next

The lock also pins PPSSPP `fa50bb1976065c4f8b1b47af227d367fe9771555`, melonDS DS
`bc4e4b67d2d470d7c682810a1e892cafd6f9082b` and Mupen64Plus-Next
`f275caf4b2bfa1e6d1c51636746ea793f3d80320`. Since 0.5.x they are in the APK like the other cores (they were optional
downloads until 0.5.0-android.5). The APK has a 90 MB limit of our own.

The recorded patches remove xBRZ from PPSSPP and Mupen64Plus-Next's linked sources and advertised
filter choices. PPSSPP's old stored xBRZ setting has an original nearest-neighbour fallback.
PPSSPP uses GLES and the pinned FFmpeg submodule’s Android ARM64 static libraries; Discord is disabled.
FFmpeg’s sources, build scripts and licence texts are retained in corresponding-source and supplementary notices.
The APK includes the pinned PSP system files under `assets/system/PPSSPP/`. The packager checks each file
against the SHA-256 hash recorded with its path in `assets/cores.json`. Before PPSSPP starts, the player
copies missing files to its private system folder. The corresponding source also includes these files.
Commercial-game scene checks do not establish general compatibility.
Mupen uses GLES3, the AArch64 dynarec and HLE RSP. Its first smoke is a CPU-rendered Hello World
homebrew, not evidence for 3D game compatibility. melonDS DS uses the threaded software renderer
and ARM64 JIT; all CMake-fetched dependencies have full immutable revisions in the lock.

Build and runtime checks alone do not establish licence compliance for distribution. The Android ARM64 PPSSPP
patch also replaces Apache-2.0 `cpu_features` with an original NDK `getauxval`/HWCAP probe and removes
that static library from the linked target. SPIRV-Cross's compiled source headers explicitly offer
`Apache-2.0 OR MIT`; this build selects MIT and includes its `LICENSES/MIT.txt` notice. The glslang
parser/generator has its own permissive notices and is not blanket-labelled Apache-only.
The APK includes the dependency notices. A full licence and source review is required before publication.
`ANDROID_RELEASE_SOURCES=1 scripts/android/build-apk.sh` additionally packages corresponding sources,
including melonDS's fetched dependencies; build and licence evidence stays in the manifest.

The Sega cores remain experimental. Their selected libretro-only submodules are recorded in the lock,
with source revisions pinned by Gitlinks; unused standalone dependencies are not fetched. No BIOS or
ROMs are included. A public distribution still needs the complete release review and matching source
archives next to the APK. `build-cores.py` checks every new library's ARM64 ABI, static C++ runtime
and 16 KB LOAD alignment before writing the manifest.
