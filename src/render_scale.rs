//! Options → Picture → Resolution for the 3D systems pocket-core plays itself (N64, PSP, Dreamcast, PlayStation, Nintendo DS): how many times the
//! console's own resolution the core draws at. The same row, words and "takes effect the next time the game starts" as the
//! Resolution of PS2, GameCube, Wii and Xbox (`emu_settings`), kept per console with the usual per-game override
//! (`options::GameSettings`), and read by pocket-core when the game starts (`core_options`, the core's own option).
//!
//! Which factors a handheld gets is measured, per chip class (docs/HOST.md, "Resolution of the 3D systems"): the highest
//! factor that held full speed with headroom is the default, the highest that held full speed at all is the last choice
//! (PlayStation: Original stays the default, its 2x is a renderer trick that drops pictures in some games).
//! Chips not measured keep what they had (no row, the core's option untouched): the H700, RK3566 and RK3326 handhelds, the RG
//! Vita Pro's RK3576 (Mali-G52 MC3 on Panfrost, not measured yet)
//! (their N64 and Dreamcast stay on ROCKNIX's emulators anyway, `hostsys::H700_STAYS_ON_ROCKNIX`; PSP plays at the core's own
//! 480x272 there, by default standalone on the RK3326), the SM4450 Classic,
//! computers and unknown handhelds.

use crate::device::Model;

/// The Picture row's key in the game settings files.
pub const KEY: &str = "resolution";

/// What a chip class offers for one system: the default factor and the highest one offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub default: u8,
    pub max: u8,
}

/// The chip classes with measured numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Snapdragon 865 (Adreno 650): Retroid Pocket Mini V2 (measured), Mini, Pocket 5, Flip 2.
    Sm8250,
    /// Snapdragon 8 Gen 2 / 8 Gen 3 / 8 Elite / G3x Gen 2 / Retroid Pocket Duo (CQ7790S): Adreno 740+ class.
    /// Offered up to 4x on the 3D systems whose cores support it (2x default).
    Sm8550,
    /// Unisoc T820 (4x Cortex-A76 + 4x Cortex-A55, Mali-G57 MC4): the Anbernic RG556 on pocket-ui OS for RG556. Not measured,
    /// so no system has a row yet (`range` is None for all of them, the core's own option stays); it is a class of its own,
    /// not the SM8250's, because its GPU is a Mali on Panfrost, not an Adreno.
    T820,
    /// Unisoc T618 (2x Cortex-A75 + 6x Cortex-A55, Mali-G52 MC2 on Panfrost): the Anbernic RG Rotate. Not measured, so no
    /// system has a row yet (until measured on the device), like the T820; its own class because its GPU is a far smaller Mali.
    T618,
}

/// The chip class of a handheld, None where the row stays out.
pub fn class(model: Option<Model>) -> Option<Class> {
    match model? {
        Model::MiniV2 | Model::MiniV1 | Model::Pocket5 | Model::Flip2 => Some(Class::Sm8250),
        Model::Pocket6 | Model::Nova | Model::Odin2 | Model::Odin2Mini | Model::Odin2Portal => Some(Class::Sm8550),
        Model::Rg556 => Some(Class::T820),
        Model::RgRotate => Some(Class::T618),
        _ => None,
    }
}

/// The factors of a system on a chip class; None: the system has no row there.
pub fn range(class: Class, system: &str) -> Option<Range> {
    let r = |default, max| Some(Range { default, max });
    match (class, system) {
        // Measured on the Mini V2, 16.11.2026 (docs/HOST.md, "Resolution of the 3D systems"). N64: 2x paces frames as
        // Original does in all three games; 3x held full speed but Zelda's frames came less even (p99 19-20 ms); 4x
        // uneven in all three. PSP: clean up to 4x in Bomberman, but that is a light game and no heavy one could be
        // measured, so 2x (about the screen's width) and 3x at most. Dreamcast (Sonic Adventure 2, 70 % CPU): 2x
        // like Original; 3x made the GPU clock up.
        (Class::Sm8250, "n64") => r(2, 3),
        (Class::Sm8250, "psp") => r(2, 3),
        (Class::Sm8250, "dreamcast") => r(2, 2),
        (Class::Sm8550, "n64") => r(2, 4),
        (Class::Sm8550, "psp") => r(2, 4),
        (Class::Sm8550, "dreamcast") => r(2, 4),
        // PCSX-ReARMed's Enhanced Resolution (2x, NEON renderer): Crash Bandicoot 2 at full speed (CPU 20 → 40 %), but its
        // pause screen lost the game picture behind it (black). Offered, not the default.
        (Class::Sm8250 | Class::Sm8550, "psx") => r(1, 2),
        // Nintendo DS with DSperate (Linux and Android both build its Vulkan GPU 3D raster, `scripts/dsperate/vk-nx.patch`):
        // its GPU 3D raster loads libvulkan at runtime, draws 3D at the factor and merges it with the 2D layers into one picture
        // (`core_option`), falling back cleanly to 1x CPU rendering when a device has no Vulkan. melonDS DS has no row.
        (Class::Sm8250, "nds") if DS_GPU => r(2, 3),
        (Class::Sm8550, "nds") if DS_GPU => r(2, 4),
        // Nintendo 3DS (Azahar) and GameCube / Wii (Dolphin) in the Android player (Vulkan with GLES 3.2 fallback):
        // 2x default up to 3x on SM8250, 2x default up to 4x on SM8550 / Retroid Pocket Duo (CQ7790S).
        (Class::Sm8250, "3ds" | "gamecube" | "wii") => r(2, 3),
        (Class::Sm8550, "3ds" | "gamecube" | "wii") => r(2, 4),
        _ => None,
    }
}

/// The chip class of an Android handheld from its system properties: `ro.soc.model` (Android 12 and later, e.g.
/// "SM8250", "SM8550", "CQ7790S", "SM8650", "SM8750", "SG8275P") or, where that is empty, `ro.board.platform`
/// (Qualcomm's code name: "kona" for SM8250; "kalama", "pineapple", "sun" for the Adreno 740+ class). Android's
/// app sandbox can't read the device tree `device::current` reads on Linux, so the class comes from here; the same classes,
/// the same numbers. Any other chip (MediaTek, Unisoc, an older Snapdragon, a phone with an unmeasured SoC) gets no row
/// and keeps the core's own option, as an unmeasured handheld does on Linux.
pub fn android_class(soc_model: &str, platform: &str) -> Option<Class> {
    let soc = soc_model.trim().to_ascii_uppercase();
    let platform = platform.trim().to_ascii_lowercase();
    // SM8250-AB/-AC (Snapdragon 865/870) report as SM8250 too.
    if soc.starts_with("SM8250") || (soc.is_empty() && platform == "kona") {
        Some(Class::Sm8250)
    } else if soc.starts_with("SM8550")
        || soc.starts_with("CQ7790")
        || soc.starts_with("SM8650")
        || soc.starts_with("SM8750")
        || soc.starts_with("SG8275")
        || soc.starts_with("QCS8550")
        || soc.contains("G3X GEN 2")
        || soc.contains("G3XGEN2")
        || (soc.is_empty() && matches!(platform.as_str(), "kalama" | "pineapple" | "sun"))
    {
        Some(Class::Sm8550)
    } else {
        None
    }
}

/// This handheld's chip class: on Android from its system properties ([`android_class`]), elsewhere from the board
/// (`device::current`, which `POCKETUI_DEVICE` overrides for tests and snapshots).
pub fn here_class() -> Option<Class> {
    #[cfg(target_os = "android")]
    {
        static CLASS: std::sync::OnceLock<Option<Class>> = std::sync::OnceLock::new();
        *CLASS.get_or_init(|| {
            // QA: the emulator reports no Snapdragon; `adb shell setprop debug.pocketui.soc SM8250` lets it stand in for one
            // (only the shell can set debug.* properties; nothing in a release sets it).
            let qa = android_property("debug.pocketui.soc");
            let soc = if qa.is_empty() { android_property("ro.soc.model") } else { qa };
            android_class(&soc, &android_property("ro.board.platform"))
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        class(crate::device::current().model)
    }
}

/// A system property, "" when unset (bionic's `__system_property_get`).
#[cfg(target_os = "android")]
pub fn android_property(name: &str) -> String {
    extern "C" {
        fn __system_property_get(name: *const std::ffi::c_char, value: *mut std::ffi::c_char) -> std::ffi::c_int;
    }
    let Ok(name) = std::ffi::CString::new(name) else { return String::new() };
    // PROP_VALUE_MAX is 92 bytes, the terminating zero included.
    let mut value = [0 as std::ffi::c_char; 92];
    let n = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    if n <= 0 {
        return String::new();
    }
    let bytes: Vec<u8> = value[..(n as usize).min(91)].iter().map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The factors of a system on a chip class for a specific core; None: the system has no row there.
/// SwanStation draws PlayStation 3D in hardware (GLES3 / Vulkan) cleanly from 1x to 4x, while PCSX ReARMed keeps
/// its 1x..2x Enhanced Resolution range.
pub fn range_for_core(class: Class, system: &str, core: &str) -> Option<Range> {
    match (class, system, core) {
        (Class::Sm8250 | Class::Sm8550, "psx", "swanstation") => Some(Range { default: 2, max: 4 }),
        _ => range(class, system),
    }
}

/// [`range`] on this handheld.
pub fn here(system: &str) -> Option<Range> {
    here_class().and_then(|c| range(c, system))
}

/// [`range_for_core`] on this handheld, restricted to cores that actually implement the Resolution option
/// (e.g. DSperate for DS, never melonDS DS; SwanStation 1x..4x vs PCSX ReARMed 1x..2x on PlayStation).
pub fn here_for_core(system: &str, core: &str) -> Option<Range> {
    here_class()
        .and_then(|c| range_for_core(c, system, core))
        .filter(|_| core_option(core, 1).is_some())
}

/// Whether this build's DSperate ships with its Vulkan GPU 3D raster (both Linux and Android).
pub const DS_GPU: bool = true;

/// The Picture row's values, by factor (Original, 2x, 3x, 4x).
pub const VALUES: [&str; 4] = ["1", "2", "3", "4"];

/// Whether the row offers `value` with this range: the factors up to the highest that ran at full speed.
pub fn offers(range: Option<Range>, value: &str) -> bool {
    range.is_some_and(|r| value.parse::<u8>().is_ok_and(|f| f >= 1 && f <= r.max))
}

/// The row's value when nobody chose one (the console's starting value), None where the row isn't there.
pub fn default_value(range: Option<Range>) -> Option<&'static str> {
    range.map(|r| VALUES[usize::from(r.default.clamp(1, 4)) - 1])
}

/// The core's own option for a factor: the key and the value pocket-core sets before the game loads. `core` is the core's
/// id (`core_options::core_id`); a factor of a system whose core isn't this one sets nothing.
pub fn core_option(core: &str, factor: u8) -> Option<(&'static str, String)> {
    let f = u32::from(factor.max(1));
    match core {
        // GLideN64's "native resolution factor": the N64's own 320x240 times this. 0 would mean the window size below.
        "mupen64plus_next" => Some(("mupen64plus-EnableNativeResFactor", f.to_string())),
        // The PSP's 480x272 times this.
        "ppsspp" => Some(("ppsspp_internal_resolution", format!("{}x{}", 480 * f, 272 * f))),
        // The Dreamcast's 640x480 times this.
        "flycast" => Some((FLYCAST_RESOLUTION, format!("{}x{}", 640 * f, 480 * f))),
        "nodosumi" => Some((NODOSUMI_RESOLUTION, format!("{}x{}", 640 * f, 480 * f))),
        // The PlayStation: Enhanced Resolution draws 3D at twice the console's resolution; it has no other factor.
        "pcsx_rearmed" => Some(("pcsx_rearmed_neon_enhancement_enable", if f >= 2 { "enabled" } else { "disabled" }.to_string())),
        // SwanStation: hardware-rendered PlayStation 1 internal resolution scale (1x to 4x).
        "swanstation" => Some((SWANSTATION_RESOLUTION, f.to_string())),
        // The DS's 256x192 a screen times this, both screens; 1 is the core's software renderer as before (scripts/dsperate/vk-nx.patch).
        "dsperate" => Some((DSPERATE_RESOLUTION, f.to_string())),
        // Nintendo 3DS (Azahar): internal resolution scale factor (1x = 400x240, 2x = 800x480, 3x = 1200x720, 4x = 1600x960).
        "azahar" => Some((AZAHAR_RESOLUTION, f.to_string())),
        // GameCube / Wii (Dolphin): internal EFB scale factor (1x = 640x528, 2x = 1280x1056, 3x = 1920x1584, 4x = 2560x2112).
        "dolphin" => Some((DOLPHIN_RESOLUTION, f.to_string())),
        _ => None,
    }
}

/// The resolution option of the game about to start, as pocket-core gives it to the core: the Picture row's value (the
/// game's, else its console's, else this handheld's default), capped at what the handheld offers. None: the row isn't
/// there (nothing changes), or the core is another one.
///
/// `chosen` is the row's saved value, if any. `first` says where it goes among the options: a choice of the row comes
/// before everything (it is the player's latest word on the resolution), the handheld's default after the player's own
/// saved core options, so an Emulator-page choice made before this row existed still holds until the row is changed.
pub fn for_start(range: Option<Range>, core: &str, chosen: Option<&str>) -> Option<StartOption> {
    let range = range?;
    let picked = chosen.and_then(|v| v.parse::<u8>().ok()).filter(|f| (1..=range.max).contains(f));
    let (key, value) = core_option(core, picked.unwrap_or(range.default))?;
    Some(StartOption { key, value, first: picked.is_some() })
}

#[derive(Debug, PartialEq, Eq)]
pub struct StartOption {
    pub key: &'static str,
    pub value: String,
    pub first: bool,
}

impl StartOption {
    /// Puts the option into the core options of the start (the player's saved ones first; whatever is in the list wins
    /// over RetroArch's, which are added beneath later): a choice of the row replaces a saved value of the same key, the
    /// handheld's default goes in only where none is there.
    pub fn place<'a>(&'a self, options: &mut Vec<(&'a str, &'a str)>) {
        // The pinned Android Flycast declares the historical name. Set the same choice under both names.
        let legacy = (self.key == FLYCAST_RESOLUTION).then_some(REICAST_RESOLUTION);
        for key in std::iter::once(self.key).chain(legacy) {
            if self.first {
                options.retain(|(k, _)| *k != key);
            }
            if !options.iter().any(|(k, _)| *k == key) {
                options.insert(0, (key, self.value.as_str()));
            }
        }
    }

    /// Places a handheld default resolution (`!self.first`) into `recommended` without overriding an explicit
    /// game-profile resolution recommendation, covering the Flycast legacy key alias too.
    pub fn place_recommended(&self, recommended: &mut Vec<(String, String)>) {
        let legacy = (self.key == FLYCAST_RESOLUTION).then_some(REICAST_RESOLUTION);
        for key in std::iter::once(self.key).chain(legacy) {
            if !recommended.iter().any(|(k, _)| k == key) {
                recommended.push((key.to_string(), self.value.clone()));
            }
        }
    }
}

/// Whether the Resolution row is there for the system this core plays (the core's id, `core_options::core_id`).
pub fn row_for_core(core: &str) -> bool {
    let system = match core {
        "mupen64plus_next" => "n64",
        "ppsspp" => "psp",
        "flycast" | "nodosumi" => "dreamcast",
        "pcsx_rearmed" | "swanstation" => "psx",
        "dsperate" => "nds",
        "azahar" => "3ds",
        "dolphin" => "gamecube",
        _ => return false,
    };
    here_for_core(system, core).is_some()
}

/// The core option keys the row decides: the Emulator page leaves them out where the row is there (one place for it).
pub const CORE_KEYS: &[&str] = &[
    "mupen64plus-EnableNativeResFactor", "ppsspp_internal_resolution", FLYCAST_RESOLUTION, REICAST_RESOLUTION, NODOSUMI_RESOLUTION,
    "pcsx_rearmed_neon_enhancement_enable", SWANSTATION_RESOLUTION, DSPERATE_RESOLUTION, AZAHAR_RESOLUTION, DOLPHIN_RESOLUTION,
];

const SWANSTATION_RESOLUTION: &str = "swanstation_GPU_ResolutionScale";
const DSPERATE_RESOLUTION: &str = "dsperate_gpu3d_scale";
const AZAHAR_RESOLUTION: &str = "citra_resolution_factor";
const DOLPHIN_RESOLUTION: &str = "dolphin_efb_scale";

const FLYCAST_RESOLUTION: &str = "flycast_internal_resolution";
const REICAST_RESOLUTION: &str = "reicast_internal_resolution";
const NODOSUMI_RESOLUTION: &str = "nodosumi_internal_resolution";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{H700_BOARDS, RK3566_BOARDS};

    #[test]
    fn strong_chips_get_the_row_for_the_3d_systems_and_weak_ones_keep_theirs() {
        for m in [Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::Flip2, Model::Odin2Mini, Model::Pocket6] {
            let c = class(Some(m)).expect("strong chip");
            for sys in ["n64", "psp", "dreamcast", "psx"] {
                let r = range(c, sys).unwrap_or_else(|| panic!("{m:?} {sys}"));
                assert!(r.default >= 1 && r.default <= r.max, "{m:?} {sys} {r:?}");
            }
            for sys in ["gba", "snes", "ps2", "saturn"] {
                assert_eq!(range(c, sys), None, "{m:?} {sys}: no row");
            }
            // DS (DSperate's GPU raster): Original to 3x on SM8250, Original to 4x on SM8550+, 2x to start with.
            let ds_max = if c == Class::Sm8550 { 4 } else { 3 };
            assert_eq!(range(c, "nds"), DS_GPU.then_some(Range { default: 2, max: ds_max }), "{m:?} nds");
        }
        assert!(DS_GPU, "both Linux and Android build DSperate with its Vulkan GPU 3D raster");
        assert_eq!(range(Class::Sm8550, "n64"), Some(Range { default: 2, max: 4 }));
        assert_eq!(range(Class::Sm8550, "psp"), Some(Range { default: 2, max: 4 }));
        assert_eq!(range(Class::Sm8550, "dreamcast"), Some(Range { default: 2, max: 4 }));
        assert_eq!(range(Class::Sm8550, "psx"), Some(Range { default: 1, max: 2 }));
        assert_eq!(range(Class::Sm8550, "nds"), Some(Range { default: 2, max: 4 }));
        assert_eq!(range(Class::Sm8250, "nds"), Some(Range { default: 2, max: 3 }));
        // The RG556's T820 is a class of its own with no numbers yet: no row for any system, no Mode 7 HD.
        assert_eq!(class(Some(Model::Rg556)), Some(Class::T820));
        for sys in ["n64", "psp", "dreamcast", "psx", "snes", "gba", "nds"] {
            assert_eq!(range(Class::T820, sys), None, "T820 {sys}: not measured");
        }
        assert_eq!(crate::mode7_hd::offer(Some(Class::T820), (1920, 1080)), None);
        // The RG Rotate's T618 likewise (until measured on the device): the core's own option stays, no Mode 7 HD.
        assert_eq!(class(Some(Model::RgRotate)), Some(Class::T618));
        for sys in ["n64", "psp", "dreamcast", "psx", "snes", "gba", "nds"] {
            assert_eq!(range(Class::T618, sys), None, "T618 {sys}: not measured");
        }
        assert_eq!(crate::mode7_hd::offer(Some(Class::T618), (720, 720)), None);
        // Weak or unmeasured chips: no row, nothing set, whatever the system.
        let weak = [Some(Model::H700(&H700_BOARDS[0])), Some(Model::Rk3566(&RK3566_BOARDS[0])), Some(Model::RgDsPlus), Some(Model::PocketClassic), None];
        for m in weak {
            assert_eq!(class(m), None, "{m:?}");
        }
    }

    #[test]
    fn android_handhelds_get_their_class_from_the_chip_and_others_none() {
        // Retroid Pocket Mini V2 / 5 / Flip 2 (Android 13): ro.soc.model SM8250, ro.board.platform kona.
        assert_eq!(android_class("SM8250", "kona"), Some(Class::Sm8250));
        assert_eq!(android_class("SM8250-AC", ""), Some(Class::Sm8250));
        // An older Android without ro.soc.model: the platform's code name.
        assert_eq!(android_class("", "kona"), Some(Class::Sm8250));
        assert_eq!(android_class("", "kalama"), Some(Class::Sm8550));
        // AYN Odin 2 family, Retroid Pocket 6 (Snapdragon 8 Gen 2), Retroid Pocket Duo (CQ7790S),
        // Snapdragon 8 Gen 3 (SM8650), Snapdragon 8 Elite (SM8750), and Snapdragon G3x Gen 2 (SG8275P / QCS8550).
        for (soc, platform) in [
            ("SM8550", "kalama"),
            ("SM8550-AC", ""),
            ("CQ7790S", ""),
            ("cq7790s", "kalama"),
            ("CQ7790", ""),
            ("SM8650", "pineapple"),
            ("SM8650-AB", ""),
            ("SM8750", "sun"),
            ("SM8750-AB", ""),
            ("SG8275P", "kalama"),
            ("QCS8550", ""),
            ("Snapdragon G3x Gen 2", ""),
            ("G3xGen2", ""),
            ("", "kalama"),
            ("", "pineapple"),
            ("", "sun"),
        ] {
            assert_eq!(android_class(soc, platform), Some(Class::Sm8550), "{soc} {platform}");
        }
        // Retroid Pocket Duo (CQ7790S): 2x default and up to 4x on DS, 3DS, GameCube, Wii, PSP, N64, Dreamcast (and 1x-2x on PS1).
        let duo = android_class("CQ7790S", "").expect("CQ7790S must map to high-end class");
        for sys in ["nds", "3ds", "gamecube", "wii", "psp", "n64", "dreamcast"] {
            let r = range(duo, sys).unwrap_or_else(|| panic!("CQ7790S {sys}"));
            assert_eq!(r, Range { default: 2, max: 4 }, "CQ7790S {sys}");
            assert!(offers(Some(r), "1") && offers(Some(r), "2") && offers(Some(r), "3") && offers(Some(r), "4"));
        }
        for sys in ["3ds", "gamecube", "wii"] {
            assert_eq!(range(Class::Sm8250, sys), Some(Range { default: 2, max: 3 }), "SM8250 {sys}");
            assert_eq!(range(Class::T820, sys), None, "T820 {sys}");
            assert_eq!(range(Class::T618, sys), None, "T618 {sys}");
        }
        assert_eq!(range(duo, "psx"), Some(Range { default: 1, max: 2 }));
        // Not measured: no row, the core's own option (Dimensity, Unisoc, older Snapdragon, a phone, nothing known).
        for (soc, platform) in [("MT6893", "mt6893"), ("T820", "ums9620"), ("SM6115", "bengal"), ("SM7325", "lahaina"), ("", ""), ("", "kona-x")] {
            assert_eq!(android_class(soc, platform), None, "{soc} {platform}");
        }
        // ro.soc.model wins over the platform: an unmeasured chip is never taken for a measured one by its board.
        assert_eq!(android_class("SM6115", "kona"), None);
        assert_eq!(android_class("MT6893", "kalama"), None);
    }

    #[test]
    fn each_core_gets_its_own_option_for_a_factor() {
        assert_eq!(core_option("mupen64plus_next", 3), Some(("mupen64plus-EnableNativeResFactor", "3".into())));
        assert_eq!(core_option("ppsspp", 2), Some(("ppsspp_internal_resolution", "960x544".into())));
        assert_eq!(core_option("ppsspp", 3), Some(("ppsspp_internal_resolution", "1440x816".into())));
        assert_eq!(core_option("flycast", 1), Some(("flycast_internal_resolution", "640x480".into())));
        assert_eq!(core_option("flycast", 2), Some(("flycast_internal_resolution", "1280x960".into())));
        assert_eq!(core_option("nodosumi", 1), Some(("nodosumi_internal_resolution", "640x480".into())));
        assert_eq!(core_option("nodosumi", 2), Some(("nodosumi_internal_resolution", "1280x960".into())));
        assert_eq!(core_option("parallel_n64", 2), None, "another N64 core: untouched");
        assert_eq!(core_option("pcsx_rearmed", 1), Some(("pcsx_rearmed_neon_enhancement_enable", "disabled".into())));
        assert_eq!(core_option("pcsx_rearmed", 2), Some(("pcsx_rearmed_neon_enhancement_enable", "enabled".into())));
        for f in 1..=4u8 {
            assert_eq!(core_option("swanstation", f), Some(("swanstation_GPU_ResolutionScale", f.to_string())));
        }
        assert_eq!(core_option("dsperate", 2), Some(("dsperate_gpu3d_scale", "2".into())));
        assert_eq!(core_option("dsperate", 3), Some(("dsperate_gpu3d_scale", "3".into())));
        assert_eq!(core_option("dsperate", 4), Some(("dsperate_gpu3d_scale", "4".into())));
        assert_eq!(core_option("dsperate", 1), Some(("dsperate_gpu3d_scale", "1".into())), "Original: the software renderer");
        assert_eq!(core_option("melondsds", 2), None, "melonDS DS: no row, its OpenGL renderer draws stripes");
        for f in 1u8..=4 {
            assert_eq!(core_option("azahar", f), Some(("citra_resolution_factor", f.to_string())));
            assert_eq!(core_option("dolphin", f), Some(("dolphin_efb_scale", f.to_string())));
        }
        for (core, _) in [("mupen64plus_next", 0), ("ppsspp", 0), ("flycast", 0), ("nodosumi", 0), ("pcsx_rearmed", 0), ("swanstation", 0), ("dsperate", 0), ("azahar", 0), ("dolphin", 0)] {
            assert!(CORE_KEYS.contains(&core_option(core, 1).unwrap().0));
        }
        assert!(!row_for_core("melondsds"));
    }

    #[test]
    fn swanstation_scales_up_to_4x_while_pcsx_rearmed_keeps_its_range() {
        for class in [Class::Sm8250, Class::Sm8550] {
            let swan = range_for_core(class, "psx", "swanstation");
            assert_eq!(swan, Some(Range { default: 2, max: 4 }), "{class:?}");
            assert_eq!(range_for_core(class, "psx", "pcsx_rearmed"), Some(Range { default: 1, max: 2 }), "{class:?}");
            assert_eq!(for_start(swan, "swanstation", None), Some(StartOption { key: SWANSTATION_RESOLUTION, value: "2".into(), first: false }));
            for f in 1..=4u8 {
                let s = f.to_string();
                assert!(offers(swan, &s), "{class:?} {f}x");
                assert_eq!(for_start(swan, "swanstation", Some(&s)), Some(StartOption { key: SWANSTATION_RESOLUTION, value: s, first: true }));
            }
            assert_eq!(for_start(swan, "swanstation", Some("5")), Some(StartOption { key: SWANSTATION_RESOLUTION, value: "2".into(), first: false }));
        }
        for class in [Class::T820, Class::T618] {
            assert_eq!(range_for_core(class, "psx", "swanstation"), None, "{class:?}: unmeasured");
        }
    }

    #[test]
    fn the_row_offers_up_to_the_highest_full_speed_factor_and_starts_at_the_default() {
        let n64 = range(Class::Sm8250, "n64");
        let max = n64.unwrap().max;
        for v in VALUES {
            assert_eq!(offers(n64, v), v.parse::<u8>().unwrap() <= max, "{v}");
        }
        assert!(!offers(n64, "0") && !offers(n64, "x") && !offers(None, "1"));
        assert_eq!(default_value(n64), Some(VALUES[usize::from(n64.unwrap().default) - 1]));
        assert_eq!(default_value(None), None, "no row: no starting value");
    }

    #[test]
    fn a_start_gets_the_choice_else_the_default_and_never_more_than_offered() {
        let r = Some(Range { default: 2, max: 3 });
        let n64 = |c| for_start(r, "mupen64plus_next", c);
        assert_eq!(n64(None), Some(StartOption { key: "mupen64plus-EnableNativeResFactor", value: "2".into(), first: false }));
        assert_eq!(n64(Some("1")), Some(StartOption { key: "mupen64plus-EnableNativeResFactor", value: "1".into(), first: true }));
        assert_eq!(n64(Some("3")).unwrap().value, "3");
        // A choice saved on a stronger handheld (the card moved) or a broken file: this handheld's default.
        assert_eq!(n64(Some("4")), Some(StartOption { key: "mupen64plus-EnableNativeResFactor", value: "2".into(), first: false }));
        assert_eq!(n64(Some("x")).unwrap().value, "2");
        assert_eq!(for_start(None, "mupen64plus_next", Some("3")), None, "no row here: the core keeps what it had");
        assert_eq!(for_start(r, "gambatte", None), None);
    }

    #[test]
    fn the_choice_beats_an_old_emulator_page_value_and_the_default_does_not() {
        let key = "mupen64plus-EnableNativeResFactor";
        let old_choice = vec![(key, "4"), ("mupen64plus-rdp-plugin", "gliden64")];
        let r = Some(Range { default: 2, max: 4 });

        let chosen = for_start(r, "mupen64plus_next", Some("3")).unwrap();
        let mut o = old_choice.clone();
        chosen.place(&mut o);
        assert_eq!(o, vec![(key, "3"), ("mupen64plus-rdp-plugin", "gliden64")], "the row's choice, once");

        let default = for_start(r, "mupen64plus_next", None).unwrap();
        let mut o = old_choice.clone();
        default.place(&mut o);
        assert_eq!(o, old_choice, "an Emulator-page choice made before the row stays until the row is changed");

        let mut o = vec![("mupen64plus-rdp-plugin", "gliden64")];
        default.place(&mut o);
        assert_eq!(o[0], (key, "2"), "nothing chosen anywhere: the handheld's default, above RetroArch's 1");
    }
}
