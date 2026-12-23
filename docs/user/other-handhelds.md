# Other handhelds

The quick two-file setup in [Getting started](getting-started.md) targets the Retroid Pocket Mini V2. This page covers
additional handhelds: other Retroid models, Snapdragon 8 Gen 2 (SM8550) devices, the Anbernic H700 lineup (ROCKNIX
stable and BaseOS H700 Edition, New in 1.0), the R36S and R36XX (beta, same card), TrimUI Brick Pro, TrimUI Smart Pro S (pre-alpha)
and Retroid Pocket Classic.

## Other Retroid devices

**Retroid Pocket 5**, **Retroid Pocket Flip 2** (Snapdragon 865) and the original **Retroid Pocket Mini** are supported
as **experimental**. They share the Mini V2's ROCKNIX base, so almost everything works identically, though we haven't
tested them directly on hardware yet.

- **Installing:** don't flash the Mini V2 SD image onto them. Set up ROCKNIX for your exact model first, boot it once,
  then add pocket-ui with the ROCKNIX install package
  ([install guide](../INSTALL-DUAL-BOOT.md#install-on-a-rocknix-card-you-already-use)). The installer detects your model
  and notes its experimental status.
- **Beta cards for Pocket 5 and Flip 2:** ready-to-flash images are on the
  [install page](https://pocketui.xyz/install.html#rp5). Hold Volume Down + Power to check
  Retroid's boot menu: if it shows **Loader**, boot the card right there (nothing gets flashed). If it only shows
  **Android** and **UEFI**, install OpenABL once using the `openabl` folder from a ROCKNIX SM8250 card (20261101 or
  newer). It replaces `abl_a` and `abl_b`. Follow the backup steps in the install guide before flashing. Then boot with
  **Boot mode: Linux** and **Boot source: SD card**. Match the card to your screen: 12 GB models with the Visionox screen
  take the dedicated Visionox beta card, while all other models take the standard card (flashing the wrong one simply
  leaves the screen black). Full steps and the risk: [install guide](../INSTALL-DUAL-BOOT.md#installing-openabl-once).
- **What's different:** first start shows a one-time untested-device note (unless already hardware-tested in
  [DEVICES](../DEVICES.md)), and Settings → Help & tools → About tags it "(experimental)". On the wider Pocket 5 and
  Flip 2 displays, Shelf centres cleanly and Settings stretches across the screen in larger type; closing the Flip 2's
  lid puts it straight to sleep.
- **Hit a snag?** Use Settings → Help & tools → Report a problem to bundle logs for a bug report.

### Experimental SM8550 handhelds

The **Retroid Pocket 6** (including TOP-DPAD), **Retroid Pocket Nova**, **AYN Odin 2 Mini**, **AYN Odin 2** and **AYN
Odin 2 Portal** are experimental. Only the Odin 2 Mini has been played on real hardware so far (install, first start,
shelf, a GBA game, the pause menu, and screen off and wake started by a command; the buttons, touch, Bluetooth and sleep
are still untested); the other four haven't been tried on a real device yet. Install ROCKNIX's **SM8550 aarch64 image**
(20261001), boot it once, then add pocket-ui via the install package. Never use the Mini V2 image on these devices.

**Beta cards for Pocket 6 and Nova** are on the
[install page](https://pocketui.xyz/install.html#rp6). Try Retroid's **UEFI** entry (Volume Down +
Power) with **Secure Boot** off first; nothing gets flashed (it worked for one tester with another Linux card, not yet
with ours). If your unit drops back to the boot menu, install OpenABL once using the `openabl` folder from a ROCKNIX SM8550
card (20261101 or newer), as ROCKNIX's "Flashing OpenABL" section says
([Pocket 6](https://rocknix.org/devices/retroid/retroid-pocket-6/),
[Nova](https://rocknix.org/devices/retroid/retroid-pocket-nova/)). It replaces the bootloader. Follow the backup steps in
the install guide before flashing. Then boot with **Boot mode: Linux** and **Boot source: SD card**, and let us know how
it runs ([steps](../INSTALL-DUAL-BOOT.md#pocket-6-and-nova)).

Pocket 6 and the Odin 2 lineup run at 1920×1080; Nova runs at 1280×960. **Stock ROCKNIX disables deep sleep on SM8550
devices (checked 2026-10-27):** pressing Power or idling turns the screen off and pauses your game, and any button wakes
it. Settings → System → Sleep & power adds **Switch off after** (Off by default) to auto-save and shut down after longer
idle time on battery since screen-off still draws power. ROCKNIX manages the fan directly (pocket-ui's fan toggles don't
apply). Touch, stick LEDs, rumble, standby drain, 120 Hz pacing and Zink still need hardware feedback. Odin 2 Mini and
Portal default to Xbox menu layout (A bottom), while the original Odin 2 defaults to Nintendo (A right); your own choice
always wins. See [device notes](../DEVICES.md).

## Anbernic H700 handhelds

pocket-ui supports the full Anbernic H700 lineup through two SD card paths: the recommended **pocket-ui OS (ROCKNIX, stable)**
per-model images (including dedicated `rg35xx-h-ddr3`, `rg35xx-h-r6` and `rg35xx-h-r6-ddr3` cards) and the standalone
**BaseOS H700 Edition (New in 1.0)** with one image per model for 12 Anbernic H700 handhelds (RG35XX 2024 and Plus share one; about 5 seconds from power button to
shelf, Deep Sleep, HDMI, TF2 support, Hybrid CPU Governor keeping lighter games cool with one tester measuring about 7%
battery use per hour in a GBA game while giving demanding systems full speed, 44 bundled cores, PortMaster installs, Splore
with your own copy of PICO-8, Auto Panel Refresh-Rate Matching, and Wi-Fi OTA plus offline SD updates; USB-C audio is
still being tested and some ports need more work; tested on the RG35XX SP and RG40XX V so far; flash a spare microSD card). See
[Which image for my RG35XX / H700 handheld?](device-anbernic-h700.md#which-image-for-my-rg35xx--h700-handheld) for the
side-by-side comparison. The **RG35XX Plus** and **RG35XX SP** have been played on real hardware; the rest haven't been
played on real hardware yet. The **RG CubeXX** (square 720×720) gets a tailored square layout (performance measured on the
same-chip RG35XX Plus). Use Settings → Help & tools → Report a problem if anything acts up.

| Model | Screen | Wi-Fi | Sticks | Lid | Lights |
|---|---|---|---|---|---|
| RG28XX | 640×480 | none | no | no | |
| RG35XX 2024 | 640×480 | none | no | no | |
| RG35XX Plus | 640×480 | yes | no | no | |
| RG35XX H | 640×480 | yes | yes | no | |
| RG35XX Pro | 640×480 | yes | yes | no | |
| RG35XX SP | 640×480 | yes | no | yes | |
| RG40XX H | 640×480 | yes | yes | no | RGB |
| RG40XX V | 640×480 | yes | yes | no | RGB |
| RG34XX | 720×480 | yes | no (ROCKNIX lists none) | no | |
| RG34XX-SP | 720×480 | yes | yes | yes | |
| RG-SP | 720×480 | yes | no | yes | |
| RG CubeXX | 720×720 | yes | yes | no | RGB |

All H700 models have 1 GB RAM, no touchscreen and no fan. On the models with RGB rings, Settings → Controls →
[LEDs](settings-sound.md#leds) turns them off or sets their colour.

### Install

1. Pick your model on the [install page](https://pocketui.xyz/install.html#anbernic) and download its ready-made SD
   card image (`.img.xz`).
2. Flash it to a spare microSD card (8 GB or larger; 16 GB or larger for the RG28XX and RG35XX 2024, so the first
   start can make their GAMES drive) with balenaEtcher or Raspberry Pi Imager. No need to unzip it.
   Flashing wipes that card; keep your stock card safe. Windows says "You need to format the disk"? Choose **Cancel**.
3. Slide the card into the first slot (TF1) and power on. The first start sets up the card and restarts once on its
   own, then asks for your language, Wi-Fi and look.
4. Picture garbled, shifted or black? Some models have a second image beside the download on the install page, for a
   newer screen or DDR3 memory. Start with the main one.

To go back to stock, power off and swap your original card back in.

### Your own ROCKNIX card (advanced)

Only if you build the ROCKNIX card yourself or want pocket-ui beside ROCKNIX's own menu:

1. **Use a spare microSD card and leave your stock card untouched.** H700 handhelds boot entirely from slot 1, so you
   can always swap back to stock by swapping cards. Back up your ROM card before inserting it.
2. Flash ROCKNIX's **H700 image** (20261202; pocket-ui is tested with it, newer ROCKNIX releases aren't supported yet) from the
   [official ROCKNIX H700 install page](https://rocknix.org/configure/h700-installation/) using balenaEtcher or Raspberry
   Pi Imager. **Try the DDR4 image first;** if the screen stays black on boot, flash the **DDR3** image onto the same
   card instead. For the **RG-SP** and **2026 Metallic Blue RG34XX-SP** (1 GB RAM or less), start with **DDR3**.
3. Re-insert the card in your PC to mount the **ROCKNIX** drive, copy your model's `.dtb` from `device_trees` to the
   root of the drive, rename it **`dtb.img`** (all lowercase), and safely eject:

   | Model | Device tree file (in `device_trees`) |
   |---|---|
   | RG28XX | `sun50i-h700-anbernic-rg28xx.dtb` |
   | RG35XX 2024 | `sun50i-h700-anbernic-rg35xx-2024.dtb` (`...-2024-rev6-panel.dtb` if garbled) |
   | RG35XX Plus | `sun50i-h700-anbernic-rg35xx-plus.dtb` (`...-plus-rev6-panel.dtb`) |
   | RG35XX H | `sun50i-h700-anbernic-rg35xx-h.dtb` (`...-h-rev6-panel.dtb`) |
   | RG35XX Pro | `sun50i-h700-anbernic-rg35xx-pro.dtb` |
   | RG35XX SP | `sun50i-h700-anbernic-rg35xx-sp.dtb` (`...-sp-v2-panel.dtb`) |
   | RG40XX H | `sun50i-h700-anbernic-rg40xx-h.dtb` (`...-h-v2-panel.dtb`) |
   | RG40XX V | `sun50i-h700-anbernic-rg40xx-v.dtb` (`...-v-v2-panel.dtb`) |
   | RG34XX | `sun50i-h700-anbernic-rg34xx.dtb` |
   | RG34XX-SP | `sun50i-h700-anbernic-rg34xx-sp.dtb` (`...-sp-v2-panel.dtb` for 2026 Metallic Blue units) |
   | RG-SP | `sun50i-h700-anbernic-rg-sp.dtb` |
   | RG CubeXX | `sun50i-h700-anbernic-rgcubexx.dtb` |

   Garbled or striped screen? Hold Power 10 seconds, re-flash and try the bracketed newer-panel revision `.dtb`.
4. Boot ROCKNIX once. It expands storage, reboots and walks through its first-boot setup until ROCKNIX's menu opens.
5. Add pocket-ui (pick whichever fits your setup):
   - **Ports installer (offline-friendly):** copy `Install pocket-ui.sh` into `roms/ports`, open **Ports** in ROCKNIX's
     menu and launch **Install pocket-ui**.
   - **Two-file boot install (offline-friendly):** copy `mount-storage.sh` and `pocket-ui-seed.tar.gz` to the root of
     the **ROCKNIX** drive and boot; it installs automatically and opens pocket-ui.
   - **Over Wi-Fi / SSH:** use the ROCKNIX install package
     ([install guide](../INSTALL-DUAL-BOOT.md#install-on-a-rocknix-card-you-already-use)).

   All three check your model first and refuse unknown H700 boards cleanly without modifying ROCKNIX.

### What works, what is hidden

- **Games:** every console ROCKNIX's H700 image ships cores for runs in pocket-ui's own player with its pause menu,
  states and shortcuts, including **Nintendo DS on DSperate** and **PSP on PPSSPP**. **N64 and Dreamcast stay on ROCKNIX's
  emulators** (too heavy for pocket-core on H700), and PS2/GameCube/Wii/3DS aren't included on H700. See
  [Game Boy Advance on H700](systems.md#game-boy-advance-on-h700) for GBA core details.
- **Display:** scales pocket-ui's full layout cleanly to 640×480 / 720×480 / 720×720. Want bigger hints on 640×480? Turn
  on Settings → Look → Text size → **Large**.
- **Cleanly tailored:** fan rows are hidden, touch options stay hidden, and stickless models hide stick LEDs. On
  non-Wi-Fi models (RG28XX, RG35XX 2024), Wi-Fi and online features (Tailscale, Sync, Web companion, Remote access,
  RetroAchievements, Starter pack) explain offline mode clearly, and Box art explains copying covers from a PC
  ([Box art without Wi-Fi](extras.md#without-wi-fi)).
- **Time zone:** uses ROCKNIX's H700 system setting, still offered during first start.
- **Uninstalling:** swap back to your stock card, run `sh /storage/pocket-ui/uninstall.sh`, or launch *Uninstall
  pocket-ui* in Ports to return to ROCKNIX's menu. Skip ROCKNIX online updates until a pocket-ui release confirms
  compatibility.

## R36S (beta)

The R36S has its own pocket-ui card, a beta for genuine R36S handhelds; the R36XX uses the same card (other clones aren't covered yet). Already running dArkOS?
The [pocket-ui beta for dArkOS](https://pocketui.xyz/install.html#darkos) needs no extra card.

1. Flash the R36S image from the [install page](https://pocketui.xyz/install.html#r36s) to a spare microSD card (8 GB or larger)
   with balenaEtcher or Raspberry Pi Imager.
2. Power off and put the new card in **TF1**. Your original card (the one your R36S came with, or your dArkOS card) goes in **TF2**, so your games, BIOS
   files and box art stay where they are.
3. Power on and wait. The first start takes up to 10 minutes with a restart or two, so don't press anything.

No Wi-Fi is needed. Updates come as one zip on your games card ([updates](updates.md)). To go back to stock, power off and put
your original card in TF1.

**Black screen after 10 minutes?** Newer R36S screens need one extra file. With your original card in TF2, pocket-ui picks it
by itself at the first start. No original card? Find your board name (for example R36S V22), printed on the board itself, so
you may need to open the back. Then copy the matching file from the `r36s-panels` folder on the card's ROCKNIX drive into
`overlays`, renamed to `mipi-panel.dtbo`. Delete it to go back.

| Your R36S | File to try first |
|---|---|
| R35S V11, R36S V12 (older screen, if black) | `rg351v-v2` |
| R36S V12 (newer screen), HL-R36H V20 and V21, R36S V21 and V22, R36XX V21 | `r36s-panel4` |
| R36S V30 | `rg351mp-v2` |
| R36S Y02, RG36S Y07 | `r36s_clone` |

This is the closest file we found, not a promise. If the picture stays black or garbled, delete the copy and try the next
file in the README next to them. Another board, or a clone? Then no file is known to fit, and the safe way is your original
card in TF2.

**R36XX:** use the same R36S card. If the screen stays dark, copy `r36s-panel4` from the `r36s-panels` folder into
`overlays`, renamed to `mipi-panel.dtbo` (see the table above). pocket-ui beta for dArkOS runs on the R36XX too. If games
on your second card don't show up, send a report from Settings → Help & tools → Report a problem.

## TrimUI Brick Pro (experimental)

Runs the same TrimUI card package as the Brick and Smart Pro, adding dual sticks (L3/R3 clicks never trigger accidental
quick-save/load; use MENU or F1/F2), separate F1/F2 keys, default Direct-3D scanout and an active physical side **FN switch**.
Its 3.95" display uses standard font sizes. **Lights & buttons** offers **Lights** for the stick rings, shoulders, top bar and
F keys together (Off by default, Colour, **Cover & console** ambient glow, or Battery & charging), **Desk charge light →
Candlelight**, the **FN switch** override (including immediate LED blackout) and F1/F2 assignments.

The **TrimUI Smart Pro** (1280×720, both sticks) uses the same card and stays experimental, cleanly separated from the Brick
Pro hardware profile.

Try it on a spare card and back up saves first. Send feedback via Settings → Help & tools → Report a problem (or grab
`pocket-ui/logs` off the card if there's no picture).

## TrimUI Smart Pro S (pre-alpha)

Early experimental support for the **TrimUI Smart Pro S** (TG5050 / Allwinner A523) brings DRM/GBM scan-out with an automatic
framebuffer fallback, a PWM fan curve, Mali-G57 core defaults, audio and LED handling.

**Pre-alpha notice:** This is an early pre-alpha test build. Use it at your own risk, with no warranty, and always flash or
copy it onto a **spare microSD card** while keeping your saves backed up. Send logs and hardware notes through
**Settings → Help & tools → Report a problem** (or copy `pocket-ui/logs` from the card if there is no picture).

## Retroid Pocket Classic beta

Beta and untested on hardware. Covers the original Retroid Pocket Classic, Classic Rev Q and Classic 6 Rev Q (not for the
six-button Classic without Rev Q). Features a 1240×1080 touchscreen and no sticks (stick LEDs hidden; ROCKNIX manages the
fan). Sleep, audio, touch and inputs still need live testing.

Requires ROCKNIX 20261101's compatible OpenABL (v1.2) bootloader already installed on your Classic; never flash a
bootloader from this beta or follow Pocket 5 Loader steps. Use a spare microSD card only. Internal eMMC access is
disabled and no ABL payload is included, so Android stays safe on internal storage (pick Android in your bootloader to
return). Boot and safety checks haven't been tried on a real Classic yet.
