# pocket-ui frontend preview for PaperPlaneOS

This branch (`paperplane-preview`) is an early preview of `pocket-ui` running as a native frontend on PaperPlaneOS for Allwinner H700 handhelds, based on `v1.0.1`. It is not part of `main` yet.

## What is in this folder

`deploy/paperplane/frontend/` implements the PaperPlaneOS `format: 1` frontend overlay contract:

- `frontend.json`: manifest (`name: "pocket-ui"`, `build_prefix: "pu"`, `overlay: "overlay"`, `logo: "on"`, `wifi_sleep_hook: true`, `game_partition_dirs: ["Roms", "Saves", "pocket-ui"]`).
- `overlay/frontend/pocket-ui/start.sh`: foreground session launcher. Loads `panfrost`, bind-mounts the `GAMES` partition (`Roms`, `Saves/savestates`, `pocket-ui/storage`, `pocket-ui/app/cores`), starts `pocket-fb` and `pocket-ui`, watches HDMI hotplug, and runs `game-end` to flush saves before unmounting or powering off.
- `overlay/frontend/pocket-ui/app/hwroot/usr/bin/`: 12 POSIX shell adapters mapping pocket-ui's system calls to PaperPlaneOS helpers (`ppwifi`, `ppbt`, `pptime`, backlight, ALSA codec/volume, suspend, screenshots, and `game-end`).
- `overlay/frontend/pocket-ui/app/asoundrc` and `es_systems.cfg`: ALSA configuration and system definitions for the card.
- `overlay/storage/.pocket-ui`: mount point marker.

## How it runs on PaperPlaneOS

- **Display bridge (`pocket-fb`):** Started with `--gl --gl-window gbm --gl-trust`, providing a minimal Wayland and Sway-IPC server directly on DRM/KMS + GBM + Panfrost, with automatic framebuffer fallback if the GPU is unavailable.
- **3D cores (`pocket-core`):** N64, Dreamcast, and PSP cores render through GBM and Panfrost. By default, each frame is read back by the CPU, which is slow. Zero-copy output through `linux-dmabuf` (`src/brick_dmabuf.rs`, `src/brick_gbm.rs`, `src/brick_gles.rs`) is in the tree, but still opt-in while we finish testing. To try it with compatible 3D cores, add `--dmabuf` to the `gl=` line in `start.sh` and export `POCKET_CORE_BRICK_DMABUF=1` there.
- **Host integration (`src/paperplane.rs`, `src/card_host.rs`):** Activated via `POCKETUI_HOST=paperplane`. The root filesystem stays read-only: settings, logs, and the shader cache live under `GAMES/pocket-ui/`, and save states go in `GAMES/Saves/savestates/`.

## Building the ARM64 binaries

Target `aarch64-unknown-linux-gnu` with glibc `<= 2.41` (for example via `cargo zigbuild`):

```sh
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.38 \
  --features brick --bin pocket-ui --bin pocket-fb --bin pocket-core
```

Build the small C hardware helper (`brick-hw`) with an aarch64 C cross-compiler:

```sh
aarch64-linux-gnu-gcc -O2 -o brick-hw deploy/brick/brick-hw.c
```

## Staging the frontend overlay

Copy `deploy/paperplane/frontend/` to a staging directory and populate the runtime binaries and libraries before building an image with PaperPlaneOS:

1. Place `pocket-ui`, `pocket-fb`, `pocket-core`, `brick-hw`, and an arm64 `amixer` binary (Debian trixie package: `alsa-utils`) into `overlay/frontend/pocket-ui/app/bin/` (mode `0755`). `amixer` is required: PaperPlaneOS does not ship it, and `start.sh` exits if `volume restore` cannot find it.
2. Place `libffi.so.8`, `libwayland-client.so.0`, `libwayland-egl.so.1`, and `libxkbcommon.so.0` into `overlay/frontend/pocket-ui/app/lib/` (Debian trixie packages: `libffi8`, `libwayland-client0`, `libwayland-egl1`, `libxkbcommon0`). Do not bundle `libwayland-cursor.so.0`: our binaries do not use it, and PaperPlaneOS's image dependency check rejects it because it links `libwayland-client.so.0` outside the system library path.
3. Optional for RomM HTTPS on images built without system `curl`: place a static `curl` binary at `overlay/frontend/pocket-ui/app/bin/curl` and a CA bundle at `overlay/frontend/pocket-ui/app/etc/ssl/certs/ca-certificates.crt`.
4. Build the image with PaperPlaneOS's frontend flag, for example:
   ```sh
   python3 -I tools/build_image.py --device rg35xx-plus --frontend <staged-folder>
   ```
5. Place aarch64 libretro cores (`*_libretro.so`, such as `gambatte`, `gpsp`, `mgba`, `nestopia`, `snes9x`, `genesis_plus_gx`, `pcsx_rearmed`, `mupen64plus_next`, `flycast`, `ppsspp`) on the `GAMES` partition under `pocket-ui/app/cores/`. For PSP, PPSSPP also expects its system assets under `GAMES/Roms/bios/PPSSPP/`.
6. For fast iteration without reflashing, copy the entire staged `overlay/frontend/pocket-ui/app/` directory (including `lib/`, `hwroot/`, `asoundrc`, and `es_systems.cfg`) to `GAMES/pocket-ui/dev/app/`, replace the binaries in `dev/app/bin/`, and create an empty `GAMES/pocket-ui/dev/enable` file. Remove that file to switch back. Only enable this with trusted files, as the launcher runs binaries directly from the writable `GAMES` partition.

## Hardware measurements (RG35XX Plus, PaperPlaneOS 0.1.0)

All measurements below were captured on an Anbernic RG35XX Plus (Allwinner H700, Mali-G31, 1 GB RAM, 640x480) running PaperPlaneOS 0.1.0 (Linux 7.2, Mesa 26.2.4 Panfrost). 3D runs with zero-copy enabled used `--dmabuf` and `POCKET_CORE_BRICK_DMABUF=1`.

### Idle shelf footprint (two 10 s samples)

- **Available RAM:** 856 to 874 MB free out of 1011 MB (`pocket-ui` 76 to 85 MB RSS, `pocket-fb` 22 to 28 MB RSS).
- **CPU load:** 0.8 to 0.9% total across all four cores (`pocket-ui` 0.1 to 0.4%, `pocket-fb` 0.0%; CPU at 480 MHz, GPU at 420 MHz, 35 C).
- **File descriptors (`pocket-fb`):** 16 at idle, 24 during 3D play, 16 again after game exit.

### 3D performance: CPU readback vs opt-in `linux-dmabuf`

| System and game | Configuration | Measured display fps | Notes |
|---|---|---|---|
| N64: Super Mario 64 (640x480) | Default CPU readback (20 s) | 10.71 fps | ~80.6 ms/frame readback stall |
| N64: Super Mario 64 (640x480) | Opt-in `dmabuf` (45 s) | **55.84 fps** (60.00 steady) | 0 missed frames in steady state, p99 gap 16.84 ms, 98.2% of no-readback ceiling (56.86 fps) |
| N64: F-Zero X (race scene) | Opt-in `dmabuf`, 640x480 FB emu / 320x240 | **52.0 / 57.5 fps** | GPU scales automatically to 696 MHz under `simple_ondemand` |
| Dreamcast: Virtua Tennis 2 | Flycast, CPU readback vs `dmabuf` | 11.7 vs **38.1 fps** | Close to Flycast no-display ceiling (40.7 fps) |
| Dreamcast: Virtua Tennis 2 | Nodosumi, `dmabuf` (48 s) | **54.2 fps** | GPU stays mostly at 420 MHz, max 42.0 C |
| PSP: God of War (combat, 480x272, no frameskip) | PPSSPP 1.20.4, `dmabuf` | 11.0 fps | 46% main-thread CPU in Mesa index-buffer scan + 17% in CPU `glCopyImageSubData` |
| PSP: God of War (combat, 480x272, no frameskip) | PPSSPP 2.0.2, `dmabuf` | **29.5 fps** | Includes PPSSPP PR #22297 (`glDrawRangeElements`) and PR #23464 (`glCopyTexSubImage2D`); GPU holds 696 MHz |

Two Panfrost notes from the PSP profiling that may also help PaperPlaneOS itself:
- Missing `GAMES/Roms/bios/PPSSPP/` system files drop God of War from 29.5 to 19.5 fps on PPSSPP 2.0.2 (and from 11.0 to ~6.0 fps on 1.20.4).
- Mesa 26.2.4 falls back to CPU copies for `glCopyImageSubData` (`pan_resource.c`), whereas Mesa 26.3 copies on the GPU; updating either PPSSPP past PR #23464 or Mesa to 26.3 removes that stall.

### Shaders and Night Light (SNES and N64 with `dmabuf`)

Measured on Super Mario World (SNES) and Super Mario 64 (N64 steady state) with `pocket-fb` on Panfrost:

| Display look | SNES fps (p99) | N64 Mario 64 fps (p99) |
|---|---|---|
| Clean | 59.9 (16.7 ms) | 59.6 (16.8 ms) |
| Bloom | 59.6 (16.7 ms) | 59.6 (16.9 ms) |
| CRT Phosphor | 59.6 (16.7 ms) | 59.6 (16.8 ms) |
| Old TV | 59.5 (16.7 ms) | 59.5 (16.9 ms) |
| CRT frame | 59.8 (17.1 ms) | 59.5 (16.8 ms) |
| CRT frame + Night Light | 59.9 (16.9 ms) | 59.6 (16.8 ms) |

### Cold boot breakdown (kernel uptime, 46-game card)

| Kernel uptime | Milestone |
|---|---|
| 0.55 s | `start.sh` entered (`T3`) |
| 0.68 s | `panfrost` module loaded |
| 1.06 s | `pocket-fb` starts GL initialization |
| 1.44 s | `pocket-ui` starts (`logs`, crash check, and UI sounds finish by 1.84 s) |
| 2.33 s | `pocket-fb` GL ready; `pocket-ui` event loop opens 12 ms later |
| 3.11 s | First shelf frame submitted (`BootFade` fades up over 300 ms) |

Right now `pocket-ui` blocks on `EventLoop::build` until `pocket-fb` finishes GL initialization. Answering Wayland and IPC before GL init completes, together with trimming shell forks in `start.sh`, is the main cold-boot optimization planned next (estimated target 2.3 to 2.6 s kernel uptime).

## Current status

- **Tested on RG35XX Plus:** Panfrost KMS/GBM shelf and pause menu, 2D and 3D libretro cores (with opt-in `dmabuf` for 3D), shaders and Night Light, speaker audio, backlight control, sleep and wake, Wi-Fi via `ppwifi`, screenshots (`HOME + A`), and clean save flushing on power off.
- **Wired up, hardware tests still open:** HDMI video and audio switching, headphone jack detection, Bluetooth via `ppbt`, and the rest of the H700 lineup.
- **Hidden in this preview:** Controls for SSH, Tailscale, Syncthing, and system updates (`src/paperplane.rs`).
