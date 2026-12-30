# Devices: which handhelds pocket-ui runs on

## Which handhelds pocket-ui runs on

pocket-ui runs on ROCKNIX, on the three ROCKNIX images it ships for: **SM8250**, **SM8550** and **H700**, plus an experimental **SM4450** image for the Retroid Pocket Classic (Classic, Classic Rev Q and Classic 6 Rev Q; not offered yet). Each device
below has a ROCKNIX device tree on that image (its path is given under the table) and a pocket-ui profile that knows its
screen, sticks, fan, Wi-Fi and lid. The installers accept exactly these devices. 🎮 means the project has played on it;
✅ means the same chip, the same ROCKNIX image and a pocket-ui profile. ⏸ means parked: a profile from a
prototype, not offered and not supported (the RG DS Plus on the RK3566 image); "beta" means a profile and a card offered for testing (the R36S on the RK3326 image, and the BatleXP G350, EE clones, Powkiddy RGB20S and RGB10X on its image b, untested; the RK3566 one-screen handhelds share one generic card, the Powkiddy X55 has its own, offered as experimental). The Anbernic RG Vita Pro on the RK3576 image has a pre-alpha test build, not tried on real hardware yet, not offered yet. 🧪 means experimental on the same card as a played-on
sibling: a profile from public sources on a chip the project plays on, the device itself never held (the TrimUI Smart Pro). Reports are welcome (Settings › Help & tools ›
Report a problem). How far each feature is proven: [STATUS.md](STATUS.md).

The "Plays" line of each chip comes from what pocket-ui starts there (`hostsys`, `standalone.rs`, `hakux.rs`) and from the
runs in [STATUS.md](STATUS.md) and [BIG-EMULATORS.md](BIG-EMULATORS.md), in order of the consoles' years.

Add games shows one sentence under a system's Files and BIOS lines where the chip runs it, but not every game smoothly
(`src/system_notes.rs`, the sources are named there): Snapdragon 865: PS2, GameCube, Wii, 3DS, Xbox. Snapdragon 8 Gen 2:
PS2, GameCube, Xbox, PS3, Wii U, PS Vita. H700 and RK3326 (R36S): Nintendo 64, PSP, Dreamcast, Nintendo DS, Saturn. RK3568 (RG DS Plus) and RK3566: Nintendo 64, PSP, Dreamcast, Saturn. Unisoc T618 (RG Rotate, from public lists until measured): Saturn, PS2, GameCube, Wii. RK3576 (RG Vita Pro, until measured): PS2, GameCube, Wii, 3DS. Unknown handhelds
show none. It changes nothing about which emulator plays a system.

### Snapdragon 865: ROCKNIX SM8250 image

**Plays, by console release:** NES, Master System, PC Engine, Mega Drive, Game Boy, SNES, Saturn, PlayStation, Nintendo 64, Game Boy Color, Dreamcast, PlayStation 2, Game Boy Advance, GameCube, Xbox, Nintendo DS, PSP, Wii, 3DS. Has a fan.

| | Device | Screen | Sticks | Notes |
|---|---|---|---|---|
| 🎮 | **Retroid Pocket Mini V2** | 1240 × 1080 | 2 | The main device; everything is measured here |
| ✅ | Retroid Pocket Mini | 1280 × 960 | 2 | Layouts adjusted for the 4:3 panel |
| ✅ | Retroid Pocket 5 | 1920 × 1080 | 2 | Pages sit in a centred column on the wide screen |
| ✅ | Retroid Pocket Flip 2 | 1920 × 1080 | 2 | Closing the lid is the power button's short press |

ROCKNIX: `projects/ROCKNIX/devices/SM8250/linux/dts/qcom/sm8250-retroidpocket-{rpminiv2,rpmini,rp5,rp5-visionox,flip2,flip2-visionox}.dts`.

### Snapdragon 8 Gen 2: ROCKNIX SM8550 image

**Plays, by console release:** NES, Master System, PC Engine, Mega Drive, Game Boy, SNES, Saturn, PlayStation, Nintendo 64, Game Boy Color, Dreamcast, PlayStation 2, Game Boy Advance, GameCube, Xbox, Nintendo DS, PSP, PS3, Wii, 3DS, PS Vita, Wii U. PS3, PS Vita and Wii U are selected games and guests of the pause menu (Continue and Quit; no save slots, the games save themselves). ROCKNIX runs the fan on these devices, and pocket-ui follows it.

| | Device | Screen | Sticks | Notes |
|---|---|---|---|---|
| 🎮 | **AYN Odin 2 Mini** | 1920 × 1080 | 2 | Xbox measured here |
| ✅ | AYN Odin 2 | 1920 × 1080 | 2 | Menus start with Nintendo buttons (A right) |
| ✅ | AYN Odin 2 Portal | 1920 × 1080 | 2 | Menus start with Xbox buttons (A bottom) |
| ✅ | Retroid Pocket 6 (also the TOP-DPAD version) | 1920 × 1080 | 2 | |
| ✅ | Retroid Pocket Nova | 1280 × 960 | 2 | 4:3 panel |

ROCKNIX: `projects/ROCKNIX/devices/SM8550/linux/dts/qcom/qcs8550-{ayn-odin2mini,ayn-odin2,ayn-odin2portal,retroidpocket-rp6,retroidpocket-rp6-top-dpad,retroidpocket-rpnova}.dts`.

### Allwinner H700: ROCKNIX H700 image

**Plays, by console release:** NES, Master System, PC Engine, Mega Drive, Game Boy, SNES, PlayStation, Nintendo 64, Game Boy Color, Dreamcast, Game Boy Advance, Nintendo DS, PSP. Nintendo 64 and Dreamcast start with ROCKNIX's own emulators here; PSP starts with pocket-ui's own player (PPSSPP in pocket-core, since 0.8.1) and Nintendo DS with DSperate in pocket-core. The RG35XX Plus plays Game Boy to PlayStation games smoothly. Four small cores, 1 GB of memory, no fan, Nintendo button labels.

| | Device | Screen | Sticks | Wi-Fi |
|---|---|---|---|---|
| 🎮 | **Anbernic RG35XX Plus** | 640 × 480 | no | yes |
| ✅ | Anbernic RG35XX H | 640 × 480 | 2 | yes |
| ✅ | Anbernic RG35XX Pro | 640 × 480 | 2 | yes |
| ✅ | Anbernic RG35XX 2024 | 640 × 480 | no | no |
| 🎮 | **Anbernic RG35XX SP (clamshell)** | 640 × 480 | no | yes |
| ✅ | Anbernic RG28XX | 640 × 480 (portrait panel, turned) | no | no |
| ✅ | Anbernic RG40XX H and V | 640 × 480 | 2 | yes |
| ✅ | Anbernic RG34XX | 720 × 480 | no | yes |
| ✅ | Anbernic RG34XX-SP (clamshell) | 720 × 480 | 2 | yes |
| ✅ | Anbernic RG-SP (clamshell) | 720 × 480 | no | yes |

ROCKNIX: `projects/ROCKNIX/devices/H700/linux/dts/allwinner/sun50i-h700-anbernic-*.dts`. The RG CubeXX is on the same image
(square 720 × 720, laid out on 1440 × 1440 and halved like the others). Devices on these images that are
not listed here have no pocket-ui profile, and the installers refuse them.

### TrimUI Brick: its own card, not ROCKNIX

The Brick (TrimUI tg5040) keeps its own system: pocket-ui comes as its own card, unzipped onto a FAT32 microSD card, nothing
flashed ([TRIMUI-BRICK.md](TRIMUI-BRICK.md)). The same card starts the Smart Pro and the Brick Pro. It has no sticks, no fan and no touch, and the Brick builds' Settings leave out what it
has no page for.

| | Device | Screen | Sticks | Notes |
|---|---|---|---|---|
| 🎮 | **TrimUI Brick** | 1024 × 768 | no | Played on a real Brick, 2026-11-06 |
| 🧪 | TrimUI Smart Pro | 1280 × 720 | 2 | The Brick's card and chip (A133P); experimental, feedback welcome ([TRIMUI-SMART-PRO.md](TRIMUI-SMART-PRO.md)) |
| 🧪 | TrimUI Brick Pro | 1024 × 768 | 2 | The Brick's card and chip (A133P); experimental, feedback welcome ([TRIMUI-BRICK-PRO.md](TRIMUI-BRICK-PRO.md)) |
| 🧪 | TrimUI Smart Pro S | 1280 × 720 | 2 | Same TrimUI card on Allwinner A523 with Mali-G57 and an active fan; experimental bring-up profile |

### Rockchip RK3568: ROCKNIX RK3566 image (parked)

Parked since 2026-11-05: no image and no release offers it, and it is not a supported device. The profile and the
two-screen code stay in the source for later.

**Plays, by console release:** NES, Master System, PC Engine, Mega Drive, Game Boy, SNES, PlayStation, Nintendo 64, Game Boy Color, Dreamcast, Game Boy Advance, Nintendo DS, PSP. Nintendo 64 and Dreamcast start with ROCKNIX's own emulators here; PSP with PPSSPP in pocket-ui's own player (since 0.8.1). A DS game starts in ROCKNIX's DraStic and plays on both screens, as from ROCKNIX's own menu: DraStic's window lies over both panels and pocket-ui leaves it so instead of making it fullscreen on the upper one (`hostsys::spans_both_screens`; RetroArch's DS cores likewise). The upper screen keeps the shelf; the lower one shows the console deck, the game's console with its cartridge in front of it, and plays the start there ([DUAL-SCREEN.md](DUAL-SCREEN.md)). Four Cortex-A55, 1 GB of memory, no fan, Nintendo button labels. Not played on yet.

| | Device | Screen | Sticks | Wi-Fi |
|---|---|---|---|---|
| ⏸ | Anbernic RG DS Plus (clamshell, two screens) | 2 × 1024 × 768, touch on the lower one | 1 | yes |

ROCKNIX: `projects/ROCKNIX/devices/RK3566/linux/dts/rockchip/rk3568-anbernic-rg-ds-plus.dts` (the "Specific" RK3566 build).
The first RG DS and the other handhelds of that image not listed below have no pocket-ui profile, and the installers refuse them.

### Rockchip RK3566: ROCKNIX RK3566 image, one screen (experimental generic card)

Profiles since 2026-11-15 (`Model::Rk3566`, one row per model in `device::RK3566_BOARDS`, like the H700's). The generic card is
built from ROCKNIX's **Generic** RK3566 image (`scripts/make-image-family.sh --family RK3566 --models rk3566`): its U-Boot
tells these handhelds apart by an ADC value and picks the tree itself. The Powkiddy X55 is the one handheld that U-Boot does
not detect: it gets its own card (`--models x55`), ROCKNIX's Specific image with its extlinux.conf unchanged, since that file
already names the X55's tree (`RK3566_DEFAULT_FDT`). Not started on any of them yet.

**Plays:** as the RG DS Plus above (four Cortex-A55; Nintendo 64 and Dreamcast start with ROCKNIX's own emulators,
`Model::small_chip`; DS and PSP with pocket-ui's own player). No fan, Nintendo button labels, plain letters.

| | Device | Screen | Sticks | Wi-Fi | HOME |
|---|---|---|---|---|---|
| beta | Anbernic RG353M, RG353P, RG353V | 640 × 480 | 2 | yes | F key |
| beta | Anbernic RG353VS, RG353PS | 640 × 480 | 2 | yes | F key |
| beta | Anbernic RG503 | 960 × 544 (canvas 1694 × 960, reduced) | 2 | yes | F key |
| beta | Powkiddy RGB30, RGB20SX | 720 × 720 (laid out on 1440 × 1440, halved) | 2 | yes | right stick click |
| beta | Powkiddy RK2023 | 640 × 480 | 2 | optional chip | right stick click |
| beta | Anbernic RG ARC-D, RG ARC-S | 640 × 480 (480 × 640 panel turned) | 0 | yes | F key |
| beta | Powkiddy RGB10 Max 3 | 1280 × 720 (720 × 1280 panel turned; native, as the Smart Pro) | 2 | yes | right stick click |
| beta | Powkiddy RGB20 Pro | 1024 × 768 (native, as the Brick) | 2 | yes | right stick click |
| beta | Powkiddy X55 (its own card) | 1280 × 720 (720 × 1280 panel turned; native) | 2 | yes | right stick click |
| beta | MiniLoong Pocket 1 (on AURKNIX, below) | 960 × 720 (720 × 960 panel turned by sway; laid out on 1280 × 960, reduced by 3:4) | 1 | yes | F key |

ROCKNIX: the mainline trees `rk3566-anbernic-rg353*.dts`, `rk3566-anbernic-rg503.dts`, `rk3566-anbernic-rg-arc-d.dts`,
`-rg-arc-s.dts`, `rk3566-powkiddy-rgb30.dts`, `-rgb20sx.dts`, `-rgb10max3.dts`, `-rk2023.dts`, `-x55.dts` and ROCKNIX's own
`rk3566-powkiddy-rgb20-pro.dts` (`devices/RK3566/patches/linux/0018-...`; 20261101's `device_trees/`, md5 in
`RK3566_GENERIC_TREES`). The RG353M has no tree of its own: U-Boot boots the RG353P's and only changes `model` to
"Anbernic RG353M", so `device_model::rk3566_board` looks at `model` first. ROCKNIX's quirk boots a second RGB30 revision
(another Wi-Fi chip) on the RGB20SX's tree, hence that row. Two trees say another `model` than the name people use:
"Powkiddy RGB10MAX3" and "Powkiddy x55" (`device_model::RK3566_TREE_MODELS`; the installers' lists hold those strings).
Screen sizes of the newer rows come from the panel drivers' modes and the trees' `rotation` (ARC: st7701 480 × 640, 90°;
RGB10 Max 3: st7703 720 × 1280, 270°; X55: hx8394 720 × 1280, 270°; RGB20 Pro: ROCKNIX's `generic-dsi` 1024 × 768, none).
Second card slot: every row but the RK2023 (`device_model::rk3566_second_card_slot`).

**Buttons.** On 20261101 the pad is three kernel devices (`gpio-keys-control`, `adc-joystick`, `adc-keys-home`) that
ROCKNIX's InputPlumber joins into one virtual DualSense plus a keyboard (`/usr/share/inputplumber/devices/01-anbernic-gen1.yaml`,
`01-powkiddy.yaml`, `01-rgb20sx.yaml`, `01-rg-arc.yaml`, `01-powkiddy_x55.yaml`; X/Y are put right there). Its maps send **Guide with every SELECT** ("Guide Button
(Select)"): `pad_linux_decode`'s echo filter drops a BTN_MODE that comes within 60 ms of a SELECT press, so SELECT reaches
the game and is not HOME held. HOME is the F key (InputPlumber's keyboard F1, or BTN_BACK without InputPlumber) on the
Anbernics (the RG ARC's is `adc-keys-home` too); the RGB30, RGB20SX, RGB20 Pro, RGB10 Max 3, RK2023 and X55 have no menu key in
their trees, so there the right stick's click is HOME, as in the dArkOS port
(`device_model::rk3566_home`, `pad::linux::rk3566_home_key`). Battery: ROCKNIX renames the rk817's supply to `battery`
(`devices/RK3566/patches/linux/0002-...`), the path pocket-ui reads.

**MiniLoong Pocket 1 on AURKNIX** (since 2026-11-30, install package only, no card of ours). ROCKNIX has no tree for it;
AURKNIX, a ROCKNIX fork (`AveyondFly/distribution_rocknix`, branched from ROCKNIX in March 2026), has one and ships it on its RK3566
Specific image (release 20261125; read from that image, nothing run on a device). Its `/etc/os-release` says `OS_NAME="ROCKNIX"`,
`HW_DEVICE="RK3566"` and its own date, so `install.sh` takes it as a newer ROCKNIX and its compatibility check
(`--check-os-update`) decides as everywhere; the two-file card hook only checks the tree's model against its list. The tree `rk3566-miniloong.dts` says `model = "MINILOONG Pocket1"` and keeps the Powkiddy X55's `compatible`, so
the row is found by `model` first (`device_model::RK3566_TREE_MODELS`; the installers' lists hold that string); any other tree
with the X55's `compatible` is the Powkiddy X55's row. The panel is 720 × 960 with `rotation = <270>`: the kernel sets fbcon's rotation and AURKNIX's `111-sway-init` gives
the output `transform 270`, so pocket-ui sees 960 × 720 as on the dArkOS port. Its differences from ROCKNIX 20261101 that
pocket-ui notices:
- **Pad:** `rocknix-joypad` ("retrogame_joypad", 484b:1101), no InputPlumber. F is its own BTN_MODE (HOME), one stick (L3, no
  R3). The Guide-echo filter above is only for InputPlumber's DualSense (`pad_linux_decode::guide_echo_for`: USB, 054c:0ce6), so
  F right after SELECT stays HOME here.
- **Wi-Fi:** ConnMan, no NetworkManager (`connmanctl`, no `nmcli`; `wifi::connman_only`). pocket-ui's Wi-Fi page can't scan or
  join there: as on the dArkOS port it shows whether the system is connected and says to set Wi-Fi up in EmulationStation's
  network settings (`setup::SYSTEM_WIFI`, `wifi::system_wifi`). The radio row's switch still goes through `wifictl`.
- **Games:** AURKNIX's first start ends STORAGE at 10 GiB and makes the rest an exFAT `GAMES` partition (`/flash/resize_storage_10G`),
  which its automount binds as `/storage/roms`.
- **Boot:** AURKNIX's U-Boot has its `005-rk817-not-save-power-en` patch, without which the stock LoongOS on the eMMC restarts by
  itself after every shutdown (AURKNIX issue #6); ROCKNIX 20261101's U-Boot lacks it, one more reason for AURKNIX here.

**eMMC.** The RG353M, P and V and the RG ARC-D have Android on a 32 GB eMMC whose loader runs before the card: a ROCKNIX
card starts there only after Android is wiped (ROCKNIX's RG353 and RG ARC pages). The X55 has an eMMC that ROCKNIX can be
installed to; with a system there it may start that instead of the card. The card never writes to the eMMC. The MiniLoong Pocket 1 keeps its
LoongOS on an 8 GB eMMC and starts the card in TF1 next to it (AURKNIX's way, no wiping); pocket-ui's install writes nothing
there either (AURKNIX also has a tool that copies its card to the eMMC: not part of this way). The others have none.

**Not checked on a device:** the buttons (above, read from ROCKNIX's files), sleep, sound, the RG503's speed with the
reduced canvas, the RK2023 without Wi-Fi chip, the 1280 × 720 and 1024 × 768 rows' speed painted natively on four
Cortex-A55, the RG ARC's six face buttons (InputPlumber swaps A/B and sends C and Z as stick clicks, `anbernic_arc.yaml`;
pocket-ui reading the bare `gpio-keys` would see BTN_C and BTN_Z, which it has no button for), the RG ARC-D's touch screen
(no profile field; unused); the early start picture on the turned 720 × 1280 panels; on the MiniLoong Pocket 1 everything (the turn, F, the stick, sound, shutdown).

### Rockchip RK3326: ROCKNIX RK3326 images, the R36S and the image b handhelds (beta cards)

Profile since 2026-11-15 (`Model::Rk3326`, one row per model in `device::RK3326_BOARDS`). The R36S's beta card is built from
ROCKNIX's RK3326 image **a** (the one for the genuine R36S) with the R36S's own tree set in `extlinux/extlinux.conf`: ROCKNIX's
U-Boot script picks a tree by an ADC value and has no R36S branch, so without that line an R36S would very likely start on the
R33S tree (no sticks). Since 2026-12-05 four more cards take image **b**'s U-Boot and boot script (the image ROCKNIX makes for
them) with the model's tree set the same way (docs/SD-IMAGE-RK3326.md, "Image b cards"). Nobody has started those yet: their
first start says pocket-ui hasn't been tested on them (`Model::beta` is the R36S's alone).

| | Device | Screen | Sticks | Wi-Fi | HOME |
|---|---|---|---|---|---|
| beta | R36S (ROCKNIX tree `rk3326-gameconsole-r36s.dtb`, model "Game Console R36S") | 640 × 480 | 2 | none promised | FN key |
| beta, untested | BatleXP G350 (`rk3326-batlexp-g350.dtb`, "BatleXP G350") | 640 × 480 | 2 | none promised | F key |
| beta, untested | EE clones such as the K36 (`rk3326-gameconsole-eeclone.dtb`, "Generic EE clone") | from the stock tree; 640 × 480 counted, 720 × 720 laid out by sway's size | 2 | none promised | FN key |
| beta, untested | Powkiddy RGB20S (`rk3326-powkiddy-rgb20s.dtb`, "Powkiddy RGB20S") | 640 × 480 | 2 | none promised | FN key |
| beta, untested | Powkiddy RGB10X (`rk3326-powkiddy-rgb10x.dtb`, "Powkiddy RGB10X") | 640 × 480 | 1 | none promised | "-" key |

Not covered: the Anbernic RG351V and RG351M, whose ROCKNIX 20261101 trees have no pad node (only the volume keys); the RG351M's
480 × 320 screen also has no layout check yet.

**Plays:** four Cortex-A35 (slower per clock than the H700's A53, not measured), 1 GB, no fan, no touch, Nintendo button
labels. It gets the H700's rules for slow chips (`Model::h700_class`): games keep the full clock in Auto and Battery, GBA
plays on the bundled gpSP, the native audio keeps the H700's longer ring and quantum, and the same systems get "not every
game runs smoothly" (`system_notes`).

**Buttons** (ROCKNIX's `rk3326-gameconsole-r36s.dts`, pad `r36s_Gamepad`, no InputPlumber on this image): the usual codes,
X and Y where they belong, L2/R2 as keys, both sticks, FN is BTN_MODE and so HOME without a rule of its own. The image b trees
use the same pad driver (`rocknix-singleadc-joypad`) and codes; on the RGB10X BTN_MODE is the "-" key and "+" is R3. Power is the
rk817's key, volume `gpio-keys-vol`; battery the rk817's supply renamed `battery` (ROCKNIX's RK3326 patch).

**Wi-Fi.** For USB adapters, see [USB Wi-Fi on ROCKNIX](#usb-wi-fi-on-rocknix). Without an adapter, the R36S
can still take an update file and games from the second card (TF2). Copy box art from a computer into a `covers` folder beside
the games. Pages that need a network explain what is available offline.

**Panels.** R36S units since 2024 have other panels that need `overlays/mipi-panel.dtbo` on the card's first partition; the
screen size stays 640 × 480, so the profile is the same (docs/SD-IMAGE-RK3326.md). On EE clones ROCKNIX itself writes that
file from the stock card's tree at the first start (with the pad and sound set-up) and starts again once.

**Not checked on a device:** everything above (read from ROCKNIX's files), sleep, sound (ROCKNIX swaps the speaker and
headphone paths on this board), speed; on the image b handhelds anything at all, also whether their clock keeps time
(counted as not, like the R36S's: the same RK817 PMIC, `clock_check::persistent_clock`).

### Rockchip RK3576: ROCKNIX RK3576 image, the RG Vita Pro (pre-alpha test build, at your own risk)

Profile `Model::RgVitaPro` (`POCKETUI_DEVICE=rg-vita-pro`). ROCKNIX's RK3576 image has one handheld, and the card is that image
with pocket-ui added, its U-Boot and `extlinux/extlinux.conf` unchanged (docs/SD-IMAGE-RK3576.md). Android stays on the eMMC.
The pre-alpha test build hasn't been tried on real hardware yet: its first start says pocket-ui hasn't been tested there. Use it at
your own risk; it comes with no warranty.

| | Device | Screen | Sticks | Wi-Fi | HOME |
|---|---|---|---|---|---|
| pre-alpha test build | Anbernic RG Vita Pro (ROCKNIX tree `rk3576-anbernic-rg-vita-pro.dtb`, model "Anbernic RG Vita Pro") | 1920 × 1080 on 5.46" (1080 × 1920 portrait panel, turned by sway) | 2, with lights | yes (PCIe) | HOME key |

**Plays:** four Cortex-A72 and four Cortex-A53, Mali-G52 MC3 on Panfrost (ROCKNIX's RK3576 options are the RK3566's GPU stack:
libmali and Panfrost, GLES first, sway), 4 GB. Not a small chip: N64 and Dreamcast stay with pocket-core's cores. Not measured,
so no Resolution rows (`render_scale`), and "not every game runs smoothly" on PS2, GameCube, Wii and 3DS (`system_notes`).
No fan node in the tree: no fan page, and the warm notice at the RK3566's 78 °C (`warm_notice`). Touch, two card slots (`sdmmc`
and `sdio`, both TF with card detect), Nintendo button labels.

**Buttons** (ROCKNIX's InputPlumber map `rg_vita_pro_map`): the face buttons and D-pad are `gpio-keys`, the sticks an SPI
microcontroller (`anbernic,spi-mcu-joypad`). HOME is `adc-keys-home` (BTN_Z, InputPlumber's F1), made HOME as on the RK3566
F key (`pad::linux::home_for`); the tree's BTN_MODE key is HOME too. Its PLAY key (`adc-keys-play`) does nothing in pocket-ui.

**Stick lights:** two RGB rings driven by the same microcontroller (`/sys/class/leds/*::joystick-left`, `-right`). ROCKNIX's
`ledcontrol` and `analog_sticks_ledcontrol` for this board take the same arguments as on the Retroid Pocket Mini V2, so
Settings › LEDs works through them (`leds`). Its `ledcontrol` has no battery colours (the status LED shows charging by itself),
so the page offers Off and a colour there.

**Not checked on a device:** everything above (read from ROCKNIX's files), the boot order next to Android, sleep, sound, Wi-Fi,
the lights, speed, whether the clock keeps time.

### Unisoc T820: pocket-ui OS for RG556 (pre-alpha, at your own risk)

Profile since 2026-11-26 (`Model::Rg556`, `POCKETUI_DEVICE=rg556`). Not a ROCKNIX image: Anbernic's stock bootloader starts
our Linux 6.18 kernel from the boot slot Android isn't on (`boot_b`), its ramdisk finds the SD card and hands over to ROCKNIX's
own init, and the card is ROCKNIX's 20261101 RK3566 userland with pocket-ui on STORAGE. Android stays in slot a. The pre-alpha test build
is for tinkerers: use it at your own risk, with no warranty ([install page](https://pocketui.xyz/install#rg556)).

| | Device | Screen | Sticks | Wi-Fi | HOME |
|---|---|---|---|---|---|
| experimental | Anbernic RG556 (stock tree, model "Spreadtrum UMS9620 SoC" or "… 2H10 Board" + panel node `lcds/lcd_ch13721b_gvo548_truly_mipi_fhd`) | 1920 × 1080 (1080 × 1920 portrait panel, turned by sway) | 2 | chip, no Linux driver yet | not decided |

**Told apart:** the stock device tree only names the chip or the board family (`sprd,ums9620`, `sprd,ums9620-2h10`, shared
with the RG Cube, RG406H/V, RG476H and RG Slide); the CH13721B panel node is the RG556's alone among the stock overlays (`device::rg556_on_stock_tree`).
A tree of our own with model "Anbernic RG556" is recognised as well.

**Chip class** `render_scale::Class::T820` (4× Cortex-A76 + 4× Cortex-A55, Mali-G57 on Panfrost): not measured, so no
Resolution or Mode 7 HD rows and no "not every game runs smoothly" note yet. Not a small chip: the big systems stay with
pocket-core's cores.

**Sound.** Volume presses go through finer levels (`system_ctl::volume_step`, `Device::fine_volume_steps`): 5 % steps from
50 % up, below that about 3 dB a press (45, 40, 36, 32, 28, 25, 22, 20 … 10, then whole percents to 5 %), on PipeWire's
one software volume with a fixed codec gain (the card's UCM). Games' native audio runs at the long 1024-frame cycle and the
64 ms ring as on H700 (`Model::large_audio_quantum`): at 256 the speaker crackled on the four A55 cores. Unlike H700, neither
the shelf nor a game changes PipeWire's quantum (`Model::fixed_audio_quantum`): the card's 1024 stays throughout (ROCKNIX sets none there; the card's `pipewire.conf.d/10-rg556-quantum.conf` does), and no
restore runs after a game, since every change was a candidate for odd sounds at the pause menu and between shelf and game.

**Sleep is the screen off** (`screen_off_only`, like the SM8550 handhelds): our 6.18 kernel has no suspend for the T820
yet, and the first picture is the bootloader's framebuffer through simpledrm (connector `Unknown-1`, no backlight), so
the screen goes dark through sway (`output * power off`; simpledrm clears the picture to black). Brightness waits for
the native display driver (a backlight device). Until then, the Linux build leaves Brightness out of Settings and Quick settings. START + Volume can still dim the picture itself.

**Not checked or not yet ported:** native GPU/display driver (backlight brightness, hardware 3D rendering), touch driver,
deep suspend, and measured T820 performance tiers (`render_scale::Class::T820`).

### Unisoc T618: Anbernic RG Rotate (pre-alpha, at your own risk)

Profile `Model::RgRotate` (`POCKETUI_DEVICE=rgrotate`, model "Anbernic RG Rotate"): a 720 × 720 touch screen on a swivel
(the swivel turns the picture; closing it over the buttons sleeps by default, Settings › System › Sleep & power › Swivel
closed: [SLEEP.md](SLEEP.md#lid-the-flip-2), touch above), no sticks, no fan. The
planned base is beebono's ROCKNIX-T618 (`HW_DEVICE="T618"`). Everything below is from that image and public sources
(notes of 01.12.2026), until measured on the device:
- **Chip class** `render_scale::Class::T618` (2× Cortex-A75 + 6× Cortex-A55, Mali-G52 MC2 on Panfrost): no Resolution or
  Mode 7 HD rows yet. The "not every game runs smoothly" note on Saturn, PS2, GameCube and Wii (`system_notes`).
- **Sound:** games' native audio at the long 1024-frame cycle and 64 ms ring (`Model::large_audio_quantum`), as on the
  RG556, whose Unisoc AGDSP path the T618 shares; the quantum is not fixed.
- **No Steam package** in the image: a missing `steamos-set-timezone` and `quantum` are only logged (`os_compat`).
- **Big cores for the light emulators:** at start, where nobody chose (no `<system>.cores`, and no `system.cores`, bare
  `cores` or `global.cores` for every system), `n64`, `saturn`, `dreamcast`, `psx` and `nds` get `<system>.cores=big`, which the image's start scripts turn into `taskset -c 6-7` (the two A75); PSP, GameCube, Wii and PS2
  keep all eight cores (`emu_settings::RGROTATE_START_DEFAULTS`). pocket-core places its own threads.
- **Square screen:** GBA starts at exactly 3× (720 × 480), the DS's stacked screens at 480 × 720 (each 480 × 360).
- **Sleep: screen off only** (`Device::screen_off_only`, as on the RG556): the power button and idle turn only the screen off (as on
  the RG556 and the SM8550 handhelds); no system suspend until suspend and resume on beebono's 7.1 kernel are proven (alpha gate B6).

## USB Wi-Fi on ROCKNIX

On a board without built-in Wi-Fi, plug a compatible adapter into the USB data port before starting the handheld
(the OTG port on the R36S). When the kernel provides a wireless interface at pocket-ui startup, Wi-Fi setup, online updates,
box art downloads and sync use the existing ROCKNIX network stack. Settings → Connections → Wi-Fi checks for the adapter
again when opened. If it appears after startup, the page reports it and asks you to restart. If the kernel shows no
wireless interface, the page asks you to plug in an adapter and restart. Updates from a card remain available.

| Board family and ROCKNIX version | `rtl8xxxu` | `mt7601u` | `rtw88_usb` | Evidence |
|---|---|---|---|---|
| H700 (RG28XX, RG35XX 2024), 20261001 and 20261101 | Disabled | Disabled | USB chip drivers disabled | [20261001 kernel config](https://github.com/ROCKNIX/distribution/blob/c445081a59518f37d9776e5412dd7b14910696f7/projects/ROCKNIX/devices/H700/linux/linux.aarch64.conf), [20261101 kernel config](https://github.com/ROCKNIX/distribution/blob/cefc14339a4ae18c02bb69888f27835e50664b60/projects/ROCKNIX/devices/H700/linux/linux.aarch64.conf) |
| RK3326 (R36S), 20261101 image a | Module present | Module and firmware present | Modules present, including RTL8821CU and RTL8822BU | Inspected the release image's `SYSTEM` and [kernel config](https://github.com/ROCKNIX/distribution/blob/cefc14339a4ae18c02bb69888f27835e50664b60/projects/ROCKNIX/devices/RK3326/linux/linux.aarch64.conf) |
| RK3566 (RK2023), 20261101 Generic | Configured as module | Configured as module | Configured as modules, including RTL8821CU and RTL8822BU | [Kernel config](https://github.com/ROCKNIX/distribution/blob/cefc14339a4ae18c02bb69888f27835e50664b60/projects/ROCKNIX/devices/RK3566/linux/linux.aarch64.conf) |

[ROCKNIX's network package list](https://github.com/ROCKNIX/distribution/blob/cefc14339a4ae18c02bb69888f27835e50664b60/projects/ROCKNIX/packages/virtual/network/package.mk)
selects NetworkManager and iwd. Both appear in the H700 20261001 build plan and in the RK3326 20261101 image.
[NetworkManager uses iwd for Wi-Fi](https://github.com/ROCKNIX/distribution/blob/cefc14339a4ae18c02bb69888f27835e50664b60/projects/ROCKNIX/packages/network/networkmanager/config/NetworkManager.conf).
ConnMan is not part of this configuration. The listed dongle drivers are missing from the checked H700 configurations,
so dongles that need them require a ROCKNIX kernel build with those drivers enabled. Actual USB enumeration, firmware
loading and connecting with individual adapters have not been verified on hardware.

## The four devices

| | Mini V2 | Mini V1 | Pocket 5 | Flip 2 (SD865) |
|---|---|---|---|---|
| pocket-ui | **tested** | experimental | experimental | experimental |
| Device tree `compatible` (first) | `retroidpocket,rpminiv2` | `retroidpocket,rpmini` | `retroidpocket,rp5` | `retroidpocket,rpflip2` |
| Device tree `model` | `Retroid Pocket Mini V2` | `Retroid Pocket Mini` | `Retroid Pocket 5`, `Retroid Pocket 5 Visionox` | `Retroid Pocket Flip2`, `Retroid Pocket Flip2 Visionox` |
| Name pocket-ui shows | Retroid Pocket Mini V2 | Retroid Pocket Mini V1 | Retroid Pocket 5 | Retroid Pocket Flip 2 |
| Screen as pocket-ui sees it | 1240x1080 | 1280x960 (4:3) | 1920x1080 | 1920x1080 |
| Panel, device tree rotation | 1080x1240, `rotation = <90>` | 960x1280, `<90>` | 1080x1920, `<270>` | as Pocket 5 |
| Touch in the device tree | 1080x1240 | 960x1280 | 1080x1920, inverted x and y (Visionox: y only) | as Pocket 5 |
| Lid | no | no | no | yes, `SW_LID` (hall sensor, `gpio-keys`) |
| Fan, LEDs, pad, haptics, battery gauge | the shared `sm8250-retroidpocket-common.dtsi` | same | same | same |

Strings from ROCKNIX's `projects/ROCKNIX/devices/SM8250/linux/dts/qcom/sm8250-retroidpocket-*.dts` (`next`,
2026-10-26). The Visionox variants keep their board's `compatible` and differ in `model` and panel. `HW_DEVICE` in
os-release is the platform, `SM8250`, on all four. ROCKNIX keys its device quirks by the `model`
(`QUIRK_DEVICE`, `quirks/devices/<model>/`; the Flip 2 and Visionox folders are links to the Pocket 5's, the Mini V2's
to the Mini's).

The Mini V1's panel is sold as 1280x960, but it scales internally (928 lines shown as 960, the 2025 screen
controversy that led to the V2). ROCKNIX drives it at 960x1280; pocket-ui lays out for 1280x960 and can't do anything
about the panel's own scaling.

## How pocket-ui tells them apart

`src/device.rs`, read once (two small sysfs files) on the first use:
`/sys/firmware/devicetree/base/compatible` decides, `model` alone when there is no `compatible`.
Anything else (another SM8250 handheld on the same image, a computer, the virtual device without a device option)
is **unknown**: everything behaves as it did before devices existed (the Mini V2's numbers), and nothing is said about
the device. The log's first lines say which it found (`device: Retroid Pocket 5 ("Retroid Pocket 5"), experimental`).

For tests and the virtual device: `POCKETUI_DEVICE=miniv2|mini|rp5|rp5-visionox|flip2|flip2-visionox` (or a
`model` string), and a snapshot state may end in `:device=<name>` (`about:device=flip2`), which also makes the
snapshot the device's screen size unless `POCKETUI_SNAPSHOT_SIZE` says otherwise.

## What each device gets

The same pocket-ui: every feature, the same ROCKNIX scripts, quirks, fan driver, sleep path, pad map and cores.
What differs:

| | Mini V2 | Mini V1 | Pocket 5 | Flip 2 |
|---|---|---|---|---|
| First start | as before | one line: "pocket-ui hasn't been tested on a Retroid Pocket Mini V1 yet. Most things should work; if something doesn't, Settings › Help & tools › Report a problem." | the same line | the same line |
| Settings › Help & tools › About | as before | a Device row: "Retroid Pocket Mini V1 (experimental)" | "Retroid Pocket 5 (experimental)" | "Retroid Pocket Flip 2 (experimental)" |
| Layouts | as before (pixel for pixel) | the 960-line fixes below | the wide-screen column below | as Pocket 5 |
| Smooth fan's lowest running speed | 40 (measured) | 51 | 51 | 51 |
| Lid | - | - | - | closing it is the power button's short press ([SLEEP.md](SLEEP.md#lid-the-flip-2)) |
| Integer scaling (Native) | GB 7x, GBA 5x, NES/PS1 3x | GB 6x, GBA 5x, NES/PS1 4x (the whole screen) | GB 7x, GBA 6x, NES/PS1 4x, PSP 3x | as Pocket 5 |

Nothing else asks the user anything; no reminders after the first start.

## Layouts

Every state of `tests/i18n-states.txt` was rendered at 1920x1080 and 1280x960, dark and light, Normal, Medium and
Large text, English and German, with `scripts/size-sweep.sh` (the painter's own records: text running into text or
the hints, text cut by an edge, strings cut short), and every page was looked at in Normal (2026-10-26).

- **1920x1080 (Pocket 5, Flip 2).** Nothing collided; the problem was width: a list row put its name and its value
  1,880 px apart and a paragraph ran to 200 characters. On a screen at least 1600 px wide the pages of rows and text
  (Settings and the manual, the Shelf look, the search, the first start) are painted into a **column of 1440 px in the
  middle** (`src/app_column.rs`: the page paints into a buffer of the column's size, which is copied into the frame;
  touch areas and the text records move with it; one copy per frame, only on such a screen). Android's handheld view
  keeps the column for those pages but gives the Shelf look the whole width (the Odin 2 Mini, 20:9 phones turned), as does the Anbernic RG556
  on pocket-ui OS for RG556, and any handheld while its picture is on a TV (`app_column::shelf_fills_width`).
  Since 15.11.2026 Settings, the manual and the first start take a wider column (`app_column::page_column_width`: 1800
  of 1920, 2160 of a 20:9 2400) and are painted larger with the rows and lines (`type_scale::wide_page`, 1.3 at 1080
  lines; quick settings and the pause menu's pages too, across the whole width): on the Odin a category's rows filled a
  third of the height in small type (DESIGN.md "Type", wide screens). The looks made for the
  whole width keep it: Split shows all six facts beside the shelf, Cards shows five whole cards, Minimal and Cabinet
  fill the screen, as do the game card, the console page and the pause menu over the game. The look step's
  previews are painted at the screen's size and as large as the room under the title allows (1159x652 at 1920x1080 in
  Settings › Look). The same column applies on a 1080p TV
  ([DISPLAY-OUT.md](DISPLAY-OUT.md)).
- **1280x960 (Mini V1).** 120 lines fewer. Fixed: the Cabinet's shelves and the search keyboard are measured from the
  bottom edge (they ran under the hints); Split's picture panel is 120 px shorter for a system, so all six facts show beside the
  shelf again (three did), and keeps 1080's share of the height for a game, whose cover it holds (`split_cover_h`); Add games shows two rows of tiles instead of three; Performance & fan's
  readout goes two by two when four lines would reach the hints; Pixel Path's seven rows share the height (with larger
  text only the selected stage keeps its second line); History's chart is shorter so the five most played games stay
  above the hints; "How do you like to play?" stops its summary above the hints (cut with "…" at larger text); the look
  step's previews are 709x532 (Settings › Look); About's facts move closer together when the Device row would push its help into the
  hints. Left as it is: the letter jump's big letter covers a row for a moment, as it does on purpose.
- **The Mini V2's 1240x1080:** every state, both looks, three text sizes, compared picture for picture with the code
  before this work: unchanged (only the clock and fades differ between two runs of the same program).
- **The Brick's 1024x768 (painted natively).** The look step has the 1280x960 page's proportions: its title, subtitle and
  the gaps around the picture are as much closer as the screen has fewer lines, and the picture takes the room left
  (Settings › Look 526x395, 51 % of the height, 55 % at 1280x960; the first start 264x198 with one line under its rows,
  the pointer to more giving way). It was 138x104 with a third of the page empty under it (2026-11-20).

### Small panels (H700)

`src/scaled_layout.rs` chooses a logical canvas for outputs at most 720 px tall and narrower than 1024 (1280×720, the
TrimUI Smart Pro or a 720p TV, is painted natively like the Brick's 1024×768). The physical window size wins;
before a window exists, the device profile supplies it. Thus an H700 on a 1080p TV uses the native large layout.

| Panel | Logical canvas | Final reduction |
|---|---|---|
| 640×480 | 1280×960 | 2:1 box average |
| 720×480 | 1440×960 | 2:1 box average |
| 720×720 | 1440×1440 | 2:1 box average |

A panel whose double holds 1280×960 and stays within 1440×1440 is exactly doubled; other small outputs preserve their
aspect ratio with at least 1280×960 logical pixels (exact area coverage for a fractional reduction). Transient windows smaller
than 64 px on either axis or with extreme aspect ratios (outside 1:2–4:1) keep native painting to bound allocation.
Shelf, Cabinet, game cards, Settings, pause menus, quick settings, first start and safe mode share this path.
Normalised touch positions map directly into the logical canvas, including quick settings; game touch is unchanged.
The canvas and filter weights are reused; the scaler adds no timers or idle redraws. Existing animation and redraw
rules still apply. Device speed, real-panel readability, rotation and suspend still need hardware checks.

See H700-SCALED-LAYOUT.md for snapshot findings, CPU measurements and their limits.

`scripts/size-sweep.sh` is the tool for the next change: `SIZES="1920x1080 1280x960" scripts/size-sweep.sh` writes one
`.problems` and one `.md5` file per size, look, text size and language; `KEEP=1` keeps the pictures.

## Touch

pocket-ui maps touch itself (`src/touch.rs`), from the panel's coordinates to the turned screen. The panel's
inversion (`touchscreen-inverted-x/y` in the device tree) is applied by the kernel's driver (`edt-ft5x06`), so
pocket-ui only turns: by `/sys/class/graphics/fbcon/rotate`, which the kernel sets from the panel's `rotation`
(90 → 1 → `Deg270`, as measured on the Mini V2; 270 → 3 → `Deg90` on the Pocket 5 and Flip 2). Tests:
`touch::tests::the_pocket_5_flip_2_and_mini_v1_panels_map_to_their_screens`. Whether a finger lands where it should
on a Pocket 5 is for a device to show.

The Anbernic RG Rotate (pre-alpha, `rgrotate`) turns its picture while pocket-ui runs: its swivel's
`SW_LID` makes the T618 card's `lid-rotate` service set sway's `transform 90` (turned) or `0` (open). Its 720x720 Goodix
panel gets no turn of its own (`Deg0`); while the swivel's level is known (`touch::SWIVEL`, published by the newest lid
reader, or read by the touch reader itself before any did) each report gets the turn of the transform `lid-rotate` sets for
it: `system.lid.transform_open` / `transform_closed` from system.cfg (defaults 0 and 90), each as the fbcon turn with the
same number (`touch::SwivelTurns`; transform 90 is `Deg270`, measured on the Mini V2). Read when the touch reader starts.
Sway's mirrored transforms (`flipped`, `flipped-90`, …) are not followed: the touch turn can't mirror, so that position
keeps the default turn and the reader logs the value once. `POCKETUI_TOUCH_ROTATE` wins over the swivel, as everywhere.
Our turn changes when the pad thread reads the swivel's event, sway's when `lid-rotate` has run `swaymsg` (tens of ms,
while the screen is moving): a tap inside that window is mapped for the coming picture. Tests: `touch::tests` (every tap,
a retiring reader's late level, the seed, the transforms) and `pad::lid_tests::the_lid_readers_levels_reach_the_touch_mapping`;
whether the corners land right is for a device to show ([SLEEP.md](SLEEP.md#lid-the-flip-2)).

## Safety on untested hardware

- **Fan.** The same `pwm-fan` with the same `cooling-levels = <0 51 77 102 128 153 179 204 255>`, mapped into the same
  zones by the same `sm8250-pwm-fan-cooling.dtsi` (included by the common device tree; none of the four device trees
  overrides fan, trips or cooling maps). So Smooth fan's mechanism ([FAN-CURVE.md](FAN-CURVE.md)) is the same: it moves
  only the six `active` trips of the fan's zone, never `hot` or `critical`, never the CPU/GPU cooling devices; the
  guard (full speed from 78 °C) and the kernel's backstop (83.5 °C) are the device-independent safety. What differs is
  the fan itself and the case: so on the experimental devices the curve's lowest running speed is the kernel's own
  first level, **51**, the speed ROCKNIX runs these fans at, instead of the Mini V2's measured 40
  (`device::Device::fan_min_run`). Any trouble reading the fan or its zone hands it back to ROCKNIX at once, as on the
  Mini V2.
- **LEDs.** Same HTR3212 driver and sysfs names (`multi-ledl1..4`, `multi-ledr1..4`, `rgb:l1`…); each device tree
  maps the physical LEDs to the same names. pocket-ui looks for `multi-ledl1` first and says "No lights around the
  sticks found" without it.
- **Battery.** The Pocket 5 and Flip 2 report the common device tree's 3,850 mAh design for a 5,000 mAh cell. The
  Battery page's time left comes from the draw (`current_now`) against the charge left, and the size one point of the
  gauge stands for is learned from the samples once they fell ten points with a current
  ([battery_estimate.rs](../src/battery_estimate.rs) `mah_per_point`); only before that does the design size stand in,
  which makes the first time left up to a quarter too short, never too long.
- **Performance.** The CPU policies and the GPU's frequencies are read from cpufreq and devfreq; the GPU cap uses
  ROCKNIX's SM8250 platform script, the same on all four. Nothing is device-hardcoded.

## Installing

- **The pocket-ui SD card image is the Mini V2's only.** It boots through GRUB with the Mini V2's device tree
  (`miniv2-noufs.dtb`, [SD-IMAGE.md](SD-IMAGE.md)); on another device that tree describes the wrong panel, touch
  and regulators. Do not use it on the others.
- **On the experimental devices:** install ROCKNIX's own SM8250 image as ROCKNIX's guide for that device says (its
  bootloader's "Set device model" picks the device tree, including the Visionox panels), start it once, then use the
  install package (`pocket-ui-<version>-rocknix-install.zip`, [INSTALL-DUAL-BOOT.md](INSTALL-DUAL-BOOT.md)), or without SSH
  the single file `Install pocket-ui.sh` in `roms/ports` (same checks, shown on the screen). Its
  `install.sh` accepts the four devices by their device tree `model`; on the three experimental ones it says so.
  Any other device still needs `--allow-other-device`.
- **Pocket 5 and Flip 2 beta cards** (`-rp5`, `-flip2`, never started on a real device): Retroid's menu
  "Boot mode: Loader" starts them directly; a menu with only Android and "UEFI" needs OpenABL once, from the `openabl`
  folder of ROCKNIX's SM8250 image (20261101 or newer; our cards leave it off). That overwrites `abl_a` and `abl_b`, needs a
  computer for the cards and the backup, then Boot mode: Linux, Boot source: SD card
  ([INSTALL-DUAL-BOOT.md](INSTALL-DUAL-BOOT.md#installing-openabl-once)).
  12 GB devices with the Visionox screen stay black with them; they take the `-rp5-visionox` and `-flip2-visionox` cards
  (ROCKNIX's Visionox trees from the same pinned KERNEL, [SD-IMAGE.md](SD-IMAGE.md); also never started on a real device).

## A first day in the virtual device (2026-10-26)

`vdev.sh up --device rp5|flip2|mini1` ([VIRTUAL-DEVICE.md](VIRTUAL-DEVICE.md#other-devices)) on a build machine, the
real ROCKNIX 20261001 userland, one container each, removed afterwards:

- **Pocket 5:** the log's `device: Retroid Pocket 5 ("Retroid Pocket 5"), experimental`; the welcome step with the
  line; the look step's previews in 16:9; Home in all five looks; Settings in the column; a Game Boy Color game at 7x
  in the middle; the pause menu; About with "Retroid Pocket 5 (experimental)"; Report a problem (its `system.txt`
  said `device = unknown` there, the container having no `/proc/device-tree`: it now also says `device_profile =
  Retroid Pocket 5, experimental`).
- **Flip 2:** the lid device found (`pad: found gpio-keys-lid`); with the power key handled
  (`POCKETUI_POWER_KEY=1`) and a stand-in suspend, closing the lid in a game logged `sleep: lid closed`, saved the
  state and suspended; the game went on after the wake.
- **Mini V1:** the welcome and look steps at 1280x960; the Cabinet look above the hints; a Game Boy Color game at 6x;
  About with its Device row (its help was cut to one line there, now two).

## What only a device can show

Touch accuracy and rotation on the Pocket 5/Flip 2 panels; the layouts in the hand; fan noise and temperatures with
the 51 start; sleep and wake on each device; the Flip 2's lid (logind inhibitor, wake by opening); battery drain and
the estimate; LED order and brightness; vibration strength; the Visionox panels' refresh rate (ROCKNIX has a 120 Hz
mode table for them; pocket-ui's frame pacing assumes 60 Hz); ROCKNIX's install path per device. The STATUS rows
say "host tests only" until somebody reports from one.


## Experimental SM8550: Pocket 6 and Nova

Host tests only; nobody on the project has either device. These profiles use ROCKNIX's **SM8550** image,
not SM8250. Install ROCKNIX for the device first, then the install package; never use the Mini V2 SD image.

| | Pocket 6 (including TOP-DPAD) | Nova |
|---|---|---|
| DT model | `Retroid Pocket 6`, `Retroid Pocket 6 TOP-DPAD` | `Retroid Pocket Nova` |
| First compatible | `retroidpocket,rp6` (both variants) | `retroidpocket,rpnova` |
| Remaining compatibles | `qcom,qcs8550`, `qcom,sm8550` | same |
| Screen | 1920×1080 | 1280×960 |
| Panel | 1080×1920, rotation 270 | 1280×960 landscape, no rotation |
| Touch | 1080×1920, kernel inverts y; pocket-ui turns with fbcon | 1280×960, no inversion or turn |
| Sleep | screen off only | screen off only |
| Fan | ROCKNIX userspace fancontrol | same |

Source: ROCKNIX `origin/next`, `9af9639cc0`,
`projects/ROCKNIX/devices/SM8550/linux/dts/qcom/qcs8550-retroidpocket-{rp6,rp6-top-dpad,rpnova}.dts`.
`POCKETUI_DEVICE=rp6|nova` selects them for tests. The same first-start line and experimental About row apply.

**Power safety:** ROCKNIX disables suspend on this platform (`030-suspend_mode`). pocket-ui never starts a real
suspend, even through quick settings, a held power button, an old settings file or an automatic timer.
Short press uses Screen off (a playing game can continue); automatic screen-off pauses the game.
The Sleep & power page explains this and offers Switch off after (Off by default): from the beginning of
the dark spell, on battery only, save and power off. No RTC alarm is needed. Any button wakes the screen.

**Fan safety:** the platform runs a userspace loop writing `pwm1`; pocket-ui never writes PWM or thermal trips,
including recovery of stale notes. Fan settings show ROCKNIX and cannot change cooling. CPU policies are discovered
from sysfs (including policy0/3/7), frequencies read rather than invented. GPU cap scripts for SM8250 are skipped.
The launcher's inherited `MESA_LOADER_DRIVER_OVERRIDE=zink` stays intact for both programs. LEDs are offered only
when their sysfs files exist. Battery uses `/sys/class/power_supply/battery`; time estimates use percent slope only.

The existing 1920×1080 and 1280×960 layouts are reused. Real touch, brightness, 120 Hz pacing, Zink on Adreno,
fan operation, LED order, vibration, battery drain and the install path remain unverified. Back paddles have no
new mapping. AYN Odin 2 profiles are outside this change.


### SM8550 first-day evidence (2026-10-27; virtual devices only)

a build machine, own containers `vdev-sm8550-rp6` and `vdev-sm8550-nova`, **SM8250 ROCKNIX 20261001 userland**:
welcome notice, look previews, About's experimental row, Sleep & power and fan controls in dark and light;
GBC uCity launched through pocket-ui, the pause menu, power-key Screen off and wake. Old settings asking
for suspend and hold-to-sleep were loaded; a sentinel suspend command was never invoked. RP6 touch reported
1080×1920 / Deg90, Nova 1280×960 / Deg0. These are virtual inputs, not measurements of the real panels.

Zink probe: the default vdev cannot start Zink (no Vulkan device). Temporary Debian Mesa lavapipe libraries
inside the test containers supplied a software Vulkan device; with `MESA_LOADER_DRIVER_OVERRIDE=zink`,
pocket-core started and rendered a short GBC run on each profile. UI software snapshots also started with
that variable inherited. The launcher test independently checks preservation of it. This establishes the
startup/environment path only, **not ROCKNIX SM8550's Adreno/Zink stack or performance**. The temporary
helper container was removed; no GPU environment defaults changed.

`scripts/size-sweep.sh`: 596 states × dark/light × Normal/Medium/Large × English/German = **7,152 Nova
1280×960 snapshots**, all rendered. The changed contexts (welcome, About, Sleep & power, fan page) were
inspected in both appearances and at large German text; no new clipping. Existing diagnostics include deliberate
ellipsis, the letter-jump overlay and animation-dependent preview text. The previous 960-line fixes are reused.


### Final verification (2026-10-27)

- **Full gate: exit 0**, profile `gate` (release optimisation, no LTO), **2,264 library tests passed,
  3 ignored; 2,371 Rust tests passed in total**, all launcher, verify-device, licence and package checks passed.
  Command: `RUST_TEST_THREADS=4 CARGO_BUILD_JOBS=4 nice -n 10 gate.sh
  <worktree>` on this branch's worktree (one line). The first run found a missing directory in the new
  stale-note fixture and a settings manual page just over its length budget; both were fixed without relaxing
  checks. At the default high test concurrency, six shutdown tests also waited on Store's shared
  "install in progress" counter and timed out. The complete final gate used four test workers; all passed.
- **Release cross-build:** both `pocket-ui` and `pocket-core`,
  `aarch64-unknown-linux-gnu.2.38`, on a build machine, `CARGO_BUILD_JOBS=4 nice -n 10 cargo zigbuild --release`.
  Native all-target checking and Clippy pass; Clippy retains existing warnings elsewhere.
- **Mini V2:** 588 existing states × two appearances × three text sizes = **3,528 matching frames**,
  exact parent `abc42ef` versus release `8135951`. The comparison fixed the clock, animation time, free space
  and fixture paths. 3,525 matched directly. Three differed only in the Load slot digit: concurrent snapshots
  share `std::env::temp_dir()/pocketui-snapshot` (`main.rs`). Re-rendering those three cases sequentially with
  a separate `TMPDIR` per state made them identical in both appearances and every text size. No Mini V2
  rendering change was needed. The fixed-clock harness ends a render after its complete PNG is written;
  it does not test worker shutdown with a frozen clock.
- **Artifacts:** `screenshots/sm8550-contact.jpg` (1280×1245 JPEG, gitignored); checksums, Nova diagnostics
  and the comparison summary in `screenshots/sm8550-validation/` (also gitignored).
- **Cleanup:** both own virtual containers were removed. No real handheld was contacted, and nothing was merged.

## Anbernic RG DS Plus (2026-11-04, parked since 2026-11-05)

ROCKNIX's **RK3566 image** ("Specific" build, 20261101 and newer; the chip is an RK3568: 4× Cortex-A55, Mali-G52, 1 GB).
Built from ROCKNIX's sources before the device arrived; RG-DS-PLUS-FIRST-BOOT.md (outside the repo) is the first boot's
checklist. `Model::RgDsPlus`: `anbernic,rg-ds-plus` / `Anbernic RG DS Plus`, 1024×768 (the upper panel; `panel_size` is
landscape, the Goodix's `touchscreen-size`), lid, one stick, touch, two card slots, no fan, 1 GB, Nintendo labels and
plain letters. `Model::small_chip` puts it with the H700 handhelds where the chip matters: N64 and Dreamcast stay
on ROCKNIX (`hostsys::H700_STAYS_ON_ROCKNIX`; PSP in pocket-core since 0.8.1), and DS goes to ROCKNIX's DraStic over both screens (`Model::two_screens`, `hostsys::TWO_SCREENS_STAY_ON_ROCKNIX`), the game check's stray folders, `ram_mb`. The installer takes
`HW_DEVICE=RK3566` with this model and the one-screen ones below (`MODELS_RK3566`); the first RG DS and every other RK3566 handheld are refused.
Not checked yet: ROCKNIX's contract on the RK3566 image (`scripts/rocknix-contract.sh --host` on the device), the
buttons (F is `BTN_MODE`, the HOME key), sleep on the RK3568, the charge current (ROCKNIX PR #3539).

## Anbernic H700 handhelds (2026-10-27, installable 2026-10-29, experimental)

ROCKNIX's **H700 image** (Allwinner H700, 4× Cortex-A53, Mali-G31, 1 GB, no swap). Computer tests only; research and
sources are in `RESEARCH-H700-2026-10-27.md` (outside the repo). One generic profile (`Model::H700`, no fan, no touch,
1 GB, Nintendo labels) plus one row per model in `device::H700_BOARDS` (the h700 rows of `assets/data/devices.toml`); this
table is that list, and `scripts/devices-gen.py --check` fails when the two disagree. Device tree strings
are ROCKNIX's (`sun50i-h700-anbernic-*.dts`), sizes are what sway gives pocket-ui (landscape; the RG28XX's panel is
480×640, turned by sway) from the panel files ROCKNIX loads. The Anbernic H700 models are no longer marked experimental (`Model::experimental()` is false, like the Mini V2 and TrimUI Brick), while `Model::played_on()` continues to record the models played on real hardware (`rg35xx-plus`, `rg35xx-sp`).
X and Y: the built-in "H700 Gamepad" sends the printed X as `BTN_WEST` and Y as `BTN_NORTH` (seen on an RG28XX; ROCKNIX corrects it in its own configs), so `pad.rs` crosses the two for that device name only.

| Override / vdev key | DT model / first compatible | Screen (logical canvas) | Sticks | Wi-Fi | Lid | RGB |
|---|---|---|---|---|---|---|
| `rg28xx` | `Anbernic RG28XX` / `anbernic,rg28xx` | 640×480 | no | **no** (owner; the DTB enables a chip anyway, a chip that answers still wins) | no | |
| `rg35xx-2024` | `Anbernic RG35XX 2024` / `anbernic,rg35xx-2024` | 640×480 | no | no (maker's spec) | no | |
| `rg35xx-plus` | `Anbernic RG35XX Plus` / `anbernic,rg35xx-plus` | 640×480 | no | yes | no | |
| `rg35xx-h` | `Anbernic RG35XX H` / `anbernic,rg35xx-h` | 640×480 | yes | yes | no | |
| `rg35xx-pro` | `Anbernic RG35XX Pro` / `anbernic,rg35xx-pro` | 640×480 | yes (`amux-count` 4) | yes | no | |
| `rg35xx-sp` | `Anbernic RG35XX SP` / `anbernic,rg35xx-sp` (`-v2`, `-v2-panel` names too) | 640×480 | no | yes | **yes** (`gpio-keys-lid`, `SW_LID`: the Flip 2's lid code applies) | |
| `rg40xx-h` | `Anbernic RG40XX H` / `anbernic,rg40xx-h` | 640×480 | yes | yes | no | `led-rgb` |
| `rg40xx-v` | `Anbernic RG40XX V` / `anbernic,rg40xx-V` (compared in lower case) | 640×480 | yes | yes | no | `led-rgb` |
| `rg34xx` | `Anbernic RG34XX` / `anbernic,rg34xx` | 720×480 | no (ROCKNIX's tree has none: it inherits `amux-count` 0 from the Plus tree) | yes | no | |
| `rg34xx-sp` | `Anbernic RG34XX-SP` / `anbernic,rg34xx-sp` | 720×480 | yes | yes | yes | |
| `rg-sp` | `Anbernic RG-SP` / `anbernic,rg-sp` | 720×480 | no | yes | yes | |
| `rgcubexx` | `Anbernic RG CubeXX` / `anbernic,rgcubexx` | 720×720 | yes | yes | no | `led-rgb` |

The panel-revision device trees (`...-rev6-panel`, `...-v2-panel`) keep their model's `model` and `compatible`, so
they are the same row. The RG CubeXX was held back until 2026-11-13: its 1280×1280 canvas with a 16:9 area filter was
too slow. Since then it paints 1440×1440 and halves it with the same box average as the other models; the frame cost was
measured on an RG35XX Plus, same processor (H700-SCALED-LAYOUT.md "CubeXX"). No CubeXX has run pocket-ui yet.
Sticks and Wi-Fi are what ROCKNIX's trees and the makers' specs say, not hardware checks; `has_wifi` only decides
what is said when no chip shows up.

Menu labels are Nintendo (A right; the pad is ROCKNIX's `H700 Gamepad`, A is `BTN_EAST`). Settings › System › About shows no "(experimental)" Device row (like the Mini V2 and TrimUI Brick), and first start shows no untested-device warning.

What pocket-ui does about what is missing (`Device::has_fan`, `has_touch`, `has_sticks`, `has_wifi`, `ram_mb`):

- **Fan:** Settings › Playing › Performance & fan keeps the processor-speed row; the three fan rows read "No fan" and
  their help line says "This device has no fan." The fan curve thread, the trip profiles and every fan sysfs write are
  not started. Quick settings already hide the Fan row when the probe finds no fan.
- **Stick lights:** the LEDs row is not in Settings (Controls & sound) on models without sticks.
- **Touch:** nothing to hide; no touch device means no touch events. The vdev has no touch panel for these.
- **Tools:** the gamepad-calibration helper's `inputplumber` restart is skipped where the service file is absent (already
  so); the H700 image has no InputPlumber.
- **Adding games without a network (all H700):** Add games says "Copy from a computer" on a card with the GAMES drive
  (the RG28XX image, [SD-IMAGE.md](SD-IMAGE.md), "The GAMES drive"), "Use a second card" otherwise on the handhelds without
  Wi-Fi (they all have a second slot, `Device::has_second_card_slot`), and "Connect to Wi-Fi first" with the second card named
  on a handheld with Wi-Fi that isn't connected.
- **Second card** (`games_card.rs`): read from ROCKNIX's `automount` and the image's device trees. Every H700 tree has `mmc0` =
  `mmc@4020000` (TF1) and `mmc1` = `mmc@4022000` (TF2), both with `cd-gpios`. Whole card over 8 GiB, exFAT/FAT32/NTFS/ext4/btrfs,
  highest device first; mounted on `/storage/games-external`, `roms` bound on `/storage/roms` (`system.merged.storage=0`, and FAT
  can't merge anyway), `mkdir roms` and `systemd-tmpfiles` make the system folders. udev restarts `automount` on *add*; there is
  no rule for *remove*: the dead mount stays until a new card or a restart. `games_card::watch` (poll on the mount table and on
  `/dev`, no wake-ups) makes the shelf read again, or say the card is out. pocket-core's saves then fail at `write_atomic`'s
  fsync and `save_trouble` says so; ROCKNIX's standalone emulators can't, the notice afterwards is all there is.

- **Wi-Fi (RG28XX, RG35XX 2024 without a chip):** Settings → Connections → Wi-Fi explains how to start with a USB
  adapter. Without one at startup, Quick settings skip the Wi-Fi row, and the Store, downloads and updates keep their
  offline states. See [USB Wi-Fi on ROCKNIX](#usb-wi-fi-on-rocknix) for driver availability.
- **Time zone:** the H700 image has no `steamos-set-timezone`. Without it pocket-ui stores the zone with ROCKNIX's
  `set_setting system.timezone`, restarts `tz-data.service` and calls `timedatectl set-timezone` (the helper's own
  steps). The service restart is unverified on hardware.
- **`/usr/sbin/quantum`** missing is tolerated (`audio::restore_quantum` falls back to `pw-metadata`).
- **Heavy systems:** `hostsys::H700_STAYS_ON_ROCKNIX` (n64, dreamcast): `hostsys::route` returns None on an
  H700 handheld, so those games stay on ROCKNIX's emulators (as an unverified system does); DS plays on the bundled
  DSperate. The cores they would use (mupen64plus_next, flycast, melondsds) are in ROCKNIX's H700 image, so the contract
  check still lists them.
- **PSP starts with pocket-core** (0.8.1, 29.11.2026; on every small chip but the RK3326, next point): PPSSPP's libretro core, the
  same PPSSPP as the standalone one, is in every pinned ROCKNIX image (H700, RK3566, RK3326, SM4450, SM8250, SM8550;
  `scripts/release-routes.json`). On the TrimUI Brick's A133P, the same four Cortex-A53 class at 1.8 GHz instead of 1.5,
  it holds GTA: Chinatown Wars at full 30 fps with 8.9 ms core time a frame (TRIMUI-BRICK-CORES.md). PPSSPP draws with
  OpenGL ES there (`core_options::PPSSPP_GL`): the RK3566 image's RetroArch options ask for Vulkan, which pocket-core
  doesn't give a core. Standalone PPSSPP stays in Runs on; a game or console set to it keeps it. Not measured on an
  H700, RK3566 or RK3326 handheld yet against standalone PPSSPP.
- **RK3326 (R36S) starts PSP with standalone PPSSPP** (0.8.1, 30.11.2026): its four Cortex-A35 are slower than the
  A133P where built in is measured, so `hostsys::RK3326_STAYS_ON_ROCKNIX` (psp) makes ROCKNIX's default come first
  (`emu_choice::Ctx::rocknix_first`). pocket-core · PPSSPP stays in Runs on, and a game or console set to it plays built
  in, as does an unset game inside Kids Mode (`App::runner_inputs_for`), which can't offer standalone PPSSPP.
  Measured at least as good built in on an R36S: drop `psp` from that list.
- PS2, GameCube, Wii and 3DS have no emulators in the H700 image: those systems have no entries, nothing to hide.

**Installing (2026-10-29).** `deploy/package/install.sh` (SSH), the Ports installer and the card hook
`deploy/fat/mount-storage.sh.in` accept ROCKNIX `HW_DEVICE=H700` and exactly the models of the table above:
`install.sh` and the hook keep the same name lists (`MODELS_H700`, `pu_h700_models`), and a unit test
(`the_installers_accept_exactly_the_h700_models_of_the_table`) keeps them equal to `H700_BOARDS`. An H700 handheld
that is not in the table and an empty or Retroid model on the H700 image are refused with a sentence and
nothing is written, also with `--allow-other-device` (that option is for another SM8250 device). The hook reads the
device tree's `compatible` (`sun50i-h700`) and `model` in the initramfs; where it can't read them it behaves as before.
`pocket-ui --check-os-update /` still blocks what pocket-ui would break on; on the H700 image (`HW_DEVICE="H700"` in
`/etc/os-release`) a missing `steamos-set-timezone` and `quantum` are only logged (`os_compat::H700_WITHOUT`), a missing
`unsquashfs` still warns (OS updates can't be checked). Tests: `deploy/package/test-package.sh` (H700 fake roots:
every model accepted, the CubeXX installed for real, unknown H700 / Retroid on H700 refused, the Ports installer on an SP,
a CubeXX and an unknown one) and `deploy/fat/test-hook.sh` (hook accepts six models including the CubeXX, refuses an unknown Anbernic and a
Trimui, stays silent on the first start).

Hardware plan (needs the owner's devices): flash ROCKNIX's H700 image (DDR4 first, DDR3 if it doesn't start) onto a
spare card, copy the model's DTB to `dtb.img`, run the installer, check the SP's lid and sleep, the RG28XX's Wi-Fi
(an `iw dev` and `ls /sys/class/net`), the battery source and the sway rotation of the RG28XX.

Played on an RG35XX SP by its owner (2026-11-02, Super Mario Land among the games): closing and opening the lid puts it to sleep and wakes it, the picture
back almost at once and the sound a moment after it; a 64 GB card (the size the SP comes with) boots the SD image. Asleep
overnight the battery fell about 2.6 % an hour, read off the battery display by the owner, not measured by the project. The
gap between picture and sound is not measured yet.

## AYN Odin 2 family (2026-10-27, experimental)

All three use ROCKNIX's SM8550 aarch64 image and the existing 1920×1080 layout. Only computer tests have
run; the Mini V2 is still the sole tested hardware. The install package accepts these exact model strings,
first start shows the usual untested-device line once, and About marks the device experimental.

| Device / override | DT model / first compatible | Native panel / rotation | Kernel touch properties | Printed menu layout |
|---|---|---|---|---|
| `odin2mini` | `AYN Odin 2 Mini` / `ayn,odin2mini` | BOE XM91080G, 1080×1920, 90°, 60 Hz | cst340, 1920×1080, swapped axes, inverted y → portrait evdev | Xbox: A bottom, B right, X left, Y top |
| `odin2` | `AYN Odin 2` / `ayn,odin2` | Synaptics TD4328, 1080×1920, 90°, 60 Hz | rmi4, clips 1080×1920, inverted x | Nintendo: A right |
| `odin2portal` | `AYN Odin 2 Portal` / `ayn,odin2portal` | Chipone ICNA3512, 1080×1920, 270°, 60/120 Hz | ft5426, 1080×1920, no inversion | Xbox: A bottom |

All compatible lists end in `qcom,qcs8550`, `qcom,sm8550`. Geometry comes from ROCKNIX `next`
`c378e634a5` (refreshed 2026-10-27): `projects/ROCKNIX/devices/SM8550/linux/dts/qcom/qcs8550-ayn-odin2*.dts`
and panel patches `0055`, `0056`, `0057`. `0058_AYN-Odin2-Mini--backlight.patch` supplies the Mini LED
backlight driver; pocket-ui uses the discovered backlight's maximum rather than an assumed brightness range.
The kernel applies touch swaps/inversions, then pocket-ui follows fbcon rotation: 1 → Deg270 on Mini/Odin 2,
3 → Deg90 on Portal. Unit tests cover the resulting corners; actual touch alignment awaits hardware.
The printed layouts are visible in AYN's [Mini product image](https://www.ayntec.com/cdn/shop/files/1_6dd30630-56ff-42e9-9f9a-f007bba23264.jpg?v=1715943106)
and [Portal product image](https://www.ayntec.com/cdn/shop/files/odin2-portal_1.jpg?v=1737092883).
Unspecified menu layout follows those including safe mode; explicit settings are preserved.
Games retain the existing positional controls: HOME + right face button takes a screenshot (printed B on Mini/Portal).

**Wii U and PS3 (2026-10-28, experimental).** ROCKNIX's SM8550 image ships Cemu (`start_cemu.sh`) and RPCS3
(`rpcs3-sa`, `start_rpcs3.sh`); they are guests of the pause menu on these devices (`standalone::guest`,
docs/BIG-EMULATORS.md "Wii U and PS3"): HOME → Continue/Quit, performance profile as for the other big emulators,
no Save/Load (neither emulator has a control channel for states).

**PS Vita (2026-10-29, experimental).** ROCKNIX's SM8550 image ships Vita3K (`vita3k-sa`, `start_vita3k.sh`, system `psvita`,
games as `.psvita` files that hold the title ID, made by `scan_vita3k.sh`; `.pkg` + `.txt` with the ZRIF and `.zip` are installed on
first start). Vita3K is a guest like Cemu and RPCS3 (`standalone::guest`, docs/BIG-EMULATORS.md "PS Vita (Vita3K)").

**Sleep decision.** As of 2026-10-27, [PR #3126](https://github.com/ROCKNIX/distribution/pull/3126) is open,
unmerged. Its tested-device list describes the proposed branch, not stock `next`.
The effective [SM8550 suspend quirk](https://github.com/ROCKNIX/distribution/blob/c378e634a5/projects/ROCKNIX/packages/hardware/quirks/platforms/SM8550/030-suspend_mode)
still runs `/usr/bin/suspendmode off` and ignores logind power/suspend keys. There is no Odin device quirk enabling it
(the Mini has no device-quirk directory). Thus all three deliberately use the same screen-off-only path as RP6/Nova:
short power press keeps a running game going with the screen off; idle screen off pauses it. Any button wakes it.
Sleep & power shows only working choices and the calm no-sleep line; **Switch off after** is Off by default,
opt-in for a longer dark spell on battery. No wake alarm is armed for screen off. Existing verified RTC disarm
before power-off/restart remains in force. A future ROCKNIX suspend enablement needs a fresh review of this profile.

**Input.** ROCKNIX's `02-ayn-controller.yaml` matches all three and uses `ayn_mcu.yaml`, the same as RP6.
South/east pass through; north/west are normalised by InputPlumber. START/SELECT and L3/R3 stay distinct,
BTN_MODE becomes Guide/HOME, BTN_BACK becomes keyboard F1/BACK, and KEY_F24 becomes keyboard Home.
pocket-ui accepts that keyboard's HOME and BACK aliases alongside the pad. BACK is read as a distinct button, not SELECT or START; pocket-ui currently assigns it no action. The Mini has no rear paddles (AYN's [manual](https://m.media-amazon.com/images/I/A1ssuWVZjDL.pdf)
shows the rear and front controls). Odin 2 has a separate gpio-keys-paddles node (BTN_Z/BTN_C → Left/RightPaddle2);
Portal has physical rear buttons but no matching GPIO node in its DTS. The current target is **plain `ds5`**,
despite comments mentioning Edge, so paddle events are not promised or mapped to menu actions.

**Safety.** ROCKNIX keeps its userspace fan loop: no PWM/trip changes or stale SM8250 recovery. CPU policy0/3/7
frequencies are discovered, GPU clocks and the image's Zink environment are left alone. LEDs are used only if
found, and time estimates learn from battery percentage rather than assuming an Odin battery capacity.

### First hardware check for the owner

1. Boot the device's own ROCKNIX SM8550 image once, then install the package. Confirm first-start name and
   About “AYN Odin 2 Mini (experimental)”, 1920×1080, and A bottom/B right in menus. Try X/Y, START/SELECT,
   HOME/BACK, both sticks and L3/R3; confirm no duplicate key actions.
2. Tap all four corners, scroll a list and tap the hint bar. Check brightness from minimum to maximum and
   both appearances, including large German text. Confirm the whole Mini LED panel goes dark on power.
3. Start a hosted GBC/GBA game, hear sound, press HOME, save, quit and resume; then test a favourite external
   emulator. Check vibration and the image with stock Zink, without changing graphics variables.
4. From Home and in a game, power off the screen and wake with one button. Let idle screen off pause a game.
   Confirm no real suspend, no new RTC alarm, and the no-sleep line. Opt into a short Switch off after interval:
   verify the game is saved, the device stays off, and cold start resumes it; inspect the shutdown log's RTC clear.
   Repeat on the charger (no idle power-off). Restore the interval to Off afterwards.
5. Check ROCKNIX still controls fan speed under a demanding game and CPU profile changes restore on quit.
   Check battery percentage/charging, Wi-Fi, headphones, and display-out. Record failures and logs through About.


### Odin 2 Mini on a real device (2026-10-27, night)

The Odin 2 Mini (ROCKNIX 20261001, kernel 7.2.0) was installed with the normal install package from `a126f44`
(`sh install.sh --check`, then `sh install.sh`; `VERIFY: ok`) and smoke-checked over the command pipe, with nobody
pressing its buttons or touching its screen. Seen: the "experimental" note at install, About "AYN Odin 2 Mini
(experimental)", 1920×1080 with nothing cut off, the seven first-start steps (including the Wi-Fi list), the shelf with
the 115 games found, Settings pages, screen off after the set time and wake, EasyRPG and a GBA game through pocket-core
with the pause menu, Quit back to the shelf, no panic in the log. Saves before and after were identical apart from the
`.srm` the game wrote itself (removed again). Findings, none blocking (About and Storage disagree on free space, the
Extras step counts lookups twice, the wizard switches file sharing on and shows the password): the report in the
author's notes (`ODIN2MINI-TEST-2026-10-27/REPORT.md`). **Not tried**: buttons, sticks, triggers, touch, volume keys,
power button, Bluetooth, sleep, the light theme, German, the big emulators, LEDs, fan.

### Odin verification (2026-10-27)

Implementation `1696264`. Full gate exit **0** (profile gate, four build/test workers, nice 10):
**2,454 library tests passed, 2,574 Rust tests in total, three ignored**, all launcher/install/verification shell
checks passed. Both aarch64 release programs cross-built; clippy passed with existing warnings only, none in
changed code. No timing-test retry. An initial gate caught a manual page edited during compilation (two targets
had different bundled text); the final run used stable inputs. An automatic remote attempt was stopped when
its separate worker default proved to be twelve; the successful final gate ran locally with four.

`size-sweep.sh`: 7,404 pictures, 617 states × dark/light × Normal/Medium/Large × English/German,
1920×1080 with `DEVICE=odin2mini`. No new device-specific cut or overlap; the remaining reports are the existing
intentional ellipses, letter overlay and long paths. No layout changes were needed. The gitignored
`screenshots/odin2-contact.jpg` is 1280×1128: selected snapshots and actual virtual-device captures, reviewed.

The dedicated `odin2-mini` virtual container checked exact DT strings, first start, bottom face button confirming,
touch selecting the expected Settings row, restricted Sleep & power, hosted uCity on Gambatte, HOME via a simulated
InputPlumber keyboard opening pause, slot save, quit, resume and screen off/wake while playing. BACK/F1 is read
but has no action. Safe mode confirmed with the bottom face button and exited normally. Startup RTC disarm
was logged as verified; a temporary fake alarm stayed `0`, DPMS became false, and a sentinel replacing suspend
was never called. The container was removed. No physical device was accessed.

This is **host evidence only**: the vdev uses SM8250 userland with a synthetic DT/pad/touch and software GL.
The InputPlumber keyboard was a uinput stand-in, not the SM8550 daemon. Kernel touch transformations, real
suspend, Mini LED backlight, real GPU/Zink, LEDs, vibration, fan, battery and device installation remain untested.

## Experimental SM4450: Retroid Pocket Classic

`POCKETUI_DEVICE=rp-classic` selects the Classic for previews. ROCKNIX 20261101 has three Classic trees, all with
compatible `retroid,pocket-classic`, `qcom,sm4450`: `sm4450-retroid-pocket-classic-revq.dts` (`Retroid Pocket Classic
Rev Q`, `qcom,board-id` 0x1000b), `sm4450-retroid-pocket-classic-6-revq.dts` (`Retroid Pocket Classic 6 Rev Q`, the same
tree but for `model`) and `sm4450-retroid-pocket-classic.dts` (`Retroid Pocket Classic`, board-id 0x22: the first
board, another panel ("g1392", also 1080 × 1240) and other panel supplies). pocket-ui knows all three by `compatible`
and by `model` alone. The card carries all three trees, as ROCKNIX's image does: OpenABL starts the one its "Device
model" setting names (pins.sh `SM4450_TREES`). The six-button Classic without Rev Q has a tree only from ROCKNIX
20261202 on and is not covered.

The OLED is 1080 × 1240, DT rotation 90°, presented as **1240 × 1080**. FocalTech FT5452
reports 1080 × 1240 touch coordinates; the existing compositor/touch rotation handles them.
RSInput exposes the D-pad, four face buttons, shoulders, triggers, Start/Select and Home;
volume and power use GPIO/PMIC input. There are no sticks, so stick-light settings are hidden.
No controllable decorative LEDs are declared by this tree. The PWM fan stays under ROCKNIX's
control (two cooling levels, 0 and 102); pocket-ui does not apply Mini V2 PWM tuning.

Sound is the `RetroidPocketClassic` ALSA/UCM card: two AW88166 speaker amplifiers,
WCD9370 headphones, and ADSP firmware. The SM4450 platform has no suspend-off quirk,
so pocket-ui keeps its normal suspend path; wake, touch after wake, audio and cooling need
real hardware verification. This is experimental, with no hardware or game performance claim.

The base is **20261101**: its Classic-specific touch-resume and digital-trigger fixes justify
using a newer base than the SM8250/SM8550 images. The six-button Classic without Rev Q waits for a newer base.
Sleep/wake is still unproven on real hardware.
See [SD images](SD-IMAGE.md#sm4450-classic-beta).
