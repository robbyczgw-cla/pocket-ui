# Anbernic H700

Anbernic handhelds powered by the H700 chip: **RG35XX** (Plus, SP, H, Pro, 2024), **RG28XX**, **RG40XX** (H, V),
**RG34XX**, **RG34XX-SP**, **RG CubeXX** and **RG-SP**.

- **Edition:** **pocket-ui OS (ROCKNIX, stable)** (choose your model and hardware revision), or **BaseOS H700 Edition (New in 1.0)** as a fast-booting standalone edition covering 12 Anbernic H700 handhelds with 11 images (RG35XX 2024 and Plus share one).
- **Status:** Played on for the RG35XX Plus and SP on ROCKNIX stable; other H700 models share the same chip with tuned screen layouts. BaseOS H700 Edition is new in 1.0, tested on the RG35XX SP and RG40XX V so far (flash a spare microSD card).
- **Get it:** [Install page: ROCKNIX H700](https://pocketui.xyz/install.html#anbernic) · [BaseOS H700 Edition](https://pocketui.xyz/install.html#baseos-h700). Already on ROCKNIX? The
  [Ports installer](https://pocketui.xyz/install.html#way-1) adds pocket-ui to your existing card.

## Which image for my RG35XX / H700 handheld?

Anbernic H700 handhelds have two SD card options. Both give you the same pocket-ui shelf, real 3D boxes and built-in player. Flash a spare card for slot 1 (TF1) and back up your saves before inserting any games card into TF2.

| | pocket-ui OS (ROCKNIX, stable) | BaseOS H700 Edition (New in 1.0) |
|---|---|---|
| **Best for** | Everyday play and first-time setup | Players who want a fast-booting standalone image on a spare card |
| **Models covered** | Choose your model and hardware revision (25 images for 12 models, including newer DDR3, v2 and r6 panels such as `rg35xx-h-ddr3`, `rg35xx-h-r6` and `rg35xx-h-r6-ddr3`) | 12 Anbernic H700 handhelds with 11 images (RG35XX 2024 and Plus share one): RG35XX Plus, 2024, H, SP, Pro, RG28XX, RG34XX, RG34XX-SP, RG40XX H, V, RG CubeXX and RG-SP |
| **Boot & sleep** | Proven ROCKNIX base with lighter `s2idle` sleep and timed auto-off | About 5 seconds from power on to shelf (timed on our RG35XX SP), and Deep Sleep |
| **CPU & performance** | Standard ROCKNIX scaling and per-game performance profiles | Hybrid CPU Governor: keeps lighter games cool (one tester measured about 7% battery use per hour in a GBA game) and raises the CPU speed for demanding games (PlayStation, 3D systems, arcade, native ports, PICO-8 and whenever Rewind, Run-Ahead or Fast-Forward is active) |
| **Extras & cores** | Full ROCKNIX emulator set and PortMaster | 44 bundled cores, TF2 support, PortMaster installs (some ports still need more work), Splore with your own copy of PICO-8, Auto Panel Refresh-Rate Matching, Mali GL with CPU fallback, Wi-Fi OTA and offline SD updates (USB-C audio is still being tested; tested on RG35XX SP and RG40XX V so far) |
| **Status** | **Recommended stable choice** | **New in 1.0** (tested on RG35XX SP and RG40XX V so far) |

**Which should I pick?**
- Start with **pocket-ui OS (ROCKNIX, stable)** if you want the most tested daily driver right away.
- Pick **BaseOS H700 Edition (New in 1.0)** for faster boot and Deep Sleep. Flash a **spare microSD card** and keep a backup of your saves first. Reports from models beyond the RG35XX SP and RG40XX V are very welcome.
- **Easy to move later:** You can start on ROCKNIX stable and try BaseOS later, or go back. Back up your cards and save inside your games first, because save states stay on the old card. Follow the [1-click migration walkthrough](coming-from.md#1-click-migration-walkthrough): on BaseOS, put an old ROCKNIX system card in slot 2 (mounted read-only) and choose **Your games → Move from another card** (or **Settings → Games → Move from another card**), then **Settings → System → Advanced → Import existing library** for favourites and play history; or use the Web companion **Migration bundle** ZIP and copy games separately.

## Good to know

- **Your stock card stays safe:** Insert the pocket-ui card into the first slot (TF1). To go back to stock, power off
  and put your original card back in.
- **Garbled, shifted or black screen?** Some models offer a second image next to the main download for a newer display
  panel or DDR3 memory (including dedicated `rg35xx-h-ddr3`, `rg35xx-h-r6` and `rg35xx-h-r6-ddr3` cards).
- **Model specs:** Screen size, Wi-Fi, analog sticks, lid behavior and LEDs for every model are listed in
  [Anbernic H700 handhelds](other-handhelds.md#anbernic-h700-handhelds). All H700 models have 1 GB of RAM, no
  touchscreen and no fan, so fan controls are hidden (Performance in Settings and Speed & rumble in Options).
- **No Wi-Fi on the RG28XX and RG35XX 2024:** On **ROCKNIX stable** with a 16 GB or larger card, first boot creates a
  **GAMES** drive that opens on your computer like a USB stick ([The GAMES drive](games-drive.md)). On **BaseOS H700
  Edition**, put games in `Roms/<system>`, BIOS files in `Roms/bios` and offline update zips in
  `Roms/pocket-ui/updates/` (hold **MENU** while plugging in USB for USB Storage Mode). You can update with a single zip
  file on the card ([No Wi-Fi? Update from the card](updates.md#no-wi-fi-update-from-the-card)) and add box art from a
  computer ([Without Wi-Fi](extras.md#without-wi-fi)).
- **Second SD card slot:** Every H700 model has a second slot. Back up your card first. Insert a compatible card with a
  `roms` (or `Roms`) folder in TF2 to load its games ([Second card](copy-games.md#with-a-second-sd-card)). A regular TF2
  games card is writable so games can save progress there; an old ROCKNIX system card is mounted read-only on BaseOS
  for moving your library over.
- **What it plays:** Everything from NES through PlayStation, N64, Dreamcast, DS and PSP. On **ROCKNIX stable**, GBA
  runs on gpSP, N64 and Dreamcast default to RetroArch (Mupen64Plus-Next and Flycast 2021), while DS (DSperate) and PSP
  (PPSSPP) run in pocket-ui's own player. On **BaseOS H700 Edition**, N64, Dreamcast, DS (DSperate) and PSP (PPSSPP)
  run in pocket-ui's own player. PS2, GameCube, Wii and 3DS are not supported on H700
  ([Game Boy Advance on H700](systems.md#game-boy-advance-on-h700)).
- **Small screen?** Set Settings → Look → Text size → **Large** for bigger on-screen hints on 640×480 displays.
- **Sleep and auto-off:** On ROCKNIX stable, Anbernic H700 handhelds use a lighter sleep mode (`s2idle`) where available to help prevent black
  screens on wake. This can use more battery while asleep than deep sleep, so turn on **Switch off after sleeping** under
  Settings → System → [Sleep & power](quick-settings.md#sleep--power-settings) for longer breaks. Timed auto-off alarms
  fire reliably while asleep in this mode. BaseOS H700 Edition uses Deep Sleep.
- **RGB lights:** On the **RG40XX H**, **RG40XX V** and **RG CubeXX**, Settings → Controls → [LEDs](settings-sound.md#leds) controls the stick rings with **Off**, **Colour**, **Cover & console** ambient glow and **Desk charge light → Candlelight** (these models have no battery-colour ring mode, and the power light is left alone).

## Known limits

- The original RG35XX (2023, without "Plus" or "2024" on the back) is not supported.
- Skip ROCKNIX's built-in online updates and always update through pocket-ui ([Updates](updates.md)).
- On ROCKNIX stable, a few PortMaster games require symlinks, which the exFAT **GAMES** drive does not support.
- On ROCKNIX stable over HDMI the picture fills the TV at 1280 x 720, while sound stays on the handheld's speaker or headphones ([Playing on a TV](playing.md#playing-on-a-tv)).

## More

[What works, what is hidden](other-handhelds.md#what-works-what-is-hidden) ·
[A second card for your games](https://pocketui.xyz/install.html#second-card) ·
[Coming from another system](coming-from.md) · [Report a problem](troubleshooting.md#report-a-problem)
