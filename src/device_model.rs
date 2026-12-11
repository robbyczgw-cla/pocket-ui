//! Pure device profiles used by shared art; Linux hardware detection is in device.rs.
/// The handhelds pocket-ui knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// Retroid Pocket Mini V2: 1240x1080, the device pocket-ui is tested on.
    MiniV2,
    /// The first Retroid Pocket Mini: 1280x960 (4:3; the panel scales internally, see docs/DEVICES.md).
    MiniV1,
    /// Retroid Pocket 5: 1920x1080.
    Pocket5,
    /// SM4450 Classic Rev Q: 1240x1080, touch, no sticks; ROCKNIX owns cooling.
    PocketClassic,
    /// Retroid Pocket Flip 2 (the SD865 one): the Pocket 5's board and screen in a clamshell, with a lid switch.
    Flip2,
    /// SM8550: portrait panel, screen-off only, ROCKNIX controls the fan.
    Pocket6,
    /// SM8550: landscape-native 1280x960, screen-off only.
    Nova,
    /// SM8550: 1080p, 90-degree portrait panel, Nintendo labels.
    Odin2,
    /// SM8550: 1080p Mini LED, 90-degree portrait panel, Xbox labels.
    Odin2Mini,
    /// SM8550: 1080p OLED, 270-degree portrait panel, Xbox labels.
    Odin2Portal,
    /// An Allwinner H700 handheld of ROCKNIX's H700 image: one profile (1 GB, no fan, no touch), the quirks of each
    /// model are one row of `H700_BOARDS`.
    H700(&'static H700Board),
    /// Anbernic RG DS Plus (ROCKNIX's RK3566 image; an RK3568, 1 GB): two 1024x768 panels, one above the other, touch only
    /// on the lower one, a lid, one stick, no fan. pocket-ui uses the main output.
    RgDsPlus,
    /// Anbernic RG Rotate (Unisoc T618 on base618's Linux, not ROCKNIX): a 720x720 square panel on a swivel, touch, no sticks,
    /// no fan, 3 GB. Its hall sensor is a lid switch (`SW_LID`, "Hall Swivel") that means the screen turned, not a closed lid
    /// (`Model::lid_turns_screen`). Experimental, no card yet.
    RgRotate,
    /// Anbernic RG556 (Unisoc T820: 4x Cortex-A76 + 4x Cortex-A55, Mali-G57, 8 GB) on pocket-ui OS for RG556 (our kernel in
    /// the boot slot Android isn't on, ROCKNIX's userland on the card; not a ROCKNIX image). The 5.48" AMOLED panel is
    /// portrait-native (1080x1920); sway turns it, so pocket-ui sees 1920x1080. Two sticks, a fan, touch, one card slot.
    /// Experimental.
    Rg556,
    /// A one-screen handheld of ROCKNIX's RK3566 image (on the Generic U-Boot: RG353 family, RG503, RG ARC, RGB30, RGB20 Pro,
    /// RGB10 Max 3, RK2023; on the Specific one: the X55): one profile like the H700's (1 GB counted, no fan; Cortex-A55),
    /// one row per model in `RK3566_BOARDS`.
    Rk3566(&'static H700Board),
    /// A handheld of ROCKNIX's RK3326 images (the R36S; the BatleXP G350, EE clones, Powkiddy RGB20S and RGB10X): four
    /// Cortex-A35, 1 GB, no fan, our slowest chip. Each card boots its model's tree by name (docs/SD-IMAGE-RK3326.md); one row
    /// per model in `RK3326_BOARDS`.
    Rk3326(&'static H700Board),
    /// Anbernic RG Vita Pro (Rockchip RK3576: 4x Cortex-A72 + 4x Cortex-A53, Mali-G52 MC3 on Panfrost), the only handheld of
    /// ROCKNIX's RK3576 image (`rk3576-anbernic-rg-vita-pro.dts`). Its 5.46" panel is portrait-native (1080x1920,
    /// `rotation = <270>`); sway turns it, so pocket-ui sees 1920x1080. Two sticks with RGB rings (an SPI MCU,
    /// `anbernic,spi-mcu-joypad`), touch, Wi-Fi on PCIe, two TF slots, no fan node in the tree. Android stays on its eMMC; the
    /// card starts from the TF slot. A pre-alpha test build, not tried on real hardware yet.
    RgVitaPro,
    #[cfg(feature = "brick")] Brick(crate::brick_profile::Board),
}

/// What differs between the Anbernic H700 models (`H700_BOARDS`, docs/DEVICES.md has the same table). The
/// device tree's `model` and `compatible` are ROCKNIX's (`sun50i-h700-anbernic-*.dts`); sizes are what sway gives
/// pocket-ui (landscape, after the turn), from the panel files ROCKNIX loads.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct H700Board {
    /// `POCKETUI_DEVICE` and the vdev's name.
    pub key: &'static str,
    /// The name people know it by; also the device tree's `model`.
    pub name: &'static str,
    /// `compatible` entries that name this board (compared in lower case; the panel variants' device trees keep them).
    pub compatible: &'static [&'static str],
    pub screen: (u32, u32),
    /// Analog sticks (ROCKNIX's `amux-count`; the stick lights page needs them).
    pub sticks: bool,
    /// A Wi-Fi chip by the maker's specification. A chip that answers wins either way (`system_ctl::AutoHw`).
    pub wifi: bool,
    /// A lid switch (`gpio-keys-lid`, the clamshells).
    pub lid: bool,
}

const fn board(key: &'static str, name: &'static str, compatible: &'static [&'static str], screen: (u32, u32), sticks: bool, wifi: bool, lid: bool) -> H700Board {
    H700Board { key, name, compatible, screen, sticks, wifi, lid }
}

/// Every H700 model in ROCKNIX's image (`projects/ROCKNIX/config.xml`, H700). The two panel revisions of a model
/// share a row. Experimental, all of them; the RG28XX has no Wi-Fi (owner), the RG35XX 2024 none either (maker).
/// Sticks as ROCKNIX's device trees have them: the RG34XX's has none (`amux-count` 0 from the Plus tree).
pub const H700_BOARDS: &[H700Board] = &[
    board("rg28xx", "Anbernic RG28XX", &["anbernic,rg28xx"], (640, 480), false, false, false),
    board("rg35xx-2024", "Anbernic RG35XX 2024", &["anbernic,rg35xx-2024"], (640, 480), false, false, false),
    board("rg35xx-plus", "Anbernic RG35XX Plus", &["anbernic,rg35xx-plus"], (640, 480), false, true, false),
    board("rg35xx-h", "Anbernic RG35XX H", &["anbernic,rg35xx-h"], (640, 480), true, true, false),
    board("rg35xx-pro", "Anbernic RG35XX Pro", &["anbernic,rg35xx-pro"], (640, 480), true, true, false),
    // The second panel revision's device tree (`...-rg35xx-sp-v2-panel.dtb`) names the same board.
    board("rg35xx-sp", "Anbernic RG35XX SP", &["anbernic,rg35xx-sp", "anbernic,rg35xx-sp-v2", "anbernic,rg35xx-sp-v2-panel"], (640, 480), false, true, true),
    board("rg40xx-h", "Anbernic RG40XX H", &["anbernic,rg40xx-h"], (640, 480), true, true, false),
    board("rg40xx-v", "Anbernic RG40XX V", &["anbernic,rg40xx-v"], (640, 480), true, true, false),
    board("rg34xx", "Anbernic RG34XX", &["anbernic,rg34xx"], (720, 480), false, true, false),
    board("rg34xx-sp", "Anbernic RG34XX-SP", &["anbernic,rg34xx-sp"], (720, 480), true, true, true),
    board("rg-sp", "Anbernic RG-SP", &["anbernic,rg-sp"], (720, 480), false, true, true),
    // Square: laid out on 1440x1440 and halved like the others (`scaled_layout::logical_size`).
    board("rgcubexx", "Anbernic RG CubeXX", &["anbernic,rgcubexx"], (720, 720), true, true, false),
];

/// The H700 model with this `compatible` entry or device tree `model`, if the profile table has it.
pub fn h700_board(model: &str, compatible: &[&str]) -> Option<&'static H700Board> {
    let by_compatible = compatible.iter().find_map(|c| {
        let c = c.trim().to_ascii_lowercase();
        H700_BOARDS.iter().find(|b| b.compatible.contains(&c.as_str()))
    });
    by_compatible.or_else(|| H700_BOARDS.iter().find(|b| b.name.eq_ignore_ascii_case(model)))
}

/// The one-screen handhelds of ROCKNIX's RK3566 image that its Generic U-Boot tells apart (`doc/board/anbernic/rgxx3.rst` in
/// U-Boot plus ROCKNIX's `u-boot-Generic/patches/004-rgb20pro.patch`; ROCKNIX 20261101's `device_trees/`), and the Powkiddy
/// X55, the Specific image's own tree; in the same shape as `H700_BOARDS` (docs/DEVICES.md, "RK3566"). Sizes are the
/// panels' (rocknix.org's device pages; for the newer rows the panel driver's mode and the tree's `rotation`). The RG353M has
/// no tree of its own: U-Boot gives it the RG353P's and only changes `model`, so it is found by `model` first. Wi-Fi: the
/// RK2023's chip is optional (a chip that answers wins either way). The RG353M/P/V and the RG ARC-D start a ROCKNIX card only
/// with Android wiped from their eMMC (ROCKCHIP-NATIVE.md, rocknix.org's RG ARC page); the profile is the same.
pub const RK3566_BOARDS: &[H700Board] = &[
    board("rg353m", "Anbernic RG353M", &[], (640, 480), true, true, false),
    board("rg353p", "Anbernic RG353P", &["anbernic,rg353p"], (640, 480), true, true, false),
    board("rg353ps", "Anbernic RG353PS", &["anbernic,rg353ps"], (640, 480), true, true, false),
    board("rg353v", "Anbernic RG353V", &["anbernic,rg353v"], (640, 480), true, true, false),
    board("rg353vs", "Anbernic RG353VS", &["anbernic,rg353vs"], (640, 480), true, true, false),
    // 5", 960x544 (OLED): no layout of its own, the canvas is scaled down from 1694x960 (`scaled_layout::logical_size`).
    board("rg503", "Anbernic RG503", &["anbernic,rg503"], (960, 544), true, true, false),
    // Square like the CubeXX: laid out on 1440x1440 and halved. ROCKNIX's quirk boots a second RGB30 revision (another
    // Wi-Fi chip) on the RGB20SX's tree, so that row is here too.
    board("rgb30", "Powkiddy RGB30", &["powkiddy,rgb30"], (720, 720), true, true, false),
    board("rgb20sx", "Powkiddy RGB20SX", &["powkiddy,rgb20sx"], (720, 720), true, true, false),
    board("rk2023", "Powkiddy RK2023", &["powkiddy,rk2023"], (640, 480), true, false, false),
    // The RG ARC (`rk3566-anbernic-rg-arc-d.dts`, `-rg-arc-s.dts`, 20261101): the st7701 panel's 480x640 mode with
    // `rotation = <90>` (`panel-sitronix-st7701.c` `rg_arc_mode`, ROCKNIX's 0014 timing patch), no analog sticks (no
    // `adc-joystick`; six face buttons, C and Z are InputPlumber's stick clicks, `anbernic_arc.yaml`), Wi-Fi on SDIO,
    // two TF slots. The D adds touch and an eMMC with Android (the profile is the same); the S has no eMMC.
    board("rg-arc-d", "Anbernic RG ARC-D", &["anbernic,rg-arc-d"], (640, 480), false, true, false),
    board("rg-arc-s", "Anbernic RG ARC-S", &["anbernic,rg-arc-s"], (640, 480), false, true, false),
    // `rk3566-powkiddy-rgb10max3.dts`: `powkiddy,rgb10max3-panel` is 720x1280 (`panel-sitronix-st7703.c`) with
    // `rotation = <270>`, so 1280x720 landscape, painted natively as the Smart Pro (`scaled_layout::logical_size`). Two
    // sticks, Wi-Fi (RTL8723DS), two TF slots, no menu key (InputPlumber's `01-powkiddy.yaml`). Its tree's `model` is
    // "Powkiddy RGB10MAX3" (`RK3566_TREE_MODELS`).
    board("rgb10max3", "Powkiddy RGB10 Max 3", &["powkiddy,rgb10max3"], (1280, 720), true, true, false),
    // ROCKNIX's own tree (`0018-...-add-device-tree-for-powkiddy-rgb2...patch`): `rocknix,generic-dsi` with a 1024x768
    // mode, no rotation; painted natively as the Brick. Two sticks, Wi-Fi, two TF slots (TF-OS and a games slot), no menu
    // key (no `adc-keys-home` in the tree, although InputPlumber gives it the `anbernic_gen1` map).
    board("rgb20-pro", "Powkiddy RGB20 Pro", &["powkiddy,rgb20-pro"], (1024, 768), true, true, false),
    // Not in ROCKNIX's image: AURKNIX's (a ROCKNIX fork, `rk3566-miniloong.dts`, release 20261125). Its tree says
    // `model = "MINILOONG Pocket1"` (`RK3566_TREE_MODELS`) and keeps the Powkiddy X55's `compatible`, so only `model` tells it.
    // The 720x960 panel is turned by sway (`rotation = <270>`, fbcon 3, `transform 270`): pocket-ui sees 960x720, laid out on
    // 1280x960 and reduced by 3:4 as on the dArkOS port. One stick (L3, no R3), F is BTN_MODE (rocknix-joypad), two TF slots.
    board("miniloong", "MiniLoong Pocket 1", &[], (960, 720), true, true, false),
    // The Specific image's default tree (`RK3566_DEFAULT_FDT` in scripts/image/pins-rk3566.sh; the Generic U-Boot does not
    // detect it, so it has a card of its own). `model = "Powkiddy x55"`, lower-case x (`RK3566_TREE_MODELS`). The
    // `powkiddy,x55-panel` (`panel-himax-hx8394.c`) is 720x1280 with `rotation = <270>`: 1280x720 landscape. Two sticks,
    // Wi-Fi (RTL8821CS on `sdmmc1`), two TF slots (`sdmmc0`, `sdmmc2`), no menu key (`01-powkiddy_x55.yaml`). The MiniLoong's
    // tree borrows this `compatible`: `rk3566_board` looks at `model` first, so each keeps its own row.
    board("x55", "Powkiddy X55", &["powkiddy,x55"], (1280, 720), true, true, false),
];

/// Rows whose device tree's `model` is not the name people know them by: (key, `model`). `rk3566_board` finds them by it,
/// and the installers' lists hold it (`rk3566_tree_model`).
pub const RK3566_TREE_MODELS: &[(&str, &str)] = &[("rgb10max3", "Powkiddy RGB10MAX3"), ("miniloong", "MINILOONG Pocket1"), ("x55", "Powkiddy x55")];

/// The device tree's `model` of an RK3566 row: its name, or the one in `RK3566_TREE_MODELS`.
pub fn rk3566_tree_model(b: &H700Board) -> &'static str {
    RK3566_TREE_MODELS.iter().find(|(k, _)| *k == b.key).map_or(b.name, |(_, m)| m)
}

/// A second card slot (TF2) on an RK3566 row: the `rg*` keys (the Anbernics with the RG ARC-D/S, the Powkiddy RGB30, RGB20SX,
/// RGB20 Pro and RGB10 Max 3), as before, the MiniLoong Pocket 1 (`sdmmc2` in its tree, TF2) and the Powkiddy X55 (`sdmmc0`
/// and `sdmmc2`). The RK2023 has one slot.
pub fn rk3566_second_card_slot(b: &H700Board) -> bool {
    b.key.starts_with("rg") || b.key == "miniloong" || b.key == "x55"
}

/// The RK3566 model with this device tree `model` or `compatible` entry: `model` first (the RG353M), as `h700_board` the other way round.
pub fn rk3566_board(model: &str, compatible: &[&str]) -> Option<&'static H700Board> {
    let by_model = RK3566_BOARDS.iter().find(|b| {
        !model.trim().is_empty() && (b.name.eq_ignore_ascii_case(model.trim()) || rk3566_tree_model(b).eq_ignore_ascii_case(model.trim()))
    });
    by_model.or_else(|| {
        compatible.iter().find_map(|c| {
            let c = c.trim().to_ascii_lowercase();
            RK3566_BOARDS.iter().find(|b| b.compatible.contains(&c.as_str()))
        })
    })
}

/// Which key is HOME on an RK3566 board under ROCKNIX's InputPlumber (its `anbernic_gen1` and `powkiddy` maps, 20261101):
/// the F key where there is one (it comes as the InputPlumber keyboard's F1, or `BTN_BACK` without InputPlumber), else the
/// right stick's click, as pocket-ui's dArkOS port does on boards without a menu key. InputPlumber's own Guide on these
/// boards is a copy of SELECT (`pad_linux_decode`'s echo filter drops it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rk3566Home {
    FKey,
    RightStickClick,
}

pub fn rk3566_home(b: &H700Board) -> Rk3566Home {
    match b.key {
        // The Powkiddys: no F key in their trees (`01-powkiddy.yaml`, `01-powkiddy_x55.yaml`, `01-anbernic-gen1.yaml` for
        // the RGB20 Pro without `adc-keys-home`). The RG ARC's F key is `adc-keys-home`'s BTN_BACK (`anbernic_arc.yaml`).
        "rgb30" | "rgb20sx" | "rk2023" | "rgb10max3" | "rgb20-pro" | "x55" => Rk3566Home::RightStickClick,
        _ => Rk3566Home::FKey,
    }
}

/// The handhelds of ROCKNIX's RK3326 images pocket-ui has a profile for (docs/DEVICES.md, "RK3326"), read from ROCKNIX
/// 20261101's trees (the cards' FAT, decompiled). The R36S: `rk3326-gameconsole-r36s.dts` (model "Game Console R36S",
/// compatible `gameconsole,r35s`, `gameconsole,r36s`, pad `r36s_Gamepad` with two sticks, L2/R2 as keys and FN as BTN_MODE),
/// 640x480 on every panel revision (the 2024 panels only need another overlay, the screen size stays); the R35S shares the
/// tree. The others boot from ROCKNIX's image b (untested on hardware): every one has ROCKNIX's ADC pad
/// (`rocknix-singleadc-joypad`, the R36S's) with FN as BTN_MODE (the RGB10X's "-" key), and two card slots. The EE clones'
/// screens differ (rocknix.org: 3.5" 640x480, 4" 720x720 and others; ROCKNIX takes the panel from the stock tree): 640x480 is
/// the common one, and a 720x720 one is laid out by the size sway gives (`scaled_layout::logical_size`). No Wi-Fi chip in
/// any of these trees; a chip that answers (some later boards, a USB dongle) still wins (`system_ctl::AutoHw`).
/// Not here: the RG351V and RG351M, whose 20261101 trees have no pad node (only the volume keys).
pub const RK3326_BOARDS: &[H700Board] = &[
    board("r36s", "Game Console R36S", &["gameconsole,r36s"], (640, 480), true, false, false),
    // `rk3326-batlexp-g350.dts`: 640x480 (generic-dsi), two sticks (`retrogame_joypad`).
    board("g350", "BatleXP G350", &["batlexp,g350"], (640, 480), true, false, false),
    // `rk3326-gameconsole-eeclone.dts`: two sticks (`r36s_Gamepad`); the K36 and other R36S look-alikes.
    board("eeclone", "Generic EE clone", &["gameconsole,eeclone"], (640, 480), true, false, false),
    // `rk3326-powkiddy-rgb20s.dts`: 640x480 (generic-dsi), two sticks (`r36s_Gamepad`).
    board("rgb20s", "Powkiddy RGB20S", &["powkiddy,rgb20s"], (640, 480), true, false, false),
    // `rk3326-powkiddy-rgb10x.dts`: 640x480 (the RK2023's NV3051D panel), one stick (`retrogame_joypad_s1_f2`).
    board("rgb10x", "Powkiddy RGB10X", &["powkiddy,rk3326-rgb10x"], (640, 480), true, false, false),
];

/// The RK3326 model with this device tree `model` or `compatible` entry.
pub fn rk3326_board(model: &str, compatible: &[&str]) -> Option<&'static H700Board> {
    let by_compatible = compatible.iter().find_map(|c| {
        let c = c.trim().to_ascii_lowercase();
        RK3326_BOARDS.iter().find(|b| b.compatible.contains(&c.as_str()))
    });
    by_compatible.or_else(|| RK3326_BOARDS.iter().find(|b| !model.trim().is_empty() && b.name.eq_ignore_ascii_case(model.trim())))
}

/// The Android player (`android_modules.rs`, where this file is `device`): phones and Android handhelds have Wi-Fi, so
/// the words for a handheld without it (`device::no_wifi_chip` on Linux) are never chosen there.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn no_wifi_chip() -> bool {
    false
}

#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub const NEEDS_NETWORK: &str = "Needs a network; this handheld has no Wi-Fi.";

#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn wifi_or<'a>(wifi: &'a str, _none: &'a str) -> &'a str {
    wifi
}

/// Below this much memory (`MemTotal`, KiB) a Pocket counts as a 1 GB board (H700, RK3326, Brick, RG DS Plus, the 1 GB
/// RK3566s): one shows about 0.9 GB, a 2 GB board about 1.9 GB. No swap on any of them.
pub const SMALL_MEMORY_KB: u64 = 1536 << 10;

/// This Pocket's memory in KiB from sysinfo(2) (what `/proc/meminfo` calls `MemTotal`), asked once; None when unknown.
pub fn mem_total_kb() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    static TOTAL: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    return None;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    *TOTAL.get_or_init(|| {
        // SAFETY: a plain C struct of numbers, all zero is a valid value.
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        // SAFETY: sysinfo(2) fills the struct it is given and touches nothing else.
        let ok = unsafe { libc::sysinfo(&mut info) } == 0;
        ok.then(|| info.totalram as u64 * info.mem_unit.max(1) as u64 / 1024).filter(|kb| *kb > 0)
    })
}

/// A Pocket with about 1 GB of memory ([`SMALL_MEMORY_KB`]); unknown: no.
pub fn small_memory() -> bool {
    mem_total_kb().is_some_and(|kb| kb < SMALL_MEMORY_KB)
}

/// The Mobile view's player (Android, this module as `device`): Android cools itself, there is no fan to set
/// (`device::no_fan` on the Linux side).
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn no_fan() -> bool {
    true
}

/// Android's handheld profile (`device::android_profile` on the Linux/handheld side): true on Android.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn android_profile() -> bool {
    true
}

/// The player's pause key by its printed name (`device::pause_key` on the Linux side): BACK on Android handhelds,
/// HOME on Android TV.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn pause_key() -> &'static str {
    if crate::tv_mode::on() { "HOME" } else { "BACK" }
}
