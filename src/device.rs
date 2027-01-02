//! SM8550 Pocket 6 (including TOP-DPAD), Nova and the AYN Odin 2 family are experimental too: see docs/DEVICES.md for their
//! screen-off-only power path and ROCKNIX-owned fan. `POCKETUI_DEVICE=rp6|nova|odin2mini|odin2|odin2portal` selects them.
//!
//! Which handheld pocket-ui runs on (docs/DEVICES.md): the one place that tells the Retroid Pocket Mini V2 (the
//! device pocket-ui is made and tested on) from its SM8250 siblings that run the same ROCKNIX image: the Retroid
//! Pocket 5, the Retroid Pocket Flip 2 and the first Retroid Pocket Mini. Those are **experimental**: nobody on the
//! project has one, so the About page says so and first start says it once.
//!
//! **Where it comes from.** The device tree: `/sys/firmware/devicetree/base/compatible` (NUL-separated, the board's
//! own entry first) and `model`, the name ROCKNIX's quirks are keyed by (`QUIRK_DEVICE` in `rocknix-info` is the
//! model with "/" made "-", and `quirks/devices/<model>/` is the folder). The strings, from ROCKNIX's
//! `projects/ROCKNIX/devices/SM8250/linux/dts/qcom/sm8250-retroidpocket-*.dts` (`next`, 2026-10-26):
//!
//! | Device | `compatible` (first) | `model` |
//! |---|---|---|
//! | Mini V2 | `retroidpocket,rpminiv2` | `Retroid Pocket Mini V2` |
//! | Mini (V1) | `retroidpocket,rpmini` | `Retroid Pocket Mini` |
//! | Pocket 5 | `retroidpocket,rp5` | `Retroid Pocket 5`, `Retroid Pocket 5 Visionox` |
//! | Flip 2 | `retroidpocket,rpflip2` | `Retroid Pocket Flip2`, `Retroid Pocket Flip2 Visionox` |
//!
//! The Visionox variants keep their board's `compatible` and only differ in `model` (and the panel). `HW_DEVICE`
//! in os-release is the platform (`SM8250`) for all four, so it tells nothing apart.
//!
//! **Anything else** (another SM8250 handheld on the same image, a computer, the virtual device): `Device::model`
//! is None, and every caller behaves exactly as before this module existed (the Mini V2's numbers), with nothing
//! said about the device.
//!
//! **H700** (Anbernic RG28XX, RG35XX SP, and the rest of `H700_BOARDS`; ROCKNIX's H700 image): 640x480 / 720x480 /
//! 720x720, no fan, no touch, 1 GB; sticks, Wi-Fi and lid per board (docs/DEVICES.md).
//!
//! **RG DS Plus** (Anbernic, ROCKNIX's RK3566 image, `anbernic,rg-ds-plus` / `Anbernic RG DS Plus`): experimental, two
//! 1024x768 panels (pocket-ui uses the main output), touch on the lower
//! one only, a lid, one stick, no fan, 1 GB, two card slots. The heavy systems stay on ROCKNIX's emulators as on an H700.
//!
//! `POCKETUI_DEVICE` stands in for the device tree (snapshots, tests, the virtual device): a short name (`miniv2`,
//! `mini`, `rp5`, `rp5-visionox`, `flip2`, `flip2-visionox`) or a `model` string.

use std::path::Path;
use std::sync::OnceLock;

pub use crate::device_model::*;

/// Which panel the Pocket 5 or Flip 2 has (ROCKNIX's "Visionox" device trees): the touch axes differ, which the
/// kernel's touch driver handles (`touchscreen-inverted-*` in the device tree), so it is only shown and logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Original,
    Visionox,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// None: an unknown handheld (the generic fallback).
    pub model: Option<Model>,
    pub panel: Panel,
    /// The device tree's `model` as read (empty when there is none), for the log and the report.
    pub reported: String,
    wifi_adapter: Option<String>,
}

/// The Mini V2's screen, landscape: every fallback size before this module was this.
pub const MINI_V2_SCREEN: (u32, u32) = (1240, 1080);

/// A board row's panel diagonal, from assets/data/devices.toml (`crate::devices`).
pub use crate::devices::board_inches;

impl Model {
    /// The models with an enum variant of their own (no board table row, no Brick), in `POCKETUI_DEVICE`'s lookup order. Each
    /// has a row in assets/data/devices.toml with the same key, name, screen and size (`devices::tests`).
    pub const FIXED: [Model; 14] = [
        Model::PocketClassic,
        Model::MiniV2,
        Model::MiniV1,
        Model::Pocket5,
        Model::Flip2,
        Model::Pocket6,
        Model::Nova,
        Model::Odin2,
        Model::Odin2Mini,
        Model::Odin2Portal,
        Model::RgDsPlus,
        Model::RgRotate,
        Model::Rg556,
        Model::RgVitaPro,
    ];

    /// The name people know it by, for the About page and first start (stays English in every language: a name).
    pub fn name(self) -> &'static str {
        match self {
            Model::MiniV2 => "Retroid Pocket Mini V2",
            Model::MiniV1 => "Retroid Pocket Mini V1",
            Model::Pocket5 => "Retroid Pocket 5",
            Model::PocketClassic => "Retroid Pocket Classic",
            Model::Flip2 => "Retroid Pocket Flip 2",
            Model::Pocket6 => "Retroid Pocket 6",
            Model::Nova => "Retroid Pocket Nova",
            Model::Odin2 => "AYN Odin 2",
            Model::Odin2Mini => "AYN Odin 2 Mini",
            Model::Odin2Portal => "AYN Odin 2 Portal",
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => b.name,
            Model::RgDsPlus => "Anbernic RG DS Plus",
            Model::RgRotate => "Anbernic RG Rotate",
            Model::Rg556 => "Anbernic RG556",
            Model::RgVitaPro => "Anbernic RG Vita Pro",
            #[cfg(feature = "brick")] Model::Brick(b) => b.name(),
        }
    }

    /// The panel's diagonal in inches, from the maker's specification (docs/DEVICES.md): with `screen` it gives the
    /// panel's pixels a millimetre, so type can be painted at the same size in mm on every handheld
    /// (`type_scale::density_for`). None where it isn't known for sure (the size stays the design's there).
    pub fn panel_inches(self) -> Option<f32> {
        Some(match self {
            Model::MiniV2 | Model::PocketClassic => 3.92,
            Model::MiniV1 => 3.7,
            Model::Nova => 4.5,
            Model::Pocket5 | Model::Flip2 | Model::Pocket6 => 5.5,
            Model::Odin2 => 6.0,
            Model::Odin2Mini => 5.0,
            Model::Odin2Portal => 7.0,
            // 3.5" IPS at 720x720 (Anbernic's specification; 0.45" smaller than the CubeXX's 3.95" of the same resolution).
            Model::RgRotate => 3.5,
            Model::Rg556 => 5.48,
            // 5.46" at 1920x1080 (Anbernic's specification): 403 px an inch, finer than the RG556's.
            Model::RgVitaPro => 5.46,
            // Each of its two screens: 4.3" at 1024x768 (11.7 px a millimetre, coarser than the Brick: the design's sizes).
            Model::RgDsPlus => 4.3,
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => return board_inches(b.key),
            #[cfg(feature = "brick")] Model::Brick(b) => b.inches(),
        })
    }

    /// The screen as pocket-ui sees it (landscape, after sway's turn): the panel's portrait size the other way round.
    pub fn screen(self) -> (u32, u32) {
        match self {
            Model::MiniV2 | Model::PocketClassic => MINI_V2_SCREEN,
            Model::MiniV1 | Model::Nova => (1280, 960),
            Model::RgDsPlus => (1024, 768),
            Model::RgRotate => (720, 720),
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => b.screen,
            #[cfg(feature = "brick")] Model::Brick(b) => b.screen(),
            // The RG556's panel is 1080x1920 portrait; sway turns it (fbcon=rotate:1, ROCKNIX's 111-sway-init).
            // The RG Vita Pro's likewise: 1080x1920 with `rotation = <270>` in ROCKNIX's tree (`rocknix,generic-dsi`).
            Model::Pocket5 | Model::Flip2 | Model::Pocket6 | Model::Odin2 | Model::Odin2Mini | Model::Odin2Portal | Model::Rg556 | Model::RgVitaPro => (1920, 1080),
        }
    }

    /// Still marked experimental (everything except the Mini V2, the Anbernic H700 handhelds, and the TrimUI Brick;
    /// dArkOS port rows reuse `Model::H700` with `darkos-*` keys and remain experimental).
    pub fn experimental(self) -> bool {
        match self {
            Model::MiniV2 => false,
            Model::H700(b) => b.key.starts_with("darkos-"),
            #[cfg(feature = "brick")]
            Model::Brick(b) => b.experimental(),
            _ => true,
        }
    }

    /// The project has played on it (🎮 in docs/DEVICES.md): the first start doesn't call it untested.
    pub fn played_on(self) -> bool {
        match self {
            Model::MiniV2 | Model::Odin2Mini => true,
            Model::H700(b) => matches!(b.key, "rg35xx-plus" | "rg35xx-sp"),
            // Played on since 02.11. (docs/TRIMUI-BRICK.md): the first start called it untested.
            #[cfg(feature = "brick")]
            Model::Brick(b) => b.played_on(),
            _ => false,
        }
    }

    /// Played on, but a beta (docs/DEVICES.md "beta"): the first start says so instead of "hasn't been tested" (the R36S, a tester's
    /// hand test 20.11.2026 #9). The other RK3326 rows are betas nobody has started yet: their first start says "hasn't been tested".
    pub fn beta(self) -> bool {
        matches!(self, Model::Rk3326(b) if b.key == "r36s")
    }

    /// The Flip 2's hall sensor: `SW_LID` on a `gpio-keys` device (docs/SLEEP.md "Lid"); the RG DS Plus's too, and the RG
    /// Rotate's swivel (`lid_turns_screen`): logind's lid handling is inhibited on all of them.
    pub fn has_lid(self) -> bool {
        match self {
            Model::Flip2 | Model::RgDsPlus | Model::RgRotate => true,
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => b.lid,
            _ => false,
        }
    }

    /// The lid switch is a swivel, not a lid: the RG Rotate's hall sensor (base618's `gpio-keys-system`, "Hall Swivel", 1 =
    /// turned) reports `SW_LID` when the screen is swivelled, a normal way to play. It never sleeps; it turns the panel's
    /// output instead (`Sleep::on_lid`, `display_out::swivel_transform`).
    pub fn lid_turns_screen(self) -> bool {
        self == Model::RgRotate
    }

    /// Two built-in screens, one above the other (the RG DS Plus): the lower one shows the console deck
    /// (`second_screen`), DS games go on both (`hostsys::spans_both_screens`).
    pub fn two_screens(self) -> bool {
        self == Model::RgDsPlus
    }

    /// Systems whose pocket-core cores are too heavy for the chip stay on ROCKNIX's own emulators
    /// (`hostsys::H700_STAYS_ON_ROCKNIX`: N64, Dreamcast): the H700's Cortex-A53, the small Rockchip
    /// handhelds and the RG DS Plus's Cortex-A55. DS has its lighter bundled core; PSP plays in pocket-core here too
    /// (the RK3326 starts it in standalone PPSSPP first, `hostsys::RK3326_STAYS_ON_ROCKNIX`).
    pub fn small_chip(self) -> bool {
        self.is_h700() || self.is_rk3566() || self.is_rk3326() || self == Model::RgDsPlus
    }

    /// The one-screen RK3566 handhelds (`RK3566_BOARDS`): Cortex-A55, no fan; sticks, Wi-Fi and HOME per model.
    pub fn is_rk3566(self) -> bool {
        matches!(self, Model::Rk3566(_))
    }

    /// The handhelds of ROCKNIX's RK3326 images (`RK3326_BOARDS`: the R36S and the image b rows): Cortex-A35, no fan.
    pub fn is_rk3326(self) -> bool {
        matches!(self, Model::Rk3326(_))
    }

    /// The slowest chips, where games keep the full clock in Auto and Battery (`power`), GBA plays on the bundled gpSP
    /// (`h700_gba`) and the native audio keeps the H700's longer ring and PipeWire quantum (`platform::linux_audio`): the
    /// H700's Cortex-A53 (measured) and the RK3326's Cortex-A35 (slower per clock, not measured yet).
    pub fn h700_class(self) -> bool {
        self.is_h700() || self.is_rk3326()
    }

    /// Native game audio at the long 1024-frame PipeWire cycle and the 64 ms ALSA ring (`platform::linux_audio`):
    /// the H700 class, and the RG556 on pocket-ui OS for RG556. Its kernel runs the four Cortex-A55 only for now, and at
    /// a 256 cycle (5.3 ms) the speaker crackled in games (27.11.2026; POCKET_CORE_QUANTUM=1024 helped on the device).
    /// The RG Rotate too, until measured on the device: its T618 plays through the same Unisoc VBC/AGDSP path as the RG556
    /// (base618's hardware.md: a stall when the PCM is first opened), so it starts at the long cycle that held there.
    pub fn large_audio_quantum(self) -> bool {
        self.h700_class() || self == Model::Rg556 || self == Model::RgRotate
    }

    /// PipeWire's quantum is never changed by pocket-ui or pocket-core: the card's 1024 (ROCKNIX sets none on the RG556; the
    /// card's `pipewire.conf.d/10-rg556-quantum.conf` does) on the shelf and in a game, and no
    /// `quantum` restore after a game (`ui_sound`, `platform::linux_audio::game_quantum`). The RG556: its vendor PCM pointer
    /// is coarse, Android plays with periods of 960 x 4, and every change (the shelf's 256, ROCKNIX's 1023-then-1024 restore)
    /// is a candidate for the odd sounds heard at the pause menu and going into and out of a game (27.11.2026).
    pub fn fixed_audio_quantum(self) -> bool {
        self == Model::Rg556
    }


    /// How many analog sticks it has. The board tables only say whether there are any (`H700Board::sticks`); the
    /// models with a single one, always the left, are named here.
    pub fn stick_count(self) -> u8 {
        let sticks = match self {
            Model::PocketClassic | Model::RgRotate => false,
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => b.sticks,
            #[cfg(feature = "brick")]
            Model::Brick(b) => b.sticks(),
            _ => true,
        };
        match self.key() {
            _ if !sticks => 0,
            "rg40xx-v" | "rgb10x" | "miniloong" | "darkos-miniloong" | "rgdsplus" => 1,
            _ => 2,
        }
    }

    /// The short names `POCKETUI_DEVICE` takes (and the model slug for anonymous usage counts).
    pub fn key(self) -> &'static str {
        match self {
            Model::MiniV2 => "miniv2",
            Model::MiniV1 => "mini",
            Model::Pocket5 => "rp5",
            Model::PocketClassic => "rp-classic",
            Model::Flip2 => "flip2",
            Model::Pocket6 => "rp6",
            Model::Nova => "nova",
            Model::Odin2 => "odin2",
            Model::Odin2Mini => "odin2mini",
            Model::Odin2Portal => "odin2portal",
            Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b) => b.key,
            Model::RgDsPlus => "rgdsplus",
            Model::RgRotate => "rgrotate",
            Model::Rg556 => "rg556",
            Model::RgVitaPro => "rg-vita-pro",
            #[cfg(feature = "brick")] Model::Brick(b) => b.key(),
        }
    }
}

impl Device {
    /// Volume presses of at most about 3 dB (`system_ctl::volume_step`) instead of 5 %: the RG556 on pocket-ui OS for RG556,
    /// whose speaker reached a comfortable level low on the curve, where 5 % jumps by many dB.
    /// The low-battery guard's levels (`low_battery::limits_for`): warn at 10 % and switch off at 5 % on the RG Rotate
    /// (1900 mAh), 5 % and 2 % on every other handheld.
    pub fn battery_limits(&self) -> crate::low_battery::Limits {
        crate::low_battery::limits_for(self.model)
    }

    pub fn fine_volume_steps(&self) -> bool {
        self.model == Some(Model::Rg556)
    }

    /// ROCKNIX SM8550 disables suspend and owns its userspace fan loop. True on the TrimUI
    /// handhelds too (a host's card owns sleep there); their own card has a real sleep all the same, which `sleep.rs` lets
    /// through (`Sleep::never_suspends`, `sleep_settings::brick_choice`, docs/TRIMUI-BRICK-SLEEP.md).
    /// Nor the RG556: our 6.18 kernel has no suspend for its chip yet, and on the bootloader's picture (simpledrm) there is
    /// no backlight, so the screen goes dark through sway (`output * power off`: simpledrm clears the picture to black).
    /// Nor the RG Rotate (alpha): suspend and resume on beebono's 7.1 kernel are not proven on the device yet
    /// (release gate B6), so the power button and idle turn only the screen off, as on the RG556.
    #[cfg(not(feature = "brick"))]
    pub fn screen_off_only(&self) -> bool {
        self.is_sm8550() || self.model == Some(Model::Rg556) || self.model == Some(Model::RgRotate)
    }

    #[cfg(feature = "brick")]
    pub fn screen_off_only(&self) -> bool {
        self.is_sm8550() || self.model == Some(Model::Rg556) || self.model == Some(Model::RgRotate) || { #[cfg(feature = "brick")] { matches!(self.model, Some(Model::Brick(_))) } #[cfg(not(feature = "brick"))] { false } }
    }

    /// The Snapdragon 8 Gen 2 handhelds (Adreno 740).
    pub fn is_sm8550(&self) -> bool {
        matches!(self.model, Some(Model::Pocket6 | Model::Nova | Model::Odin2 | Model::Odin2Mini | Model::Odin2Portal))
    }

    /// The Snapdragon handhelds (SM8250 and SM8550): fast enough to decode H.265 above 720p in software.
    pub fn decodes_large_hevc(&self) -> bool {
        self.is_sm8550() || matches!(self.model, Some(Model::MiniV1 | Model::MiniV2 | Model::Pocket5 | Model::Flip2))
    }

    /// Fan control belongs to ROCKNIX, independently of hardware suspend support.
    pub fn rocknix_fan(&self) -> bool {
        self.is_sm8550() || self.model == Some(Model::PocketClassic)
    }


    /// A fan the system can run. None on the H700 handhelds and the RG DS Plus, nor on the RG Vita Pro (no fan node in ROCKNIX's
    /// RK3576 tree): the fan page says so instead of offering a fan.
    #[cfg(not(feature = "brick"))]
    pub fn has_fan(&self) -> bool {
        !self.model.is_some_and(|m| m.small_chip() || m == Model::RgRotate || m == Model::RgVitaPro)
    }

    #[cfg(feature = "brick")]
    pub fn has_fan(&self) -> bool {
        !self.model.is_some_and(|m| m.small_chip() || m == Model::RgRotate || m == Model::RgVitaPro || { #[cfg(feature = "brick")] { matches!(m, Model::Brick(b) if !b.has_fan()) } #[cfg(not(feature = "brick"))] { false } })
    }

    /// A touch screen. None on the H700 handhelds (the kernel has no touch driver there) and the R36S (no touch panel).
    #[cfg(not(feature = "brick"))]
    pub fn has_touch(&self) -> bool {
        !self.model.is_some_and(|m| m.is_h700() || m.is_rk3326())
    }

    #[cfg(feature = "brick")]
    pub fn has_touch(&self) -> bool {
        !self.model.is_some_and(|m| m.is_h700() || m.is_rk3326() || { #[cfg(feature = "brick")] { matches!(m, Model::Brick(_)) } #[cfg(not(feature = "brick"))] { false } })
    }

    /// A second card slot, for a games card ROCKNIX reads by itself: every H700 handheld has one (TF2; every H700 device
    /// tree in ROCKNIX's image has `mmc@4020000` and `mmc@4022000`, both with `cd-gpios`), and the RG DS Plus (two TF
    /// slots), the RK3326 rows (TF1 for the system, TF2 for games: each tree has two card controllers with card detect) and
    /// the RK3566 rows with TF2 (`rk3566_second_card_slot`: the `rg*` rows, the MiniLoong Pocket 1, the X55), and the RG Vita Pro
    /// (`sdmmc` and `sdio`, both TF slots with card detect in ROCKNIX's tree). The SM8250 and SM8550 trees have one card slot (`sdhc_2`).
    pub fn has_second_card_slot(&self) -> bool {
        self.model.is_some_and(|m| m.is_h700() || m.is_rk3326() || m == Model::RgDsPlus || m == Model::RgVitaPro || matches!(m, Model::Rk3566(b) if crate::device_model::rk3566_second_card_slot(b)))
    }

    /// Whether this Linux handheld has external HDMI or USB-C DisplayPort video output for Auto-Dock TV mode.
    /// False on the TrimUI Brick / Smart Pro, dArkOS port, RK3326 boards, Retroid Pocket Classic, and RG DS Plus.
    pub fn offers_dock_mode(&self) -> bool {
        #[cfg(feature = "brick")]
        if matches!(self.model, Some(Model::Brick(_))) || darkos_port() {
            return false;
        }
        !self.model.is_some_and(|m| m.is_rk3326() || matches!(m, Model::PocketClassic | Model::RgDsPlus))
    }

    /// The card's games folder shows up on Windows and macOS as it is: the TrimUI Brick's own FAT card. On the ROCKNIX
    /// handhelds the card's STORAGE part is ext4, which a computer can't read (and Windows offers to format it).
    pub fn card_reads_in_computer(&self) -> bool {
        #[cfg(feature = "brick")]
        { matches!(self.model, Some(Model::Brick(_))) }
        #[cfg(not(feature = "brick"))]
        { false }
    }

    /// Analog sticks, per board on the H700 and Rockchip handhelds.
    #[cfg(not(feature = "brick"))]
    pub fn has_sticks(&self) -> bool {
        !self.model.is_some_and(|m| m == Model::PocketClassic || m == Model::RgRotate) && !matches!(self.model, Some(Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b)) if !b.sticks)
    }

    #[cfg(feature = "brick")]
    pub fn has_sticks(&self) -> bool {
        !self.model.is_some_and(|m| m == Model::PocketClassic || m == Model::RgRotate) && !{ #[cfg(feature = "brick")] { matches!(self.model, Some(Model::Brick(b)) if !b.sticks()) } #[cfg(not(feature = "brick"))] { false } } && !matches!(self.model, Some(Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b)) if !b.sticks)
    }

    /// `Model::stick_count`; an unknown handheld counts as one with two.
    pub fn stick_count(&self) -> u8 {
        self.model.map_or(2, Model::stick_count)
    }

    /// The R36S family has a status LED. Its sticks have no rings for the ROCKNIX stick-light controls.
    pub fn offers_stick_lights(&self) -> bool {
        self.has_sticks() && !self.model.is_some_and(Model::is_rk3326)
    }

    /// Android next to ROCKNIX, reached through the bootloader's Switch boot mode (Retroid, AYN): the power menu's Restart to
    /// boot menu and its "To start Android" note. Not on the Anbernic H700 and Rockchip boards (R36S hand test 20.11.2026
    /// #15a: the RK3326's syscon reboot-mode knows "bootloader", and the menu offered Android there), nor on the Brick.
    pub fn android_beside(&self) -> bool {
        !matches!(self.model, Some(Model::H700(_) | Model::Rk3566(_) | Model::Rk3326(_) | Model::RgRotate | Model::Rg556 | Model::RgVitaPro))
            && !{ #[cfg(feature = "brick")] { matches!(self.model, Some(Model::Brick(_))) } #[cfg(not(feature = "brick"))] { false } }
    }

    /// The boards on which pocket-ui can use a USB adapter in place of built-in Wi-Fi.
    pub(crate) fn needs_wifi_adapter(&self) -> bool {
        matches!(self.model, Some(Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b)) if !b.wifi)
            && !darkos_port() && !android_profile()
    }

    /// Wi-Fi built into this board or an adapter found when pocket-ui started.
    pub fn has_wifi(&self) -> bool {
        if matches!(self.model, Some(Model::H700(b) | Model::Rk3566(b) | Model::Rk3326(b)) if !b.wifi) {
            return self.wifi_adapter.is_some();
        }
        #[cfg(feature = "brick")]
        if matches!(self.model, Some(Model::Brick(_))) {
            return crate::brick_profile::standalone();
        }
        true
    }

    pub(crate) fn wifi_adapter_missing_at_start(&self) -> bool {
        self.needs_wifi_adapter() && self.wifi_adapter.is_none()
    }

    pub(crate) fn wifi_adapter(&self) -> Option<&str> {
        self.wifi_adapter.as_deref()
    }

    fn with_wifi_adapter(mut self, class: Option<&Path>) -> Self {
        if self.needs_wifi_adapter() {
            self.wifi_adapter = class.and_then(crate::wifi::interface_in);
        }
        self
    }

    /// Whether the Wi-Fi page needs to explain a missing adapter or one found after startup.
    /// An adapter already available for this session uses the ordinary Wi-Fi controls.
    pub(crate) fn wifi_adapter_notice(&self) -> Option<&'static str> {
        if !self.needs_wifi_adapter() {
            return None;
        }
        self.wifi_adapter_notice_in(crate::wifi::net_class().as_deref())
    }

    fn wifi_adapter_notice_in(&self, class: Option<&Path>) -> Option<&'static str> {
        if self.wifi_adapter().zip(class).is_some_and(|(iface, net)| net.join(iface).exists()) {
            return None;
        }
        if class.and_then(crate::wifi::interface_in).is_some() {
            Some("Wi-Fi adapter found. Restart to use it.")
        } else {
            Some("Plug in a Wi-Fi adapter and restart")
        }
    }

    /// Memory in MB where the device is known to have less than the Mini V2's (1 GB on the H700 and the RG DS Plus, no swap).
    #[cfg(not(feature = "brick"))]
    pub fn ram_mb(&self) -> Option<u32> {
        self.model.filter(|m| m.small_chip()).map(|_| 1024)
    }

    #[cfg(feature = "brick")]
    pub fn ram_mb(&self) -> Option<u32> {
        self.model.filter(|m| m.small_chip() || { #[cfg(feature = "brick")] { matches!(m, Model::Brick(_)) } #[cfg(not(feature = "brick"))] { false } }).map(|_| 1024)
    }

    /// Printed face letters on AYN's product images; saved menu choices still win.
    pub fn menu_layout(&self) -> crate::button_layout::ButtonLayout {
        use crate::button_layout::ButtonLayout;
        match self.model {
            Some(Model::Odin2Mini | Model::Odin2Portal) => ButtonLayout::Xbox,
            _ => ButtonLayout::Nintendo,
        }
    }

    /// Settings → Controls → Buttons → Button symbols when unset (`button_prompts`): Xbox-style caps on
    /// Retroid's and AYN's handhelds, plain letters on Anbernic's and anything unknown. A saved choice wins.
    pub fn prompt_style(&self) -> crate::button_prompts::PromptStyle {
        use crate::button_prompts::PromptStyle;
        match self.model {
            Some(Model::H700(_) | Model::Rk3566(_) | Model::Rk3326(_) | Model::RgDsPlus | Model::RgRotate | Model::Rg556 | Model::RgVitaPro) | None => PromptStyle::Nintendo,
            Some(_) => PromptStyle::Xbox,
        }
    }

    /// Touch ranges if evdev has none. The kernel already applies DT axis inversions.
    pub fn panel_size(&self) -> (u32, u32) {
        match self.model {
            // Landscape like the screen: the Goodix's `touchscreen-size` is 1024x768 (the lower panel's).
            Some(Model::Nova) => (1280, 960),
            Some(Model::RgDsPlus) => (1024, 768),
            _ => {
                let (w, h) = self.screen();
                (h, w)
            }
        }
    }

    /// An unknown handheld.
    pub fn unknown(reported: &str) -> Device {
        Device { model: None, panel: Panel::Original, reported: reported.to_string(), wifi_adapter: None }
    }

    /// Experimental: one of the Mini V2's siblings (an unknown device is not called anything).
    pub fn experimental(&self) -> bool {
        self.model.is_some_and(Model::experimental)
    }

    /// The screen's landscape size where no window says it (fallbacks, previews): the Mini V2's when unknown.
    pub fn screen(&self) -> (u32, u32) {
        self.model.map_or(MINI_V2_SCREEN, Model::screen)
    }

    pub fn has_lid(&self) -> bool {
        self.model.is_some_and(Model::has_lid)
    }

    pub fn lid_turns_screen(&self) -> bool {
        self.model.is_some_and(Model::lid_turns_screen)
    }

    /// A real clamshell lid (Flip 2, RG DS Plus, RG35XX SP, RG34XX SP): closing it sleeps, opening it is someone there.
    /// Not the RG Rotate's swivel, which is played turned (`lid_turns_screen`).
    pub fn clamshell_lid(&self) -> bool {
        self.has_lid() && !self.lid_turns_screen()
    }

    /// Settings › System › About's Device row: "Retroid Pocket 5 (experimental)". None on supported
    /// non-experimental models (Mini V2, Anbernic H700, TrimUI Brick) and on an unknown device,
    /// whose About page stays as it was.
    pub fn about_line(&self) -> Option<String> {
        self.model.filter(|m| m.experimental()).map(|m| format!("{} (experimental)", m.name()))
    }

    /// The handheld's name for About in the `brick` build: its model; the TrimUI Brick where nothing says (a computer), and no
    /// name for an unknown handheld on a host that isn't a TrimUI's (BaseOS, PaperPlaneOS, dArkOS).
    #[cfg(feature = "brick")]
    pub fn name_or_brick(&self) -> Option<&'static str> {
        let other = || crate::card_host::here() || crate::darkos::host();
        self.model.map(Model::name).or_else(|| (!other()).then(|| crate::brick_profile::Board::Brick.name()))
    }

    /// The lowest running PWM Smooth fan starts from (`fan_curve`, docs/FAN-CURVE.md): the Mini V2's measured 40
    /// there and on an unknown device (today's behaviour); on the experimental ones the kernel's own lowest cooling
    /// level, 51, which ROCKNIX runs every one of these fans at: the same fan driver and cooling device tree, but a
    /// different fan in a different case, never measured below that.
    pub fn fan_min_run(&self) -> u8 {
        if self.experimental() {
            crate::fan_curve::START_PWM
        } else {
            crate::fan_curve::MIN_RUN_PWM
        }
    }

    /// One line for the log at start.
    pub fn log_line(&self) -> String {
        let reported = if self.reported.is_empty() { "no device tree model".to_string() } else { format!("\"{}\"", self.reported) };
        match self.model {
            Some(m) if m.experimental() => format!("device: {} ({reported}), experimental", m.name()),
            Some(m) => format!("device: {} ({reported})", m.name()),
            None => format!("device: unknown ({reported}), generic"),
        }
    }
}

/// The device from the device tree's `model` and `compatible` (`compatible` as read: NUL-separated). The board's
/// `compatible` decides; `model` alone when there is no `compatible`.
pub fn identify(model: &str, compatible: &[u8]) -> Device {
    let model = model.trim_end_matches('\0').trim();
    let by_compatible = compatible
        .split(|b| *b == 0)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .find_map(|c| match c.trim() {
            "retroidpocket,rpminiv2" => Some(Model::MiniV2),
            "retroidpocket,rpmini" => Some(Model::MiniV1),
            "retroidpocket,rp5" => Some(Model::Pocket5),
            "retroid,pocket-classic" => Some(Model::PocketClassic),
            "retroidpocket,rpflip2" => Some(Model::Flip2),
            "retroidpocket,rp6" => Some(Model::Pocket6),
            "retroidpocket,rpnova" => Some(Model::Nova),
            "ayn,odin2" => Some(Model::Odin2),
            "ayn,odin2mini" => Some(Model::Odin2Mini),
            "ayn,odin2portal" => Some(Model::Odin2Portal),
            "anbernic,rg-ds-plus" => Some(Model::RgDsPlus),
            // ROCKNIX's `rk3576-anbernic-rg-vita-pro.dts`: model "Anbernic RG Vita Pro".
            "anbernic,rg-vita-pro" => Some(Model::RgVitaPro),
            _ => None,
        })
        .or_else(|| {
            let names: Vec<&str> = compatible.split(|b| *b == 0).filter_map(|c| std::str::from_utf8(c).ok()).collect();
            // The RG353M carries the RG353P's tree with only `model` changed: `model` first there.
            rk3566_board(model, &names).map(Model::Rk3566).or_else(|| h700_board("", &names).map(Model::H700)).or_else(|| rk3326_board("", &names).map(Model::Rk3326))
        });
    let found = by_compatible.or(match model.strip_suffix(" Visionox").unwrap_or(model) {
        "Retroid Pocket Mini V2" => Some(Model::MiniV2),
        "Retroid Pocket Mini" => Some(Model::MiniV1),
        "Retroid Pocket 5" => Some(Model::Pocket5),
        "Retroid Pocket Classic" | "Retroid Pocket Classic Rev Q" | "Retroid Pocket Classic 6 Rev Q" => Some(Model::PocketClassic),
        "Retroid Pocket Flip2" => Some(Model::Flip2),
        "Retroid Pocket 6" | "Retroid Pocket 6 TOP-DPAD" => Some(Model::Pocket6),
        "Retroid Pocket Nova" => Some(Model::Nova),
        "AYN Odin 2" => Some(Model::Odin2),
        "AYN Odin 2 Mini" => Some(Model::Odin2Mini),
        "AYN Odin 2 Portal" => Some(Model::Odin2Portal),
        "Anbernic RG DS Plus" => Some(Model::RgDsPlus),
        // base618's `ums512-rg-rotate.dts`: its `compatible` is only the SoC's (`sprd,ums512-1h10`), so `model` tells it.
        "Anbernic RG Rotate" => Some(Model::RgRotate),
        // A device tree of our own for the RG556, once there is one (today: the stock one, `rg556_on_stock_tree`).
        "Anbernic RG556" => Some(Model::Rg556),
        "Anbernic RG Vita Pro" => Some(Model::RgVitaPro),
        other => h700_board(other, &[]).map(Model::H700).or_else(|| rk3566_board(other, &[]).map(Model::Rk3566)).or_else(|| rk3326_board(other, &[]).map(Model::Rk3326)),
    });
    let panel = if model.ends_with(" Visionox") { Panel::Visionox } else { Panel::Original };
    Device { model: found, panel, reported: model.to_string(), wifi_adapter: None }
}

/// `POCKETUI_DEVICE`'s value: a short name or a `model` string.
pub fn from_override(v: &str) -> Device {
    let v = v.trim(); #[cfg(feature = "brick")] if let Some(b) = crate::brick_profile::Board::by_key(v) { return Device { model: Some(Model::Brick(b)), panel: Panel::Original, reported: format!("{v} (POCKETUI_DEVICE)"), wifi_adapter: None }; } #[cfg(feature = "brick")] if let Some(b) = crate::darkos::board_by_key(v) { return Device { model: Some(Model::H700(b)), panel: Panel::Original, reported: format!("{} (dArkOS)", b.name), wifi_adapter: None }; }
    let lower = v.to_ascii_lowercase();
    let (key, panel) = match lower.strip_suffix("-visionox") {
        Some(k) => (k, Panel::Visionox),
        None => (lower.as_str(), Panel::Original),
    };
    // PaperPlaneOS writes these two without the hyphen.
    let key = match key {
        "rg40xxh" => "rg40xx-h",
        "rg40xxv" => "rg40xx-v",
        k => k,
    };
    match Model::FIXED
        .into_iter()
        .chain(H700_BOARDS.iter().map(Model::H700))
        .chain(RK3566_BOARDS.iter().map(Model::Rk3566))
        .chain(RK3326_BOARDS.iter().map(Model::Rk3326))
        .find(|m| m.key() == key)
    {
        Some(m) => Device {
            model: Some(m),
            panel,
            reported: format!("{v} (POCKETUI_DEVICE)"),
            wifi_adapter: None,
        },
        None => identify(v, b""),
    }
}

/// The device tree below `root` (`/` on the device).
pub fn read(root: &Path) -> Device {
    let base = root.join("sys/firmware/devicetree/base"); #[cfg(feature = "brick")] if crate::brick_profile::detected(root) { let b = crate::brick_profile::board_at(root); return Device { model: Some(Model::Brick(b)), panel: Panel::Original, reported: b.reported().to_string(), wifi_adapter: None }; }
    let model = std::fs::read_to_string(base.join("model")).unwrap_or_default();
    let compatible = std::fs::read(base.join("compatible")).unwrap_or_default();
    let dev = identify(&model, &compatible);
    if dev.model.is_none() && rg556_on_stock_tree(&model, &compatible, &base) {
        return Device { model: Some(Model::Rg556), panel: Panel::Original, reported: model.trim_end_matches('\0').trim().to_string(), wifi_adapter: None };
    }
    dev
}

/// The panel node only the RG556's overlay has among the stock overlays of Anbernic's T820 handhelds (`dtbo` 1.11, overlay 2;
/// the RG Cube's, RG406H's and others' name other panels).
pub const RG556_PANEL_NODE: &str = "lcds/lcd_ch13721b_gvo548_truly_mipi_fhd";

/// pocket-ui OS for RG556 starts on the stock device tree (Anbernic's bootloader merges its overlay 2 into the vendor tree).
/// `model` and `compatible` only name the chip or the board family, never the handheld: the vendor tree says "Spreadtrum
/// UMS9620 SoC" / `sprd,ums9620`, overlay 2's root says "Spreadtrum UMS9620 2H10 Board" / `sprd,ums9620-2h10` (whether the
/// bootloader copies those over is not known yet; an offline `fdtoverlay` merge keeps the vendor's), shared by every T820
/// handheld of Anbernic's. The RG556's panel node tells it apart (`RG556_PANEL_NODE`).
pub fn rg556_on_stock_tree(model: &str, compatible: &[u8], base: &Path) -> bool {
    let ums9620 = model.trim_end_matches('\0').trim().starts_with("Spreadtrum UMS9620")
        || compatible.split(|b| *b == 0).any(|c| c == b"sprd,ums9620-2h10" || c == b"sprd,ums9620");
    ums9620 && base.join(RG556_PANEL_NODE).is_dir()
}

/// ROCKNIX owns cooling on SM8550 and SM4450, including boards without a UI profile.
#[cfg(not(feature = "brick"))]
pub fn rocknix_cooling(root: &Path) -> bool {
    (root == Path::new("/") && current().rocknix_fan())
        || std::fs::read(root.join("sys/firmware/devicetree/base/compatible")).is_ok_and(|b| b.split(|v| *v == 0).any(|c| c == b"qcom,sm8550" || c == b"qcom,sm4450"))
        || std::fs::read_to_string(root.join("etc/os-release")).is_ok_and(|s| s.lines().any(|l| l.starts_with("HW_DEVICE=") && (l.contains("SM8550") || l.contains("SM4450"))))
}

#[cfg(feature = "brick")]
pub fn rocknix_cooling(root: &Path) -> bool {
    (root == Path::new("/") && current().rocknix_fan())
        || std::fs::read(root.join("sys/firmware/devicetree/base/compatible")).is_ok_and(|b| b.split(|v| *v == 0).any(|c| c == b"qcom,sm8550" || c == b"qcom,sm4450"))
        || std::fs::read_to_string(root.join("etc/os-release")).is_ok_and(|s| s.lines().any(|l| l.starts_with("HW_DEVICE=") && (l.contains("SM8550") || l.contains("SM4450"))))
}

/// The platform's suspend-off policy, independent of who controls its fan.
/// SM4450 retains hardware suspend while SM8550 only turns the screen off.
pub fn rocknix_screen_off_only(root: &Path) -> bool {
    (root == Path::new("/") && current().screen_off_only())
        || std::fs::read(root.join("sys/firmware/devicetree/base/compatible")).is_ok_and(|b| b.split(|v| *v == 0).any(|c| c == b"qcom,sm8550"))
        || std::fs::read_to_string(root.join("etc/os-release")).is_ok_and(|s| s.lines().any(|l| l.starts_with("HW_DEVICE=") && l.contains("SM8550")))
}

static DEVICE: OnceLock<Device> = OnceLock::new();

/// No Wi-Fi chip on this handheld (the RG28XX, the RG35XX 2024, the R36S: `Device::has_wifi`). A page that needs a
/// network says so (`NEEDS_NETWORK`) or names the way without one, never "Connect to Wi-Fi" (tests/no_wifi_walk.rs).
pub fn no_wifi_chip() -> bool {
    // The dArkOS port: dArkOS's own Wi-Fi counts when the kernel shows one (`darkos::wifi_here`).
    !current().has_wifi() && !{ #[cfg(feature = "brick")] { crate::darkos::wifi_here() } #[cfg(not(feature = "brick"))] { false } }
}

/// No Wi-Fi ways in of pocket-ui's own (its Wi-Fi page, Send from your phone, file sharing): no chip, or the dArkOS port, whose
/// Wi-Fi is dArkOS's and whose games folders are read only. What Add games and the Tour say about getting games in follows this,
/// not `no_wifi_chip`.
pub fn no_own_wifi() -> bool {
    !current().has_wifi()
}

/// What a page that needs a network says on a handheld without Wi-Fi.
pub const NEEDS_NETWORK: &str = "Needs a network; this handheld has no Wi-Fi.";

/// `wifi` where the handheld has Wi-Fi, `none` where it has none (`no_wifi_chip`).
pub fn wifi_or<'a>(wifi: &'a str, none: &'a str) -> &'a str {
    if no_wifi_chip() { none } else { wifi }
}

/// This device and its Wi-Fi capability, read once at startup.
pub fn current() -> &'static Device {
    DEVICE.get_or_init(|| {
        let d = match std::env::var("POCKETUI_DEVICE") {
            Ok(v) if !v.trim().is_empty() => from_override(&v),
            _ => read(Path::new("/")),
        };
        d.with_wifi_adapter(crate::wifi::net_class().as_deref())
    })
}

/// `--snapshot <state>:device=<name>`: the state without its device, and the device (`from_override`'s names), so the
/// snapshot suite paints what an experimental device shows (tests/i18n-states.txt).
pub fn snapshot_state(state: &str) -> (&str, Option<Device>) {
    match state.split_once(":device=") {
        Some((rest, name)) => (rest, Some(from_override(name))),
        None => (state, None),
    }
}

/// Android's handheld view (android/handheld): on Android, and on Linux for the tests and snapshots with
/// `POCKETUI_ANDROID_PROFILE=1` (tests/nav_explorer.rs walks the pages as the Odin's Android shows them).
pub fn android_profile() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(all(target_os = "android", feature = "handheld")) || *ON.get_or_init(|| std::env::var_os(ANDROID_PROFILE_ENV).is_some_and(|v| v == "1"))
}

/// No fan of ours to set: the small chips (H700, Rockchip, R36S, RG DS), the Brick, and Android, whose own system cools it.
/// Settings and the pause menu then name no fan (`i18n::FANLESS_NAMES`, `perf_fan_page::rows`).
pub fn no_fan() -> bool {
    !current().has_fan() || android_profile() || cfg!(target_os = "android")
}

/// The variable that puts the Linux build in Android's profile ([`android_profile`]).
pub const ANDROID_PROFILE_ENV: &str = "POCKETUI_ANDROID_PROFILE";

/// Android's handheld view has a second display now (a dual-screen handheld, `second_display`): its Lower screen row shows.
static ANDROID_SECOND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether Android's handheld view has a second display now.
pub fn android_second_display() -> bool {
    ANDROID_SECOND.load(std::sync::atomic::Ordering::Relaxed)
}

/// Android's handheld view found a second display, or it went.
pub fn set_android_second_display(found: bool) {
    ANDROID_SECOND.store(found, std::sync::atomic::Ordering::Relaxed);
}

/// What Android's handheld view (android/handheld) leaves to Android or doesn't have: the radios (Wi-Fi, Bluetooth, remote
/// access), sleep and power, the fan, the LEDs and the motor, the clock, the card and its backup, and
/// the services of a Linux handheld (Syncthing, Tailscale, the web share, PC streaming, tools), the screen's own colour,
/// EmulationStation's gamelists, the backup to the card and the button test (it reads Linux's input devices).
pub const ANDROID_HIDES: &[&str] = &["leds", "haptics", "sync", "tailscale", "tools", "perf_fan", "radios", "time", "sleep",
    // Updates stays (since 0.5.0-android.9): its look and install are Android's own list and installer (`app_update_hint`).
    // Storage (SD-card sizes and clean-ups) stays on Linux; Android exposes Hidden games directly under Settings › Games.
    // Web companion stays (0.12): the server is the shared library's, it listens on the Wi-Fi's address at port 8080 there
    // (`web::PORT`, `web::net::plan`) and every browser pairs with a code.
    "storage", "pc_streaming", "night_light", "screen_colour", "battery", "gamelist", "backup", "test_buttons",
    // Report a problem stays (0.8.3): Android's handheld view shares or copies the report as the Mobile view does (`app_report`).
    // What only pocket-core's pause menu and overlay have: the Android player's menu has Zoom always, one Save & quit, its own
    // Over the game (Off/FPS, Options in the game, kept with its picture choices: no default here), no Pixel Path line and no run-ahead.
    // Screenshots stays (29.11.2026): the player's Screenshot saves into the folder this view reads (`POCKETUI_SCREENSHOTS`). Console boot screen stays: the player
    // reads it from this view's settings and the BIOS from its private folder (`boot_screen`, `document_library::player_bios`).
    "zoom_pause", "over_game", "remember_quit", "quit_without_saving", "pixel_path", "pixel_path_live", "run_ahead",
    // The photo moment over the game is pocket-core's GL overlay (`album_eject`): Photos of big moments has no Also in play there.
    "moment_in_play",
    // Lower screen: the RG DS Plus's second panel under Linux; on Android only while Android has a second display
    // (`hides_in`, `android_second_display`, `second_display`).
    "lower_screen",
    // Cartridge mode: one storage, no second card, and Android powers itself off (`cartridge`).
    "cartridge",
    // Rows that did nothing on Android (0.8.3, nothing visible may do nothing): On start (and its Tour card `last_game`) is the
    // Linux start's alone (`start_game_at_start`); Controller setup's layouts are read by no Android menu or player and the view
    // has no controller list (`app_controllers`); Kids mode has no lock in Android's player (docs/user/kids-mode.md), so a
    // mode switched on before is turned off at start (`App::kids_load`).
    "on_start", "last_game", "controllers", "kids",
    // Linux SD-card separate saves folder importer: Android uses Settings › System › Save backup (ZIP) and pocket-ui saves/.
    "import_saves",
    // Moving from another card copies between mounted cards and drives (`sd_import`): Android reads the folders a player
    // picks where they are, through its own folder access, and keeps saves with Save backup.
    "card_import",
    // Cabinet TV live demo runs a second Linux pocket-core process (`showcase`): Android's player is a separate Activity.
    "tv_plays_game",
    // Pocket TV live gameplay demos run a second Linux pocket-core process (`showcase`): Android uses the CRT slideshow.
    "pocket_tv_live",
    // In-game Manual & notes reader (`app_game_table`): Android's player pause menu has no Manual & notes page.
    "game_table",
    // Settings › System › Clock (24 or 12 hours): Android's handheld view writes the time as Android's own 12/24-hour
    // setting says (`phone_corner`), so a row of ours would be a second switch for the same thing.
    "clock_format",
    // Settings › System › Add-ons: Pocket Media is part of the app there (`android_pocket_media`), nothing to download.
    "addons"];

/// What only Android's handheld view has: System → Home app, Android extras, Save backup, Artwork storage, Run in
/// background and Licences, Games → Hidden games and Ports & apps (a Linux handheld keeps its artwork on the games card
/// already, `media_place`). Each is documented in docs/PLATFORMS.md (the parity ledger in `android_video_tests` checks).
pub const ANDROID_ONLY: &[&str] = &["android_games", "android_hidden_games", "android_home", "android_extras", "android_saves", "android_media", "android_pocket_media", "android_background", "android_licences"];

pub use crate::option_table::{game_setting_out_in, ANDROID_PLAYER_SETTINGS};

/// Settings pages and feature cards a device lacks, by key: the one list behind the Settings rows (`app_settings_groups`)
/// and the Tour / first-start cards (`features::available`). `leds` is the lights around the sticks; the rest are what
pub fn hides(key: &str, sticks: bool, nextui_owned: bool) -> bool {
    // On a TV also Android's Home app and Run in background (`tv_mode::TV_HIDES`).
    if crate::tv_mode::on() && crate::tv_mode::TV_HIDES.contains(&key) {
        return true;
    }
    hides_in(key, sticks, nextui_owned, android_profile())
}

/// [`hides`] with Android's profile given.
pub fn hides_in(key: &str, sticks: bool, nextui_owned: bool, android: bool) -> bool {
    hides_with(key, sticks, nextui_owned, android, android_second_display())
}

/// [`hides_in`] with explicit secondary-display availability (pure, race-free for tests).
pub fn hides_with(key: &str, sticks: bool, nextui_owned: bool, android: bool, second_display: bool) -> bool {
    // Game rumble: Android's player rumbles with the controller's or the handheld's own vibrator (`Rumble.java`), so the switch
    // stays there; everywhere else it goes with Haptics (a dArkOS handheld without a motor, NextUI's card).
    let key = match key {
        "game_rumble" if android => return false,
        "game_rumble" => "haptics",
        k => k,
    };
    // The dArkOS and BaseOS hosts leave out rows they do not wire yet (`darkos::LEAVES_OUT`, `baseos::LEAVES_OUT`).
    #[cfg(feature = "brick")]
    if crate::darkos::hides(key) || crate::baseos::hides(key) || crate::paperplane::hides(key) {
        return true;
    }
    // Bluetooth and Remote access are radios everywhere else (Wi-Fi's page, the same rule); only dArkOS tells them apart.
    let key = if matches!(key, "bluetooth" | "remote") { "radios" } else { key };
    // A dual-screen handheld on Android: Lower screen shows while its second display is there.
    if android && key == "lower_screen" && second_display {
        return false;
    }
    // While playing (`lower_deck::LowerPlayMode`): what the lower panel shows during a one-screen game.
    // Available on dual-screen Android (`second_display::lower_play_available`) and dual-screen Linux
    // (`second_screen::linux_offered`, e.g. RG DS Plus) when not owned by a third-party card (docs/PLATFORMS.md).
    if key == "lower_play" {
        if nextui_owned {
            return true;
        }
        return if android {
            !crate::second_display::lower_play_available()
        } else {
            !crate::second_screen::linux_offered()
        };
    }
    if android && ANDROID_HIDES.contains(&key) {
        return true;
    }
    if ANDROID_ONLY.contains(&key) {
        return !android;
    }
    // Settings → System → Back to EmulationStation is dArkOS's alone (src/darkos.rs).
    if key == "darkos_es" {
        #[cfg(feature = "brick")]
        return !crate::darkos::host();
        #[cfg(not(feature = "brick"))]
        return true;
    }
    match key {
        "leds" => !sticks,
        // The TrimUI build draws games in software (`brick_picture`): no photo moment over them; its photos go into the case.
        "moment_in_play" => cfg!(feature = "brick"),
        // The framebuffer build also runs on BaseOS and PaperPlane, where H700 handhelds have HDMI.
        "dock_mode" => cfg!(feature = "brick") && !launcher_switches_tv() && !android,
        "haptics" | "sync" | "tailscale" | "tools" | "perf_fan" | "radios" | "time" | "updates" | "kids" => nextui_owned,
        _ => false,
    }
}

/// The Tour cards a TrimUI Brick must not show because the page they send to is not there (the gap list: "the Tour promises switches that
/// do nothing"): Screen frames without the GPU's picture path, RetroAchievements with NextUI's card, Players (no second controller), and on
/// NextUI's card Over the game. Settings rows come from `app_settings_groups::brick_hides_with`; this is the Tour's side of it.
/// `pictures_out`: no GPU picture path (`brick_profile::picture_rows_out`).
#[cfg(feature = "brick")]
pub fn brick_card_hidden(key: &str, standalone: bool, pictures_out: bool) -> bool {
    match key {
        // Screen frames come with the GPU's picture path; RetroAchievements on the card's own Settings.
        "frames" => pictures_out,
        "achievements" => !standalone,
        "players" => true,
        // The Web companion's row is on the card's own Settings too.
        "web" => !standalone,
        "pixel_path_live" => !standalone,
        _ => false,
    }
}

/// `hides` for this device.
#[cfg(not(feature = "brick"))]
pub fn hides_here(key: &str) -> bool {
    let d = current();
    hides(key, d.offers_stick_lights(), false)
}

#[cfg(feature = "brick")]
pub fn hides_here(key: &str) -> bool {
    hides_on(current(), key, crate::brick_profile::standalone(), crate::brick_profile::picture_rows_out())
}

/// [`hides_here`] for device `d`: on a TrimUI Brick with the settings of pocket-ui's own card (`standalone`) or as an app on
/// another system's card, and with or without the GPU's picture path (`pictures_out`).
#[cfg(feature = "brick")]
pub fn hides_on(d: &Device, key: &str, standalone: bool, pictures_out: bool) -> bool {
    let brick = matches!(d.model, Some(Model::Brick(_)));
    if brick && brick_card_hidden(key, standalone, pictures_out) {
        return true;
    }
    // The Brick's own card (no NextUI) keeps what `brick_standalone_keeps` names (Wi-Fi, the clock, Tailscale, Updates, Sync, Kids mode,
    // the fan page; docs/TRIMUI-BRICK-STANDALONE.md, docs/TRIMUI-BRICK-MORE.md).
    // On every Brick the motor and the lights are its own (`brick_hw`): Haptics and LEDs and their Tour cards stay, though it has no sticks.
    if let Some(Model::Brick(b)) = d.model {
        // The Smart Pro's lights are not mapped yet (`Board::leds`): no page, no card, until they are.
        if key == "leds" && !b.leds() { return true; }
        if brick_standalone_keeps(key, standalone) || matches!(key, "haptics" | "leds") {
            return false;
        }
    }
    hides(key, d.offers_stick_lights(), brick)
}

/// The pages the Brick's own card (no NextUI) keeps though NextUI's card leaves them out: the radios (Wi-Fi, Bluetooth,
/// Remote access: a radio and clients of ours), the clock (the card carries its own zone data and time helpers,
/// docs/TRIMUI-BRICK-STANDALONE.md), Tailscale and Updates (docs/TRIMUI-BRICK-REMOTE.md), Sync (docs/TRIMUI-BRICK-SYNC.md),
/// Kids mode and the fan page. The one list behind both the Settings rows (`app_settings_groups::brick_keeps_with`) and
/// the Tour cards (`hides_here`); Tools stays out. With NextUI's card all of them stay NextUI's.
#[cfg(feature = "brick")]
pub fn brick_standalone_keeps(key: &str, standalone: bool) -> bool {
    standalone && matches!(key, "radios" | "bluetooth" | "remote" | "time" | "tailscale" | "updates" | "sync" | "kids" | "perf_fan")
}

/// Settles the device before anything has read it (`--snapshot` with a `:device=`). False when it was read already.
pub fn force(d: Device) -> bool {
    DEVICE.set(d.with_wifi_adapter(crate::wifi::net_class().as_deref())).is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wifi_adapter_presence_is_fixed_for_the_session_and_checked_again_for_the_page() {
        let net = crate::testutil::TestDir::new("usb-wifi");
        for model in ["rg28xx", "rg35xx-2024", "r36s", "rk2023"] {
            let class = net.join(model);
            std::fs::create_dir_all(class.join("eth0")).unwrap();
            let d = from_override(model).with_wifi_adapter(Some(&class));
            assert!(!d.has_wifi());
            assert_eq!(d.wifi_adapter_notice_in(Some(&class)), Some("Plug in a Wi-Fi adapter and restart"));

            let adapter = class.join("wlx001122334455");
            std::fs::create_dir_all(adapter.join("phy80211")).unwrap();
            assert!(!d.has_wifi(), "{model}: plugging in changes the message, not the session");
            assert_eq!(d.wifi_adapter_notice_in(Some(&class)), Some("Wi-Fi adapter found. Restart to use it."));

            let started = from_override(model).with_wifi_adapter(Some(&class));
            assert_eq!(started.wifi_adapter(), Some("wlx001122334455"));
            assert!(started.has_wifi());
            assert_eq!(started.wifi_adapter_notice_in(Some(&class)), None);
            std::fs::remove_dir_all(adapter).unwrap();
            assert!(started.has_wifi(), "{model}: the session keeps its capabilities");
            assert_eq!(started.wifi_adapter_notice_in(Some(&class)), Some("Plug in a Wi-Fi adapter and restart"));
        }
    }

    /// Android's handheld view leaves out what Android owns (Wi-Fi, sleep, the fan ...) and only it has Settings → View; a
    /// Linux handheld keeps every row and has no View row.
    /// R36S hand test 20.11.2026 #9: the first start told the R36S's owner it "hasn't been tested" on it; it is a beta now.
    #[test]
    fn the_r36s_is_a_beta_and_the_others_are_not() {
        assert!(from_override("r36s").model.unwrap().beta());
        // The image b rows nobody has started yet: experimental, not played on, so the first start says "hasn't been tested".
        for k in ["miniv2", "odin2mini", "rg35xx-plus", "rp5", "g350", "eeclone", "rgb20s", "rgb10x"] {
            assert!(!from_override(k).model.unwrap().beta(), "{k}");
        }
    }

    /// R36S hand test 20.11.2026 #15a: the power menu offered "Restart to boot menu › Android" on the R36S (Rockchip's
    /// reboot-mode knows "bootloader"). Android next to ROCKNIX is the Retroid and AYN boards' alone, every board family here.
    #[test]
    fn only_the_retroid_and_ayn_boards_have_android_beside_rocknix() {
        for b in crate::device_model::H700_BOARDS.iter().map(Model::H700)
            .chain(crate::device_model::RK3566_BOARDS.iter().map(Model::Rk3566))
            .chain(crate::device_model::RK3326_BOARDS.iter().map(Model::Rk3326))
        {
            assert!(from_override(b.key()).model.is_some() && !from_override(b.key()).android_beside(), "{}", b.key());
        }
        assert!(!from_override("r36s").android_beside());
        for k in ["miniv2", "rp5", "flip2", "odin2", "odin2mini", "odin2portal"] {
            assert!(from_override(k).model.is_some() && from_override(k).android_beside(), "{k}");
        }
        assert!(identify("", b"").android_beside(), "an unknown board keeps what its reboot-mode says");
    }

    #[test]
    fn android_hides_what_android_owns_and_only_android_has_the_view_row() {
        for key in super::ANDROID_HIDES {
            assert!(super::hides_in(key, true, false, true), "{key} on Android");
        }
        for key in ["radios", "sleep", "updates", "gamelist", "backup"] {
            assert!(!super::hides_in(key, true, false, false), "{key} on Linux");
        }
        assert!(super::hides_in("android_home", true, false, false), "no Home app row on Linux");
        assert!(!super::hides_in("android_home", true, false, true), "the Home app row on Android");
        assert!(super::hides_in("android_home", true, false, false), "no Home app row on Linux: pocket-ui OS is the home");
        assert!(!super::hides_in("android_home", true, false, true), "the Home app row on Android");
        assert!(super::hides_in("android_extras", true, false, false) && !super::hides_in("android_extras", true, false, true), "Android extras: Android only");
        assert!(super::hides_in("android_background", true, false, false), "no Run in background row on Linux");
        assert!(!super::hides_in("android_background", true, false, true), "the Run in background row on Android");
        assert!(!super::hides_in("updates", true, false, true), "Updates on Android: a look by hand (17.11.2026)");
        assert!(!super::hides_in("boot_screen", true, false, true), "Console boot screen on Android: the player reads the private BIOS folder");
        // Bluetooth and Remote access have keys of their own for the dArkOS port; everywhere else they follow the radios.
        for key in ["bluetooth", "remote"] {
            assert!(super::hides_in(key, true, false, true), "{key} on Android");
            assert!(super::hides_in(key, true, true, false), "{key} with NextUI's card");
            assert!(!super::hides_in(key, true, false, false), "{key} on Linux");
        }
    }

    /// While playing is available on dual-screen handhelds: Android with a built-in lower panel and Lower screen on,
    /// and dual-screen Linux (e.g. RG DS Plus), while staying hidden on single-screen Linux and third-party cards.
    #[test]
    fn while_playing_is_offered_on_dual_screen_android_and_linux() {
        for available in [true, false] {
            crate::second_display::with_lower_play_available(available, || {
                crate::second_screen::with_linux_offered(false, || {
                    assert!(super::hides_in("lower_play", true, false, false), "hidden on single-screen Linux (android available {available})");
                    assert!(super::hides_in("lower_play", false, true, false), "never on a card another system owns");
                    assert_eq!(super::hides_in("lower_play", true, false, true), !available, "Android follows the panel and Lower screen");
                });
                crate::second_screen::with_linux_offered(true, || {
                    assert!(!super::hides_in("lower_play", true, false, false), "shown on dual-screen Linux");
                    assert!(super::hides_in("lower_play", false, true, false), "still hidden on third-party card");
                });
            });
        }
    }

    /// 0.8.3: no row on Android that does nothing. On start continues the last game only in the Linux start, Controller setup's
    /// layouts reach no Android menu or player, Kids mode has no lock in Android's player: hidden there, kept on Linux.
    #[test]
    fn android_hides_the_rows_that_did_nothing_there() {
        for key in ["on_start", "last_game", "controllers", "kids"] {
            assert!(super::hides_in(key, true, false, true), "{key} on Android");
            assert!(!super::hides_in(key, true, false, false), "{key} on Linux");
        }
        // The Tour's card for On start goes with its row (`features::available_in`).
        assert!(!crate::features::available_in(true, false, true).any(|(_, f)| f.id == "last_game"));
        assert!(crate::features::available_in(true, false, false).any(|(_, f)| f.id == "last_game"));
    }

    /// docs/TRIMUI-BRICK-MORE.md: the Tour leaves out the cards whose page the Brick has no row for, and every card it keeps names a real id.
    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_tour_leaves_out_cards_without_a_page() {
        for id in ["frames", "achievements", "players"] {
            assert!(crate::features::FEATURES.iter().any(|f| f.id == id), "{id} is a card");
        }
        assert!(brick_card_hidden("players", true, false) && brick_card_hidden("players", false, false), "no second controller");
        assert!(brick_card_hidden("achievements", false, false) && !brick_card_hidden("achievements", true, false), "RetroAchievements on the card's own Settings");
        assert!(brick_card_hidden("frames", true, true) && !brick_card_hidden("frames", true, false), "Screen frames with the GPU's picture path");
        assert!(brick_card_hidden("pixel_path_live", false, false) && !brick_card_hidden("pixel_path_live", true, false), "Over the game is on the card's own Settings");
        for id in ["tailscale", "kids", "sounds", "lens"] {
            assert!(!brick_card_hidden(id, true, false), "{id}");
        }
    }

    use super::*;
    use crate::testutil::TestDir;

    /// device is running under NextUI.
    /// New-player walk 2026-11-02: the welcome called an RG35XX SP untested while docs/DEVICES.md has played on it.
    #[test]
    fn the_handhelds_the_project_has_played_on_are_the_ones_docs_devices_says() {
        assert!(Model::MiniV2.played_on() && Model::Odin2Mini.played_on());
        assert!(!Model::Pocket5.played_on());
        let of = |tree: &[u8]| identify("", tree).model.expect("known").played_on();
        assert!(of(b"anbernic,rg35xx-sp\0allwinner,sun50i-h700\0"));
        assert!(of(b"anbernic,rg35xx-plus\0allwinner,sun50i-h700\0"));
        assert!(!of(b"anbernic,rg28xx\0allwinner,sun50i-h700\0"));
        let doc = include_str!("../docs/DEVICES.md");
        for name in ["Retroid Pocket Mini V2", "AYN Odin 2 Mini", "Anbernic RG35XX Plus", "Anbernic RG35XX SP"] {
            assert!(doc.lines().any(|l| l.starts_with("| 🎮") && l.contains(name)), "{name}");
        }
    }

    /// A real Brick, 2026-11-06: the first start's welcome told the owner pocket-ui "hasn't been tested on a TrimUI
    /// Brick yet" on a Brick the project plays on.
    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_is_played_on_and_docs_devices_says_so() {
        let brick = Model::Brick(crate::brick_profile::Board::Brick);
        assert!(brick.played_on());
        let doc = include_str!("../docs/DEVICES.md");
        assert!(doc.lines().any(|l| l.starts_with("| 🎮") && l.contains(brick.name()) && l.contains("1024 × 768")));
    }


    /// The strings exactly as ROCKNIX's device trees give them (`model` with its NUL, `compatible` NUL-separated).
    #[test]
    fn each_retroid_is_told_by_its_device_tree() {
        let cases: [(&str, &[u8], Model, Panel); 9] = [
            (
                "Retroid Pocket 6\0",
                b"retroidpocket,rp6\0qcom,qcs8550\0qcom,sm8550\0",
                Model::Pocket6,
                Panel::Original,
            ),
            (
                "Retroid Pocket 6 TOP-DPAD\0",
                b"retroidpocket,rp6\0qcom,qcs8550\0qcom,sm8550\0",
                Model::Pocket6,
                Panel::Original,
            ),
            (
                "Retroid Pocket Nova\0",
                b"retroidpocket,rpnova\0qcom,qcs8550\0qcom,sm8550\0",
                Model::Nova,
                Panel::Original,
            ),
            (
                "Retroid Pocket Mini V2\0",
                b"retroidpocket,rpminiv2\0qcom,sm8250\0",
                Model::MiniV2,
                Panel::Original,
            ),
            ("Retroid Pocket Mini\0", b"retroidpocket,rpmini\0qcom,sm8250\0", Model::MiniV1, Panel::Original),
            ("Retroid Pocket 5\0", b"retroidpocket,rp5\0qcom,sm8250\0", Model::Pocket5, Panel::Original),
            ("Retroid Pocket 5 Visionox\0", b"retroidpocket,rp5\0qcom,sm8250\0", Model::Pocket5, Panel::Visionox),
            ("Retroid Pocket Flip2\0", b"retroidpocket,rpflip2\0qcom,sm8250\0", Model::Flip2, Panel::Original),
            ("Retroid Pocket Flip2 Visionox\0", b"retroidpocket,rpflip2\0qcom,sm8250\0", Model::Flip2, Panel::Visionox),
        ];
        for (model, compatible, want, panel) in cases {
            let d = identify(model, compatible);
            assert_eq!((d.model, d.panel), (Some(want), panel), "{model}");
            assert_eq!(d.reported, model.trim_end_matches('\0'));
            // The model alone (no compatible file) says the same.
            assert_eq!(identify(model, b"").model, Some(want), "{model} without compatible");
        }
    }

    #[test]
    fn ayn_device_trees_and_printed_layouts() {
        use crate::button_layout::ButtonLayout::{Nintendo, Xbox};
        for (model, compatible, want, layout) in [
            ("AYN Odin 2\0", &b"ayn,odin2\0qcom,qcs8550\0qcom,sm8550\0"[..], Model::Odin2, Nintendo),
            ("AYN Odin 2 Mini\0", &b"ayn,odin2mini\0qcom,qcs8550\0qcom,sm8550\0"[..], Model::Odin2Mini, Xbox),
            ("AYN Odin 2 Portal\0", &b"ayn,odin2portal\0qcom,qcs8550\0qcom,sm8550\0"[..], Model::Odin2Portal, Xbox),
        ] {
            let d = identify(model, compatible);
            assert_eq!(d.model, Some(want));
            assert_eq!(identify(model, b"").model, Some(want));
            assert_eq!(d.menu_layout(), layout);
            assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Xbox, "AYN: Xbox-style caps whatever is printed");
            assert!(!want.has_lid());
        }
    }

    #[test]
    fn only_the_mini_v2_is_tested_and_only_the_flip_2_has_a_lid() {
        assert!(!Model::MiniV2.experimental());
        assert!(Model::MiniV1.experimental() && Model::Pocket5.experimental() && Model::Flip2.experimental());
        assert!(Model::Flip2.has_lid());
        assert!(!Model::MiniV2.has_lid() && !Model::MiniV1.has_lid() && !Model::Pocket5.has_lid());
        assert_eq!(Model::Pocket5.screen(), (1920, 1080));
        assert_eq!(Model::Flip2.screen(), (1920, 1080));
        assert_eq!(Model::MiniV1.screen(), (1280, 960));
        assert_eq!(Model::MiniV2.screen(), (1240, 1080));
    }

    #[test]
    fn retroids_get_xbox_style_caps_and_an_unknown_device_plain_letters() {
        use crate::button_prompts::PromptStyle;
        for m in [Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::Flip2, Model::Pocket6, Model::Nova] {
            let d = Device { model: Some(m), panel: Panel::Original, reported: String::new(), wifi_adapter: None };
            assert_eq!(d.prompt_style(), PromptStyle::Xbox, "{m:?}");
        }
        assert_eq!(Device::unknown("Some Handheld").prompt_style(), PromptStyle::Nintendo);
    }

    #[test]
    fn another_device_is_unknown_and_keeps_the_mini_v2s_numbers() {
        for (model, compatible) in [
            ("AYN Thor Lite\0", &b"ayn,thorlite\0qcom,sm8250\0"[..]),
            ("MANGMI Pocket Max\0", b"mangmi,pocketmax\0qcom,sm8250\0"),
            ("AYN Thor\0", b"ayn,thor\0qcom,qcs8550\0"),
            ("", b""),
        ] {
            let d = identify(model, compatible);
            assert_eq!(d.model, None, "{model}");
            assert!(!d.experimental() && !d.has_lid());
            assert_eq!(d.screen(), MINI_V2_SCREEN);
            assert_eq!(d.about_line(), None);
            assert_eq!(d.fan_min_run(), crate::fan_curve::MIN_RUN_PWM);
        }
        // A computer has no device tree at all.
        let d = read(Path::new("/nonexistent-pocketui-root"));
        assert_eq!((d.model, d.reported.as_str()), (None, ""));
        assert!(d.log_line().contains("unknown"));
    }

    #[test]
    fn the_compatible_decides_over_the_model() {
        let d = identify("Retroid Pocket 5\0", b"retroidpocket,rpflip2\0qcom,sm8250\0");
        assert_eq!(d.model, Some(Model::Flip2));
    }

    #[test]
    fn the_device_tree_is_read_below_a_root() {
        let root = TestDir::new("device");
        let base = root.join("sys/firmware/devicetree/base");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("model"), "Retroid Pocket Flip2 Visionox\0").unwrap();
        std::fs::write(base.join("compatible"), b"retroidpocket,rpflip2\0qcom,sm8250\0").unwrap();
        let d = read(&root);
        assert_eq!((d.model, d.panel), (Some(Model::Flip2), Panel::Visionox));
        assert!(d.has_lid());
    }

    #[test]
    fn about_and_the_fan_say_what_an_experimental_device_gets() {
        let rp5 = identify("Retroid Pocket 5\0", b"retroidpocket,rp5\0");
        assert_eq!(rp5.about_line().as_deref(), Some("Retroid Pocket 5 (experimental)"));
        assert_eq!(rp5.fan_min_run(), crate::fan_curve::START_PWM);
        assert!(rp5.log_line().ends_with("experimental"), "{}", rp5.log_line());
        let v2 = identify("Retroid Pocket Mini V2\0", b"retroidpocket,rpminiv2\0");
        assert_eq!(v2.about_line(), None, "the Mini V2's About page stays as it was");
        assert_eq!(v2.fan_min_run(), crate::fan_curve::MIN_RUN_PWM);
        assert_eq!(identify("Retroid Pocket Mini\0", b"retroidpocket,rpmini\0").about_line().as_deref(), Some("Retroid Pocket Mini V1 (experimental)"));
        assert_eq!(identify("Retroid Pocket Flip2\0", b"retroidpocket,rpflip2\0").about_line().as_deref(), Some("Retroid Pocket Flip 2 (experimental)"));
    }

    /// The Brick's own card keeps the Wi-Fi and clock pages (its own radio client, zone data and time helpers) and the
    /// other pages it has a part of its own for; with NextUI's card all stay NextUI's, and Tools stays out on both.
    #[cfg(feature = "brick")]
    #[test]
    fn the_bricks_own_card_keeps_wifi_the_clock_and_its_own_pages() {
        for key in ["radios", "time", "updates", "perf_fan", "tailscale", "sync", "kids"] {
            assert!(brick_standalone_keeps(key, true), "{key} on the card");
            assert!(!brick_standalone_keeps(key, false), "{key} with NextUI");
        }
        assert!(!brick_standalone_keeps("tools", true), "tools stays out");
    }

    /// The Brick is a screen-only device (its own card's real sleep is `sleep.rs`'s, on top of this); the SM8550
    /// cooling rules are not the Brick's, and a ROCKNIX device keeps what it had.
    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_sleeps_dark_but_does_not_borrow_the_snapdragon_cooling_rules() {
        let brick = from_override("brick");
        assert!(brick.screen_off_only() && !brick.is_sm8550());
        assert!(!from_override("miniv2").screen_off_only());
        assert!(from_override("odin2mini").screen_off_only() && from_override("odin2mini").is_sm8550());
    }

    /// The RG Rotate alpha: suspend on its 7.1 kernel is unproven (gate B6), so sleep is the screen off, as on the RG556 (a real
    /// suspend that does not come back would leave a player with a dark handheld and a flat battery).
    #[test]
    fn the_rg_rotate_sleeps_with_the_screen_off_only() {
        assert!(from_override("rgrotate").screen_off_only());
        assert!(from_override("rg556").screen_off_only());
        assert!(!from_override("miniv2").screen_off_only());
    }

    #[test]
    fn classic_has_touch_and_safe_cooling_without_stick_lights() {
        let d = identify("Retroid Pocket Classic Rev Q\0", b"retroid,pocket-classic\0qcom,sm4450\0");
        assert_eq!(d.model, Some(Model::PocketClassic));
        assert_eq!(from_override("rp-classic").model, d.model);
        assert_eq!(identify("Retroid Pocket Classic Rev Q", b"").model, d.model);
        // The Classic card carries all three Classic trees of ROCKNIX 20261101 (pins.sh SM4450_TREES): each is the Classic.
        for model in ["Retroid Pocket Classic", "Retroid Pocket Classic Rev Q", "Retroid Pocket Classic 6 Rev Q"] {
            assert_eq!(identify(&format!("{model}\0"), b"retroid,pocket-classic\0qcom,sm4450\0").model, d.model, "{model}");
            assert_eq!(identify(model, b"").model, d.model, "{model} without compatible");
        }
        assert_eq!((d.screen(), d.panel_size()), ((1240, 1080), (1080, 1240)));
        assert!(d.experimental() && !d.model.unwrap().played_on());
        assert!(d.has_touch() && d.has_fan() && d.has_wifi() && d.rocknix_fan());
        assert!(!d.has_sticks() && !d.has_lid() && !d.has_second_card_slot());
        assert!(!d.screen_off_only(), "SM4450 has no suspend-off platform quirk");
        assert!(hides("leds", d.has_sticks(), false), "no stick-light settings");
        let dir = TestDir::new("classic-cooling");
        std::fs::create_dir_all(dir.join("etc")).unwrap();
        std::fs::write(dir.join("etc/os-release"), "HW_DEVICE=\"SM4450\"\n").unwrap();
        assert!(rocknix_cooling(&dir), "pocket-ui must not write fan PWM");
        assert!(!rocknix_screen_off_only(&dir), "fan ownership must not block suspend");
        std::fs::write(dir.join("etc/os-release"), "HW_DEVICE=\"SM8550\"\n").unwrap();
        assert!(rocknix_screen_off_only(&dir), "SM8550 remains screen-off-only");
    }

    #[test]
    fn sm8550_profiles_are_experimental_with_safe_capabilities_and_geometry() {
        for (key, model, screen, panel) in [
            ("rp6", Model::Pocket6, (1920, 1080), (1080, 1920)),
            ("nova", Model::Nova, (1280, 960), (1280, 960)),
            ("odin2", Model::Odin2, (1920, 1080), (1080, 1920)),
            ("odin2mini", Model::Odin2Mini, (1920, 1080), (1080, 1920)),
            ("odin2portal", Model::Odin2Portal, (1920, 1080), (1080, 1920)),
        ] {
            let d = from_override(key);
            assert_eq!(d.model, Some(model));
            assert!(d.experimental() && d.screen_off_only());
            assert_eq!(d.screen(), screen);
            assert_eq!(d.panel_size(), panel);
            assert_eq!(d.about_line(), Some(format!("{} (experimental)", model.name())));
        }
        assert!(!from_override("miniv2").screen_off_only());
    }

    #[test]
    fn h700_profiles_are_not_experimental_and_lack_fan_and_touch() {
        // (model, compatible, key, screen, sticks, wifi, lid)
        let rows: &[(&str, &[u8], &str, (u32, u32), bool, bool, bool)] = &[
            ("Anbernic RG28XX\0", b"anbernic,rg28xx\0allwinner,sun50i-h700\0", "rg28xx", (640, 480), false, false, false),
            ("Anbernic RG35XX 2024\0", b"anbernic,rg35xx-2024\0allwinner,sun50i-h700\0", "rg35xx-2024", (640, 480), false, false, false),
            ("Anbernic RG35XX Plus\0", b"anbernic,rg35xx-plus\0allwinner,sun50i-h700\0", "rg35xx-plus", (640, 480), false, true, false),
            ("Anbernic RG35XX H\0", b"anbernic,rg35xx-h\0allwinner,sun50i-h700\0", "rg35xx-h", (640, 480), true, true, false),
            ("Anbernic RG35XX Pro\0", b"anbernic,rg35xx-pro\0allwinner,sun50i-h700\0", "rg35xx-pro", (640, 480), true, true, false),
            ("Anbernic RG35XX SP\0", b"anbernic,rg35xx-sp\0allwinner,sun50i-h700\0", "rg35xx-sp", (640, 480), false, true, true),
            ("Anbernic RG35XX SP\0", b"anbernic,rg35xx-sp-v2-panel\0anbernic,rg35xx-sp\0allwinner,sun50i-h700\0", "rg35xx-sp", (640, 480), false, true, true),
            ("Anbernic RG40XX H\0", b"anbernic,rg40xx-h\0allwinner,sun50i-h700\0", "rg40xx-h", (640, 480), true, true, false),
            ("Anbernic RG40XX V\0", b"anbernic,rg40xx-V\0allwinner,sun50i-h700\0", "rg40xx-v", (640, 480), true, true, false),
            ("Anbernic RG34XX\0", b"anbernic,rg34xx\0allwinner,sun50i-h700\0", "rg34xx", (720, 480), false, true, false),
            ("Anbernic RG34XX-SP\0", b"anbernic,rg34xx-sp\0allwinner,sun50i-h700\0", "rg34xx-sp", (720, 480), true, true, true),
            ("Anbernic RG-SP\0", b"anbernic,rg-sp\0allwinner,sun50i-h700\0", "rg-sp", (720, 480), false, true, true),
            ("Anbernic RG CubeXX\0", b"anbernic,rgcubexx\0allwinner,sun50i-h700\0", "rgcubexx", (720, 720), true, true, false),
        ];
        for &(model, compatible, key, screen, sticks, wifi, lid) in rows {
            let d = identify(model, compatible);
            let m = d.model.unwrap_or_else(|| panic!("{key} not found"));
            assert!(m.is_h700() && m.key() == key, "{key}");
            assert_eq!(identify(model, b"").model, Some(m), "{key}: the model alone says the same");
            assert!(!d.experimental() && !d.screen_off_only());
            assert_eq!(d.screen(), screen, "{key}");
            assert_eq!(d.has_lid(), lid, "{key}");
            assert_eq!(d.has_wifi(), wifi, "{key}");
            assert_eq!(d.has_sticks(), sticks, "{key}");
            assert!(!d.has_fan() && !d.has_touch());
            assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "{key}: Anbernic, plain letters");
            assert_eq!(d.ram_mb(), Some(1024));
            assert_eq!(d.menu_layout(), crate::button_layout::ButtonLayout::Nintendo);
            assert_eq!(d.about_line(), None, "{key}: supported H700 models show no (experimental) About row");
            assert!(!d.log_line().ends_with("experimental"), "{key}: {}", d.log_line());
            assert_eq!(from_override(key).model, Some(m), "{key}");
        }
        assert_eq!(rows.iter().map(|r| r.2).collect::<std::collections::BTreeSet<_>>().len(), H700_BOARDS.len(), "every row of the table is tested");
        // Another Anbernic (not an H700 model in the table) stays unknown.
        assert_eq!(identify("Anbernic RG99XX\0", b"anbernic,rg99xx\0allwinner,sun50i-h700\0").model, None);
        // Every other device keeps its fan, touch, sticks and Wi-Fi; an unknown one too.
        for d in [from_override("miniv2"), from_override("flip2"), from_override("odin2"), identify("", b"")] {
            assert!(d.has_fan() && d.has_touch() && d.has_sticks() && d.has_wifi() && d.ram_mb().is_none());
        }
    }

    /// PaperPlaneOS's `PP_DEVICE` names: each is its own H700 profile, with that handheld's screen, sticks, lid and Wi-Fi.
    #[test]
    fn every_paperplane_name_is_its_h700_profile() {
        // (PP_DEVICE, model, screen, sticks, lid, wifi)
        let rows: [(&str, &str, (u32, u32), u8, bool, bool); 11] = [
            ("rg28xx", "Anbernic RG28XX", (640, 480), 0, false, false),
            ("rg34xx", "Anbernic RG34XX", (720, 480), 0, false, true),
            ("rg34xx-sp", "Anbernic RG34XX-SP", (720, 480), 2, true, true),
            ("rg35xx-h", "Anbernic RG35XX H", (640, 480), 2, false, true),
            ("rg35xx-plus", "Anbernic RG35XX Plus", (640, 480), 0, false, true),
            ("rg35xx-pro", "Anbernic RG35XX Pro", (640, 480), 2, false, true),
            ("rg35xx-sp", "Anbernic RG35XX SP", (640, 480), 0, true, true),
            ("rg40xxh", "Anbernic RG40XX H", (640, 480), 2, false, true),
            ("rg40xxv", "Anbernic RG40XX V", (640, 480), 1, false, true),
            ("rg-sp", "Anbernic RG-SP", (720, 480), 0, true, true),
            ("rgcubexx", "Anbernic RG CubeXX", (720, 720), 2, false, true),
        ];
        for (name, model, screen, sticks, lid, wifi) in rows {
            let d = from_override(name);
            let m = d.model.unwrap_or_else(|| panic!("{name} is unknown"));
            assert!(m.is_h700(), "{name}");
            assert_eq!(m.name(), model, "{name}");
            assert_eq!((d.screen(), d.stick_count(), d.has_lid(), d.has_wifi()), (screen, sticks, lid, wifi), "{name}");
            assert!(!d.has_fan() && !d.has_touch() && !d.android_beside() && d.has_second_card_slot(), "{name}");
            assert_eq!(d.ram_mb(), Some(1024), "{name}");
        }
        assert_eq!(from_override("rg40xxh").model, from_override("rg40xx-h").model);
        assert_eq!(from_override(" RG40XXV ").model, from_override("rg40xx-v").model);
    }

    /// A handheld has sticks exactly when it has one or two of them, and the ones with a single stick are these.
    #[test]
    fn the_stick_count_agrees_with_has_sticks_on_every_model() {
        let models = Model::FIXED
            .into_iter()
            .chain(H700_BOARDS.iter().map(Model::H700))
            .chain(RK3566_BOARDS.iter().map(Model::Rk3566))
            .chain(RK3326_BOARDS.iter().map(Model::Rk3326));
        let mut one = Vec::new();
        for m in models {
            let d = from_override(m.key());
            assert_eq!(d.model, Some(m));
            assert_eq!(d.has_sticks(), d.stick_count() > 0, "{}", m.key());
            if d.stick_count() == 1 {
                one.push(m.key());
            }
        }
        one.sort_unstable();
        assert_eq!(one, ["miniloong", "rg40xx-v", "rgb10x", "rgdsplus"]);
        assert!(from_override("rg40xx-v").offers_stick_lights());
        assert_eq!(identify("", b"").stick_count(), 2, "an unknown handheld");
    }

    /// Guard: every Anbernic H700 board is non-experimental (matching Mini V2 and TrimUI Brick),
    /// keeps fanless and sleep capabilities intact, preserves `played_on()` for hardware-played boards,
    /// and never strips experimental status from dArkOS port rows or other experimental families.
    #[test]
    fn h700_boards_are_not_experimental_while_experimental_families_stay_so() {
        for b in H700_BOARDS {
            let m = Model::H700(b);
            let d = from_override(b.key);
            assert_eq!(d.model, Some(m), "{}", b.key);
            assert!(!m.experimental() && !d.experimental(), "{}: H700 must not be experimental", b.key);
            assert_eq!(d.about_line(), None, "{}: About must not show (experimental)", b.key);
            assert!(!d.log_line().ends_with("experimental"), "{}: {}", b.key, d.log_line());
            assert!(!d.has_fan() && !d.screen_off_only(), "{}: fanless with normal sleep", b.key);
            assert_eq!(
                m.played_on(),
                matches!(b.key, "rg35xx-plus" | "rg35xx-sp"),
                "{}: played_on stays scoped to hardware-played models",
                b.key
            );
        }
        for m in [
            Model::MiniV1,
            Model::Pocket5,
            Model::PocketClassic,
            Model::Flip2,
            Model::Pocket6,
            Model::Nova,
            Model::Odin2,
            Model::Odin2Mini,
            Model::Odin2Portal,
            Model::RgDsPlus,
            Model::RgRotate,
            Model::Rg556,
            Model::RgVitaPro,
        ] {
            let d = Device { model: Some(m), panel: Panel::Original, reported: String::new(), wifi_adapter: None };
            assert!(m.experimental() && d.experimental(), "{m:?}");
            assert_eq!(d.about_line(), Some(format!("{} (experimental)", m.name())), "{m:?}");
        }
        for m in RK3566_BOARDS.iter().map(Model::Rk3566).chain(RK3326_BOARDS.iter().map(Model::Rk3326)) {
            assert!(m.experimental(), "{}", m.key());
        }
        #[cfg(feature = "brick")]
        {
            for b in crate::darkos::BOARDS {
                let d = from_override(b.key);
                assert!(d.experimental(), "{}: dArkOS port rows remain experimental", b.key);
                assert_eq!(d.about_line(), Some(format!("{} (experimental)", b.name)), "{}", b.key);
            }
            assert!(!Model::Brick(crate::brick_profile::Board::Brick).experimental());
            assert!(Model::Brick(crate::brick_profile::Board::SmartPro).experimental());
            assert!(Model::Brick(crate::brick_profile::Board::BrickPro).experimental());
        }
    }

    /// ROCKNIX's `rk3568-anbernic-rg-ds-plus.dts` (20261001): its strings, and what the profile says the device has. The
    /// first RG DS (no Plus, 640x480, Android) is another device and stays unknown.
    #[test]
    fn the_rg_ds_plus_is_told_by_its_device_tree() {
        let d = identify("Anbernic RG DS Plus\0", b"anbernic,rg-ds-plus\0rockchip,rk3568\0");
        assert_eq!(d.model, Some(Model::RgDsPlus));
        assert_eq!(identify("Anbernic RG DS Plus\0", b"").model, Some(Model::RgDsPlus), "the model alone");
        assert_eq!(from_override("rgdsplus").model, Some(Model::RgDsPlus));
        assert_eq!(identify("Anbernic RG DS\0", b"anbernic,rg-ds\0rockchip,rk3568\0").model, None);
        assert!(d.experimental() && !d.screen_off_only() && !d.is_sm8550());
        assert_eq!((d.screen(), d.panel_size()), ((1024, 768), (1024, 768)));
        assert!(d.has_lid() && d.has_touch() && d.has_sticks() && d.has_wifi() && d.has_second_card_slot() && !d.has_fan());
        assert_eq!(d.ram_mb(), Some(1024));
        assert!(Model::RgDsPlus.small_chip() && !Model::RgDsPlus.is_h700() && !Model::MiniV2.small_chip());
        assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "Anbernic: plain letters");
        assert_eq!(d.menu_layout(), crate::button_layout::ButtonLayout::Nintendo);
        assert_eq!(d.about_line().as_deref(), Some("Anbernic RG DS Plus (experimental)"));
        assert!(include_str!("../deploy/package/install.sh").contains("MODELS_RK3566=\"Anbernic RG DS Plus|"));
    }

    /// pocket-ui OS for RG556 on the stock device tree: Anbernic's bootloader merges overlay 2 into the vendor tree, so
    /// `model` and `compatible` are the T820 family's; the CH13721B panel node is the RG556's alone (stock `dtbo` 1.11:
    /// overlays 0, 1 and 3 name other panels). Another T820 handheld of the family stays unknown.
    #[test]
    fn the_rg556_is_told_by_its_panel_on_the_stock_tree() {
        let root = crate::testutil::TestDir::new("rg556-dt");
        let base = root.join("sys/firmware/devicetree/base");
        std::fs::create_dir_all(base.join("lcds/lcd_g40396_truly_mipi_fhd")).unwrap();
        std::fs::write(base.join("model"), "Spreadtrum UMS9620 2H10 Board\0").unwrap();
        std::fs::write(base.join("compatible"), b"sprd,ums9620-2h10\0").unwrap();
        assert_eq!(read(&root).model, None, "another T820 board of the family (another panel)");
        std::fs::create_dir_all(base.join(RG556_PANEL_NODE)).unwrap();
        let d = read(&root);
        assert_eq!(d.model, Some(Model::Rg556));
        assert_eq!(d.reported, "Spreadtrum UMS9620 2H10 Board");
        // The vendor tree's own names, as an offline merge of overlay 2 leaves them (vendor_boot-rg556-rocknix-*.img).
        std::fs::write(base.join("model"), "Spreadtrum UMS9620 SoC\0").unwrap();
        std::fs::write(base.join("compatible"), b"sprd,ums9620\0").unwrap();
        assert_eq!(read(&root).model, Some(Model::Rg556));
        std::fs::write(base.join("model"), "Retroid Pocket Mini V2\0").unwrap();
        std::fs::write(base.join("compatible"), b"retroidpocket,rpminiv2\0").unwrap();
        assert_eq!(read(&root).model, Some(Model::MiniV2), "the panel node alone is not enough: another SoC's tree");
        std::fs::write(base.join("compatible"), b"retroidpocket,rpminiv2\0sprd,ums9620\0").unwrap();
        assert_eq!(read(&root).model, Some(Model::MiniV2), "an explicitly recognised board wins over the stock-tree heuristic");
        assert_eq!(identify("Anbernic RG556\0", b"").model, Some(Model::Rg556), "a tree of our own later");
        assert_eq!(identify("Spreadtrum UMS9620 2H10 Board\0", b"sprd,ums9620-2h10\0").model, None, "the family alone says nothing");
        assert_eq!(from_override("rg556").model, Some(Model::Rg556));
        assert!(d.experimental() && !Model::Rg556.played_on() && !d.is_sm8550());
        // Sleep is the screen off (no suspend on our kernel yet; no backlight on the bootloader's picture: sway's DPMS).
        assert!(d.screen_off_only());
        // Landscape after sway's turn; the touch panel the other way round (the kernel has no touch driver for it yet).
        assert_eq!((d.screen(), d.panel_size()), ((1920, 1080), (1080, 1920)));
        assert!(d.has_touch() && d.has_wifi() && d.has_sticks() && d.has_fan() && !d.has_lid() && !d.has_second_card_slot());
        assert!(!Model::Rg556.small_chip() && !Model::Rg556.h700_class() && d.ram_mb().is_none());
        // Games' native audio on the long cycle, as on H700 (the speaker crackled at 256 on the four A55 cores).
        assert!(d.fine_volume_steps() && !from_override("miniv2").fine_volume_steps());
        assert!(Model::Rg556.fixed_audio_quantum() && !Model::H700(&H700_BOARDS[0]).fixed_audio_quantum() && !Model::MiniV2.fixed_audio_quantum());
        assert!(Model::Rg556.large_audio_quantum() && Model::H700(&H700_BOARDS[0]).large_audio_quantum());
        assert!(!Model::MiniV2.large_audio_quantum() && !Model::Pocket5.large_audio_quantum(), "the Snapdragons keep the short cycle");
        // The RG Rotate (Unisoc AGDSP like the RG556): the long cycle until measured, but its quantum may change (not fixed).
        assert!(Model::RgRotate.large_audio_quantum() && !Model::RgRotate.fixed_audio_quantum());
        assert!(!d.android_beside());
        assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "Anbernic: plain letters");
        assert_eq!(d.about_line().as_deref(), Some("Anbernic RG556 (experimental)"));
    }

    /// base618's `ums512-rg-rotate.dts` (thwonp/linux-mainline-sprd, `rotate-fixes`): `model` "Anbernic RG Rotate", `compatible`
    /// only the SoC's. Its swivel's hall sensor is a lid switch that turns the screen; on the clamshells the lid still sleeps.
    #[test]
    fn the_rg_rotate_is_told_by_its_model_and_its_swivel_is_no_lid() {
        let d = identify("Anbernic RG Rotate\0", b"sprd,ums512-1h10\0sprd,ums512\0");
        assert_eq!(d.model, Some(Model::RgRotate));
        assert_eq!(from_override("rgrotate").model, Some(Model::RgRotate));
        assert_eq!(identify("", b"sprd,ums512-1h10\0sprd,ums512\0").model, None, "another T618 board stays unknown");
        // Sleep is the screen off only until suspend on its 7.1 kernel is proven (alpha gate B6).
        assert!(d.experimental() && !Model::RgRotate.played_on() && d.screen_off_only() && !d.is_sm8550());
        assert_eq!((d.screen(), d.panel_size()), ((720, 720), (720, 720)));
        assert!(d.has_touch() && d.has_wifi() && !d.has_sticks() && !d.has_fan() && !d.android_beside());
        assert!(!Model::RgRotate.small_chip());
        assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "Anbernic: plain letters");
        assert_eq!(d.about_line().as_deref(), Some("Anbernic RG Rotate (experimental)"));
        // The swivel: logind's lid handling is still inhibited (ROCKNIX's HandleLidSwitch=suspend), but it turns, not sleeps.
        assert!(d.has_lid() && d.lid_turns_screen() && !d.clamshell_lid());
        for k in ["flip2", "flip2-visionox", "rgdsplus", "rg35xx-sp", "rg34xx-sp", "rg-sp"] {
            let d = from_override(k);
            assert!(d.has_lid() && !d.lid_turns_screen() && d.clamshell_lid(), "{k}: a real lid, closing it sleeps");
        }
        for k in ["miniv2", "rp5", "odin2", "rgcubexx", "r36s"] {
            assert!(!from_override(k).lid_turns_screen() && !from_override(k).clamshell_lid(), "{k}");
        }
        assert!(!identify("", b"").lid_turns_screen());
    }

    /// ROCKNIX 20261101's RK3566 trees (`device_trees/` of its Generic image, read 2026-11-15): each one-screen model by its own
    /// strings, the RG353M by `model` on the RG353P's tree (U-Boot changes only `model`), and what each has.
    #[test]
    fn rk3566_profiles_are_told_by_their_trees_and_say_what_each_has() {
        // (model, compatible, key, screen, wifi, sticks, TF2, HOME)
        use crate::device::Rk3566Home::{FKey, RightStickClick};
        type Row<'a> = (&'a str, &'a [u8], &'a str, (u32, u32), bool, bool, bool, Rk3566Home);
        let rows: &[Row] = &[
            ("Anbernic RG353M\0", b"anbernic,rg353p\0rockchip,rk3566\0", "rg353m", (640, 480), true, true, true, FKey),
            ("Anbernic RG353P\0", b"anbernic,rg353p\0rockchip,rk3566\0", "rg353p", (640, 480), true, true, true, FKey),
            ("Anbernic RG353PS\0", b"anbernic,rg353ps\0rockchip,rk3566\0", "rg353ps", (640, 480), true, true, true, FKey),
            ("Anbernic RG353V\0", b"anbernic,rg353v\0rockchip,rk3566\0", "rg353v", (640, 480), true, true, true, FKey),
            ("Anbernic RG353VS\0", b"anbernic,rg353vs\0rockchip,rk3566\0", "rg353vs", (640, 480), true, true, true, FKey),
            ("Anbernic RG503\0", b"anbernic,rg503\0rockchip,rk3566\0", "rg503", (960, 544), true, true, true, FKey),
            ("Powkiddy RGB30\0", b"powkiddy,rgb30\0rockchip,rk3566\0", "rgb30", (720, 720), true, true, true, RightStickClick),
            ("Powkiddy RGB20SX\0", b"powkiddy,rgb20sx\0rockchip,rk3566\0", "rgb20sx", (720, 720), true, true, true, RightStickClick),
            ("Powkiddy RK2023\0", b"powkiddy,rk2023\0rockchip,rk3566\0", "rk2023", (640, 480), false, true, false, RightStickClick),
            // 20261101's Generic trees that had no profile before: the RG ARC without sticks and with its F key (BTN_BACK),
            // the RGB10 Max 3 (tree model "Powkiddy RGB10MAX3") and RGB20 Pro painted natively at 1280x720 and 1024x768.
            ("Anbernic RG ARC-D\0", b"anbernic,rg-arc-d\0rockchip,rk3566\0", "rg-arc-d", (640, 480), true, false, true, FKey),
            ("Anbernic RG ARC-S\0", b"anbernic,rg-arc-s\0rockchip,rk3566\0", "rg-arc-s", (640, 480), true, false, true, FKey),
            ("Powkiddy RGB10MAX3\0", b"powkiddy,rgb10max3\0rockchip,rk3566\0", "rgb10max3", (1280, 720), true, true, true, RightStickClick),
            ("Powkiddy RGB20 Pro\0", b"powkiddy,rgb20-pro\0rockchip,rk3566\0", "rgb20-pro", (1024, 768), true, true, true, RightStickClick),
            // AURKNIX's tree (20261125): the X55's `compatible`, its own `model`; the panel turned by sway to 960x720.
            ("MINILOONG Pocket1\0", b"powkiddy,x55\0rockchip,rk3566\0", "miniloong", (960, 720), true, true, true, FKey),
            // The Specific image's default tree: `model` with a lower-case x.
            ("Powkiddy x55\0", b"powkiddy,x55\0rockchip,rk3566\0", "x55", (1280, 720), true, true, true, RightStickClick),
        ];
        for &(model, compatible, key, screen, wifi, sticks, tf2, home) in rows {
            let d = identify(model, compatible);
            let m = d.model.unwrap_or_else(|| panic!("{key} not found"));
            let Model::Rk3566(b) = m else { panic!("{key}: {m:?}") };
            assert_eq!(m.key(), key);
            assert_eq!(identify(model, b"").model, Some(m), "{key}: the model alone says the same");
            assert_eq!(from_override(key).model, Some(m), "{key}");
            assert!(m.small_chip() && m.is_rk3566() && !m.is_h700() && d.experimental() && !d.screen_off_only() && !d.is_sm8550());
            assert_eq!(d.screen(), screen, "{key}");
            assert_eq!(d.has_wifi(), wifi, "{key}");
            assert_eq!(d.has_sticks(), sticks, "{key}");
            assert_eq!(d.has_second_card_slot(), tf2, "{key}");
            assert!(!d.has_lid() && !d.has_fan(), "{key}");
            assert_eq!(crate::device::rk3566_home(b), home, "{key}");
            assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "{key}: plain letters");
            assert_eq!(d.about_line(), Some(format!("{} (experimental)", m.name())));
        }
        assert_eq!(rows.iter().map(|r| r.2).collect::<std::collections::BTreeSet<_>>().len(), RK3566_BOARDS.len(), "every row of the table is tested");
        // The Pocket 1 says its usual name; the X55, whose `compatible` its tree borrows, keeps its own row and the other way
        // round: `model` decides, whichever row comes first in the table.
        let d = identify("MINILOONG Pocket1\0", b"powkiddy,x55\0rockchip,rk3566\0");
        assert_eq!(d.about_line().as_deref(), Some("MiniLoong Pocket 1 (experimental)"));
        let x55 = identify("Powkiddy x55\0", b"powkiddy,x55\0rockchip,rk3566\0");
        assert_eq!(x55.model.map(|m| m.key()), Some("x55"), "the X55 is not taken for the MiniLoong");
        assert_eq!(x55.about_line().as_deref(), Some("Powkiddy X55 (experimental)"), "the name people know, upper-case X");
        assert_eq!(identify("", b"powkiddy,x55\0rockchip,rk3566\0").model.map(|m| m.key()), Some("x55"), "no model: the X55's compatible");
        assert_eq!(identify("Powkiddy X55\0", b"").model.map(|m| m.key()), Some("x55"));
        assert_eq!(identify("MiniLoong Pocket 1\0", b"").model.map(|m| m.key()), Some("miniloong"), "the name people know works too");
        assert_eq!(identify("Powkiddy RGB10 Max 3\0", b"").model.map(|m| m.key()), Some("rgb10max3"), "the name people know works too");
        assert_eq!(identify("Powkiddy RGB10MAX3\0", b"powkiddy,rgb10max3\0").about_line().as_deref(), Some("Powkiddy RGB10 Max 3 (experimental)"));
        // The RG353P's own tree stays the RG353P; trees of the image without a profile stay unknown.
        assert_eq!(identify("Anbernic RG353P\0", b"anbernic,rg353p\0").model.map(|m| m.key()), Some("rg353p"));
        for (model, compatible) in [("Powkiddy x35s\0", &b"powkiddy,x35s\0rockchip,rk3566\0"[..]), ("Anbernic RG DS\0", b"anbernic,rg-ds\0rockchip,rk3568\0")] {
            assert_eq!(identify(model, compatible).model, None, "{model}");
        }
        // The RG DS Plus keeps its own profile.
        assert_eq!(identify("Anbernic RG DS Plus\0", b"anbernic,rg-ds-plus\0rockchip,rk3568\0").model, Some(Model::RgDsPlus));
    }

    /// The installers keep their own lists of the models (shell, no Rust): the same names as `H700_BOARDS`, in the same order.
    #[test]
    fn the_installers_accept_exactly_the_h700_models_of_the_table() {
        fn list(text: &str, var: &str) -> Vec<String> {
            let line = text.lines().find(|l| l.trim_start().starts_with(var)).unwrap_or_else(|| panic!("{var} missing"));
            let value = line.split_once('=').unwrap().1.trim().trim_matches('"');
            value.split('|').filter(|n| !n.is_empty()).map(str::to_string).collect()
        }
        let want: Vec<String> = H700_BOARDS.iter().map(|b| b.name.to_string()).collect();
        assert!(want.iter().any(|n| n == "Anbernic RG CubeXX"), "the square CubeXX is installed like the others");
        let install = include_str!("../deploy/package/install.sh");
        assert_eq!(list(install, "MODELS_H700="), want, "deploy/package/install.sh MODELS_H700");
        let hook = include_str!("../deploy/fat/mount-storage.sh.in");
        assert_eq!(list(hook, "pu_h700_models="), want, "deploy/fat/mount-storage.sh.in pu_h700_models");
        // RK3566: the RG DS Plus, then `RK3566_BOARDS` by their trees' `model` (`rk3566_tree_model`: "MINILOONG Pocket1").
        let want: Vec<String> = std::iter::once(Model::RgDsPlus.name()).chain(RK3566_BOARDS.iter().map(crate::device_model::rk3566_tree_model)).map(str::to_string).collect();
        assert!(want.iter().any(|n| n == "MINILOONG Pocket1"), "the installers compare the tree's model");
        assert_eq!(list(install, "MODELS_RK3566="), want, "deploy/package/install.sh MODELS_RK3566");
        assert_eq!(list(hook, "pu_rk3566_models="), want, "deploy/fat/mount-storage.sh.in pu_rk3566_models");
        // RK3326: `RK3326_BOARDS`.
        let want: Vec<String> = RK3326_BOARDS.iter().map(|b| b.name.to_string()).collect();
        assert_eq!(list(install, "MODELS_RK3326="), want, "deploy/package/install.sh MODELS_RK3326");
        assert_eq!(list(hook, "pu_rk3326_models="), want, "deploy/fat/mount-storage.sh.in pu_rk3326_models");
        // RK3576: the RG Vita Pro, its image's only handheld.
        let want = vec![Model::RgVitaPro.name().to_string()];
        assert_eq!(list(install, "MODELS_RK3576="), want, "deploy/package/install.sh MODELS_RK3576");
        assert_eq!(list(hook, "pu_rk3576_models="), want, "deploy/fat/mount-storage.sh.in pu_rk3576_models");
    }

    /// ROCKNIX's R36S tree (`rk3326-gameconsole-r36s.dts`, tag 20261001), which the RK3326 card boots by name: the R36S
    /// profile with what a player notices (640x480, two sticks, a second card slot, no fan, no touch, no Wi-Fi promised,
    /// plain letters), the slow chip's game rules; the R33S tree (ROCKNIX's U-Boot script's guess for an R36S) stays unknown.
    #[test]
    fn the_r36s_is_told_by_rocknix_r36s_tree_and_says_what_it_has() {
        let d = identify("Game Console R36S\0", b"gameconsole,r35s\0gameconsole,r36s\0rockchip,rk3326\0");
        let m = d.model.expect("the R36S tree has a profile");
        assert!(matches!(m, Model::Rk3326(b) if b.key == "r36s"), "{m:?}");
        assert_eq!(identify("Game Console R36S\0", b"").model, Some(m), "the model alone says the same");
        assert_eq!(identify("", b"gameconsole,r36s\0rockchip,rk3326\0").model, Some(m), "the compatible alone too");
        assert_eq!(from_override("r36s").model, Some(m));
        assert!(m.is_rk3326() && m.small_chip() && m.h700_class() && !m.is_h700() && !m.is_rk3566());
        assert!(d.experimental() && !d.screen_off_only() && !d.is_sm8550());
        assert_eq!(d.screen(), (640, 480));
        assert!(d.has_sticks() && d.has_second_card_slot() && !d.has_fan() && !d.has_lid() && !d.has_touch());
        assert!(!d.has_wifi(), "no Wi-Fi by the maker's specification: no page promises it");
        assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo);
        assert_eq!(d.about_line().as_deref(), Some("Game Console R36S (experimental)"));
        for (model, compatible) in [
            ("Game Console R33S\0", &b"gameconsole,r33s\0rockchip,rk3326\0"[..]),
            ("Anbernic RG351M\0", b"anbernic,rg351m\0rockchip,rk3326\0"),
            // ROCKNIX's RG351V tree has no pad node: no profile (docs/SD-IMAGE-RK3326.md).
            ("Anbernic RG351V\0", b"anbernic,rg351v\0rockchip,rk3326\0"),
            ("ODROID-GO Advance\0", b"hardkernel,rk3326-odroid-go2\0rockchip,rk3326\0"),
        ] {
            assert_eq!(identify(model, compatible).model, None, "{model}");
        }
        // dArkOS's R36S row stays the port's (an H700-shaped row, found by start.sh), not this one.
        assert_ne!(from_override("darkos-r36s").model, Some(m));
    }

    /// ROCKNIX's RG Vita Pro tree (`rk3576-anbernic-rg-vita-pro.dts`, 20261101, read from the RK3576 card's FAT), the only one of
    /// its RK3576 image: the profile with what a player notices (1920x1080 on a 5.46" panel, so type comes out at the same
    /// millimetres as elsewhere; two sticks with lights, two card slots, touch, Wi-Fi, no fan page, plain letters, HOME as the
    /// pause key, no Android boot entry in the power menu) and the full games of a big chip; another RK3576 board stays unknown.
    #[test]
    fn the_rg_vita_pro_is_told_by_rocknix_tree_and_says_what_it_has() {
        let d = identify("Anbernic RG Vita Pro\0", b"anbernic,rg-vita-pro\0rockchip,rk3576\0");
        assert_eq!(d.model, Some(Model::RgVitaPro));
        assert_eq!(identify("Anbernic RG Vita Pro\0", b"").model, Some(Model::RgVitaPro), "the model alone says the same");
        assert_eq!(identify("", b"anbernic,rg-vita-pro\0rockchip,rk3576\0").model, Some(Model::RgVitaPro), "the compatible alone too");
        assert_eq!(from_override("rg-vita-pro").model, Some(Model::RgVitaPro));
        let m = Model::RgVitaPro;
        assert!(!m.small_chip() && !m.h700_class() && !m.is_rk3566() && !m.large_audio_quantum());
        assert!(d.experimental() && !m.beta() && !m.played_on() && !d.screen_off_only() && !d.is_sm8550());
        assert_eq!(d.screen(), (1920, 1080));
        let ppmm = 1920f32.hypot(1080.0) / (5.46 * 25.4);
        assert!((ppmm - 15.9).abs() < 0.1, "{ppmm} px a millimetre");
        assert_eq!(m.panel_inches(), Some(5.46));
        assert!(d.has_sticks() && d.offers_stick_lights() && d.has_second_card_slot() && d.has_touch() && d.has_wifi());
        assert!(!d.has_fan() && !d.has_lid() && !d.rocknix_fan() && !d.android_beside());
        assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo);
        assert_eq!(pause_key_for(Some(m)), "HOME");
        assert_eq!(d.about_line().as_deref(), Some("Anbernic RG Vita Pro (experimental)"));
        assert_eq!(m.key(), "rg-vita-pro");
        for (model, compatible) in [
            ("Rockchip RK3576 EVB\0", &b"rockchip,rk3576-evb1-v10\0rockchip,rk3576\0"[..]),
            ("Anbernic RG Vita\0", b"anbernic,rg-vita\0sprd,ums512\0"),
        ] {
            assert_eq!(identify(model, compatible).model, None, "{model}");
        }
    }

    /// The handhelds of ROCKNIX's RK3326 image b (pins-rk3326.sh, docs/SD-IMAGE-RK3326.md): each card boots its model's tree by
    /// name, and each tree's `model` and `compatible` (ROCKNIX 20261101, read from the card's FAT) find its row; `model` alone
    /// and `compatible` alone too, as on the R36S. What a player notices: the screen, sticks, two card slots, no fan, no touch,
    /// no Wi-Fi promised, plain letters, the slow chip's game rules, and a first start that says it is untested.
    #[test]
    fn the_rk3326_image_b_handhelds_are_told_by_their_rocknix_trees() {
        for (key, model, compatible) in [
            ("g350", "BatleXP G350", &b"batlexp,g350\0rockchip,rk3326\0"[..]),
            ("eeclone", "Generic EE clone", b"gameconsole,eeclone\0rockchip,rk3326\0"),
            ("rgb20s", "Powkiddy RGB20S", b"powkiddy,rgb20s\0rockchip,rk3326\0"),
            ("rgb10x", "Powkiddy RGB10X", b"powkiddy,rk3326-rgb10x\0rockchip,rk3326\0"),
        ] {
            let d = identify(&format!("{model}\0"), compatible);
            let m = d.model.unwrap_or_else(|| panic!("{model}: ROCKNIX's tree has a profile"));
            assert!(matches!(m, Model::Rk3326(b) if b.key == key), "{model}: {m:?}");
            assert_eq!(identify(model, b"").model, Some(m), "{model}: the model alone says the same");
            let first = compatible.split(|c| *c == 0).next().unwrap();
            assert_eq!(identify("", &[first, &b"\0rockchip,rk3326\0"[..]].concat()).model, Some(m), "{model}: the compatible alone too");
            assert_eq!(from_override(key).model, Some(m), "{key}");
            assert!(m.is_rk3326() && m.small_chip() && m.h700_class() && !m.is_h700() && !m.is_rk3566(), "{key}");
            assert!(d.experimental() && !m.played_on() && !m.beta(), "{key}: untested, the first start says so");
            assert_eq!(d.screen(), (640, 480), "{key}");
            assert!(d.has_sticks() && d.has_second_card_slot() && !d.has_fan() && !d.has_lid() && !d.has_touch(), "{key}");
            assert!(!d.offers_stick_lights() && !d.android_beside(), "{key}");
            assert!(!d.has_wifi(), "{key}: no Wi-Fi chip in ROCKNIX's tree, no page promises it");
            assert_eq!(d.prompt_style(), crate::button_prompts::PromptStyle::Nintendo, "{key}");
            assert_eq!(d.about_line().as_deref(), Some(format!("{model} (experimental)").as_str()), "{key}");
            assert_eq!(d.ram_mb(), Some(1024), "{key}");
        }
        // The RK3566's RGB20SX keeps its own row: the RK3326 RGB20S is not it.
        assert_eq!(identify("Powkiddy RGB20SX\0", b"powkiddy,rgb20sx\0rockchip,rk3566\0").model.map(|m| m.key()), Some("rgb20sx"));
        assert_eq!(identify("Powkiddy RGB20S\0", b"powkiddy,rgb20s\0rockchip,rk3326\0").model.map(|m| m.key()), Some("rgb20s"));
    }

    #[test]
    fn a_snapshot_state_can_name_its_device() {
        let (state, d) = snapshot_state("setup:first:device=flip2");
        assert_eq!((state, d.and_then(|d| d.model)), ("setup:first", Some(Model::Flip2)));
        assert_eq!(snapshot_state("about").0, "about");
        assert!(snapshot_state("about").1.is_none());
    }

    #[test]
    fn the_override_takes_short_names_and_model_strings() {
        assert_eq!(from_override("rp5").model, Some(Model::Pocket5));
        assert_eq!(from_override("RP5-Visionox").panel, Panel::Visionox);
        assert_eq!(from_override("flip2").model, Some(Model::Flip2));
        assert_eq!(from_override("mini").model, Some(Model::MiniV1));
        assert_eq!(from_override("miniv2").model, Some(Model::MiniV2));
        assert_eq!(from_override("Retroid Pocket Flip2").model, Some(Model::Flip2));
        assert_eq!(from_override("something else").model, None);
    }
}

#[cfg(feature = "brick")]
pub fn brick() -> bool {
    matches!(current().model, Some(Model::Brick(_)))
}

/// The name printed on the key that pauses a game and opens quick settings on the shelf (`Button::Mode`, or
/// Android's `Button::Back` on handhelds where Android intercepts `KEYCODE_HOME`): Settings ›
/// Help & tools › Shortcuts, the shelf footer and the Tour say it. Android TV keeps HOME (Guide key and remote sheet).
pub fn pause_key() -> &'static str {
    pause_key_in(android_profile(), crate::tv_mode::on(), current().model)
}

/// [`pause_key`] for explicit platform flags (for unit tests).
pub fn pause_key_in(android: bool, tv: bool, model: Option<Model>) -> &'static str {
    if android {
        if tv { "HOME" } else { "BACK" }
    } else {
        pause_key_for(model)
    }
}

/// [`pause_key`] for `model`, from what makes that key `Button::Mode` (the card said HOME on the H700,
/// RK3326 and RK3566 handhelds, which have no key printed HOME):
/// - Brick: MENU (`i18n::brick_text` turns every HOME into MENU there).
/// - H700 (`H700 Gamepad`): MENU, BTN_MODE (tests/fixtures/input/rg35xx-plus.json, captured on an RG35XX Plus).
/// - RK3566: the F key or the right stick's click, as `rk3566_home` maps it (`pad::linux::rk3566_home_key`).
/// - RK3326 (ROCKNIX): FN is BTN_MODE on the R36S, the EE clones and the RGB20S, the F key on the G350, the "-" key on the
///   RGB10X (`RK3326_BOARDS`, docs/DEVICES.md "RK3326").
/// - RG DS Plus: the F key is BTN_MODE in its tree (docs/DEVICES.md, not checked on the device).
/// - The dArkOS port (`darkos::BOARDS`, H700-shaped rows): F (BTN_MODE of `retrogame_joypad`) on the RG353M/V, RG503 and
///   MiniLoong; on the RK3326's `GO-Super Gamepad` FN (708) on the R36S family and R3 (707, dArkOS's own hotkey) on the
///   others (`darkos::pad_button`); R3 on the RGB30, which has no F key (`pad::linux::home_for`). HOME on the square R36
///   models: FN and R3 both open the menu there, and which one the case shows is not known yet.
/// - RG Vita Pro: HOME, the tree's `adc-keys-home` (InputPlumber's F1, `pad::linux` makes it HOME), and its BTN_MODE key.
/// - HOME everywhere else: the Retroid and AYN pads print it, and it stays where the key isn't known yet (RG556, RG Rotate,
///   dArkOS's RK2023 and generic row, an unknown handheld).
pub fn pause_key_for(model: Option<Model>) -> &'static str {
    match model {
        #[cfg(feature = "brick")]
        Some(Model::Brick(_)) => "MENU",
        Some(Model::H700(b)) if b.key.starts_with("darkos-") => match b.key {
            "darkos-rg353m" | "darkos-rg353v" | "darkos-rg503" | "darkos-miniloong" => "F",
            "darkos-r36s" => "FN",
            "darkos-rg351mp" | "darkos-g350" | "darkos-a10mini" | "darkos-rgb10" | "darkos-rgb30" => "R3",
            _ => "HOME",
        },
        Some(Model::H700(_)) => "MENU",
        Some(Model::Rk3566(b)) => match rk3566_home(b) {
            Rk3566Home::FKey => "F",
            Rk3566Home::RightStickClick => "R3",
        },
        Some(Model::Rk3326(b)) => match b.key {
            "g350" => "F",
            "rgb10x" => "-",
            _ => "FN",
        },
        Some(Model::RgDsPlus) => "F",
        _ => "HOME",
    }
}

/// A TrimUI handheld whose lights pocket-ui drives (`brick_profile::Board::leds`): the Brick, the Brick Pro and the Smart
/// Pro S. False outside the `brick` build.
pub fn trimui_leds() -> bool {
    #[cfg(feature = "brick")]
    { matches!(current().model, Some(Model::Brick(b)) if b.leds()) }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// Running as the dArkOS port, whose native games and signed updater belong to its own host.
pub fn darkos_port() -> bool {
    #[cfg(feature = "brick")]
    { crate::darkos::host() }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// The start script owns the TV on this host (BaseOS, PaperPlane): it picks the screen, its mode and its sound, and starts
/// pocket-ui anew for every plug or pull.
pub fn launcher_switches_tv() -> bool {
    crate::card_host::here()
}

/// Running on BaseOS for Anbernic H700 (`src/baseos.rs`, `POCKETUI_HOST=baseos`). False outside the `brick` build.
/// Only for what BaseOS's own kernel and system do: its governor, `hallkey`, `ahubhdmi`, the UART lights, `.bosupd`. For
/// what follows from pocket-ui being the card's only frontend, ask `card_host`.
pub fn baseos_host() -> bool {
    #[cfg(feature = "brick")]
    { crate::baseos::host() }
    #[cfg(not(feature = "brick"))]
    { false }
}

#[cfg(test)]
mod pocket_sync_row_tests {
    /// Pocket-to-Pocket sync finds the saves where each system keeps them: beside the games on ROCKNIX, in pocket-core's
    /// own folder on the Brick and dArkOS (`app_pocket_sync::card_layout`), where the player keeps them in Android's
    /// handheld view (`pocket_sync::Layout::android`). Its row is there on every one (0.6.0), off until switched on.
    #[test]
    fn the_pockets_row_is_on_every_system() {
        assert!(!super::hides_in("pocket_sync", true, false, false));
        assert!(!super::hides_in("pocket_sync", true, false, true), "Android's handheld view has it");
    }
}

#[cfg(test)]
mod pause_key_tests {
    use super::*;

    /// The shelf's hints and Shortcuts name the key printed on the handheld in your hands (HOME on an
    /// RG35XX, whose key says MENU). Every family gets its proven word, and the word is the key the pad code turns into
    /// `Button::Mode`.
    #[test]
    fn every_family_names_the_key_printed_on_it() {
        for b in H700_BOARDS {
            assert_eq!(pause_key_for(Some(Model::H700(b))), "MENU", "{}", b.name);
        }
        for b in RK3566_BOARDS {
            let want = match b.key {
                "rgb30" | "rgb20sx" | "rk2023" | "rgb10max3" | "rgb20-pro" | "x55" => "R3",
                _ => "F",
            };
            assert_eq!(pause_key_for(Some(Model::Rk3566(b))), want, "{}", b.name);
        }
        for b in RK3326_BOARDS {
            let want = match b.key {
                "g350" => "F",
                "rgb10x" => "-",
                _ => "FN",
            };
            assert_eq!(pause_key_for(Some(Model::Rk3326(b))), want, "{}", b.name);
        }
        assert_eq!(pause_key_for(Some(Model::RgDsPlus)), "F");
        for m in [Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::PocketClassic, Model::Flip2, Model::Pocket6, Model::Nova, Model::Odin2, Model::Odin2Mini, Model::Odin2Portal, Model::Rg556, Model::RgRotate] {
            assert_eq!(pause_key_for(Some(m)), "HOME", "{m:?}");
        }
        assert_eq!(pause_key_for(None), "HOME", "an unknown handheld");
        // By the override names the cards and snapshots use.
        for (name, want) in [("rg35xx-plus", "MENU"), ("rgcubexx", "MENU"), ("r36s", "FN"), ("rg353v", "F"), ("rgb30", "R3"), ("miniv2", "HOME"), ("rg556", "HOME")] {
            assert_eq!(pause_key_for(from_override(name).model), want, "{name}");
        }
        assert_eq!(pause_key_in(true, false, None), "BACK", "Android handheld uses BACK");
        assert_eq!(pause_key_in(true, true, None), "HOME", "Android TV keeps HOME");
        assert_eq!(pause_key_in(false, false, Some(Model::MiniV2)), "HOME", "Linux Mini V2 keeps HOME");
    }

    /// The RK3566 words follow the mapping itself: the key named is the one `rk3566_home_key` makes HOME.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_rk3566_word_is_the_key_the_pad_maps() {
        use evdev::KeyCode;
        for b in RK3566_BOARDS {
            let code = match pause_key_for(Some(Model::Rk3566(b))) {
                "R3" => KeyCode::BTN_THUMBR,
                "F" => KeyCode::KEY_F1,
                other => panic!("{}: {other}", b.name),
            };
            assert_eq!(crate::pad::linux::rk3566_home_key(Some(rk3566_home(b)), code), Some(crate::pad::Button::Mode), "{}", b.name);
        }
    }

    /// The dArkOS port's rows: F where `retrogame_joypad`'s BTN_MODE is the F key, FN or R3 on the `GO-Super Gamepad`
    /// (`darkos::pad_button`: 708 and 707 are HOME), HOME where the key isn't known.
    #[cfg(feature = "brick")]
    #[test]
    fn the_darkos_rows_name_their_hotkey() {
        for b in crate::darkos::BOARDS {
            let want = match b.key {
                "darkos-rg353m" | "darkos-rg353v" | "darkos-rg503" | "darkos-miniloong" => "F",
                "darkos-r36s" => "FN",
                "darkos-rg351mp" | "darkos-g350" | "darkos-a10mini" | "darkos-rgb10" | "darkos-rgb30" => "R3",
                _ => "HOME",
            };
            assert_eq!(pause_key_for(Some(Model::H700(b))), want, "{}", b.key);
        }
        assert_eq!(crate::darkos::pad_button("GO-Super Gamepad", 707), Some(crate::pad::Button::Mode), "R3 is HOME there");
        assert_eq!(crate::darkos::pad_button("GO-Super Gamepad", 708), Some(crate::pad::Button::Mode), "FN is HOME there");
        for b in crate::brick_profile::Board::ALL {
            assert_eq!(pause_key_for(Some(Model::Brick(b))), "MENU", "{}", b.name());
        }
    }
}

#[cfg(test)]
mod handheld_visibility_tests {
    use super::*;
    use crate::handheld_profile::HandheldCaps;

    /// Contextual visibility: Lower screen appears only when the handheld has two displays, and stick LEDs stay hidden
    /// on stickless handhelds (such as RG Rotate and Retroid Pocket Classic).
    #[test]
    fn contextual_visibility_follows_handheld_capabilities() {
        let rotate = HandheldCaps::from_android("Anbernic", "RG Rotate", "rgrotate", (720, 720));
        let classic = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic", "rp_classic", (1240, 1080));
        let duo = HandheldCaps::from_android("Retroid", "Retroid Pocket Duo", "", (1920, 1080));
        let rg556 = HandheldCaps::from_android("Anbernic", "RG556", "", (1920, 1080));

        assert!(!rotate.offers_lower_screen(false));
        assert!(!classic.offers_lower_screen(false));
        assert!(!rg556.offers_lower_screen(false));
        assert!(duo.offers_lower_screen(false));

        // On Linux: stickless profiles hide LEDs; stick profiles show LEDs.
        assert!(hides_in("leds", rotate.has_sticks, false, false));
        assert!(hides_in("leds", classic.has_sticks, false, false));
        assert!(!hides_in("leds", rg556.has_sticks, false, false));
        assert!(!hides_in("leds", duo.has_sticks, false, false));

        // On Android without a live second display, Lower screen is hidden.
        assert!(hides_with("lower_screen", true, false, true, false));
        // With a live second display (such as Retroid Pocket Duo's lower screen), Lower screen becomes visible.
        assert!(!hides_with("lower_screen", true, false, true, true));
    }
}
