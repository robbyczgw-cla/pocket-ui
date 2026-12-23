//! Four-tier hardware classification (`Low`, `Mid`, `High`, `Ultra`) for automatic per-device and per-game
//! compatibility profiles (`game_profiles`), shared across Linux handhelds and Android.
//!
//! `render_scale::Class` stays strictly limited to chips with measured resolution multipliers. This module builds on
//! `render_scale::Class` and `device::Model` (on Linux) plus `ro.soc.model` / `ro.board.platform` (on Android, with the
//! `debug.pocketui.soc` QA override) to classify every supported handheld and SoC family deterministically.

use crate::device::Model;
use crate::render_scale::{self, Class};

/// Broad performance tier of the running device for choosing compatible default core options and game profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeviceTier {
    /// Entry-level 1 GB boards and budget chips (TrimUI Brick / Smart Pro, Allwinner H700, RK3566, RK3326, RG DS Plus).
    Low,
    /// Mid-range ARM chips (Unisoc T618 / T820, RK3576, Snapdragon 4xx/6xx/older 7xx, Helio G8x/G9x, unknown mid Android).
    Mid,
    /// High-end chips (Snapdragon 865 / SM8250, SD 855/888/8 Gen 1, Dimensity 1100-8400, Tensor, RK3588).
    High,
    /// Flagship chips and desktop/handheld x86_64 PCs (Snapdragon 8 Gen 2+ / SM8550+ / CQ7790S / G3x Gen 2, Dimensity 9xxx, Steam Deck).
    Ultra,
}

impl DeviceTier {
    pub const ALL: [DeviceTier; 4] = [DeviceTier::Low, DeviceTier::Mid, DeviceTier::High, DeviceTier::Ultra];

    /// Lowercase identifier matching `assets/data/game-profiles/*.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceTier::Low => "low",
            DeviceTier::Mid => "mid",
            DeviceTier::High => "high",
            DeviceTier::Ultra => "ultra",
        }
    }

    /// Parses a lowercase or mixed-case tier name.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "low" => Some(DeviceTier::Low),
            "mid" => Some(DeviceTier::Mid),
            "high" => Some(DeviceTier::High),
            "ultra" => Some(DeviceTier::Ultra),
            _ => None,
        }
    }
}

/// Maps a measured `render_scale::Class` to its corresponding `DeviceTier`.
pub fn from_class(class: Class) -> DeviceTier {
    match class {
        Class::Sm8550 => DeviceTier::Ultra,
        Class::Sm8250 => DeviceTier::High,
        Class::T820 | Class::T618 => DeviceTier::Mid,
    }
}

/// Classifies a Linux handheld model (from `device::current().model`) with memory and architecture context.
///
/// Known models map strictly by SoC capability. When `model` is `None` (unknown board, desktop PC, or Steam Deck),
/// 1 GB devices map to `Low`, x86_64 systems map to `Ultra`, and other unknown ARM boards default conservatively to `Mid`.
pub fn from_model(model: Option<Model>, small_memory: bool, is_x86_64: bool) -> DeviceTier {
    if let Some(class) = render_scale::class(model) {
        return from_class(class);
    }
    match model {
        Some(Model::PocketClassic | Model::RgVitaPro) => DeviceTier::Mid,
        Some(Model::H700(_) | Model::Rk3566(_) | Model::Rk3326(_) | Model::RgDsPlus) => DeviceTier::Low,
        #[cfg(feature = "brick")]
        Some(Model::Brick(b)) => if b.is_powervr() { DeviceTier::Low } else { DeviceTier::Mid },
        Some(_) => DeviceTier::Mid,
        None if small_memory => DeviceTier::Low,
        None if is_x86_64 => DeviceTier::Ultra,
        None => DeviceTier::Mid,
    }
}

/// Classifies an Android device from `ro.soc.model`, `ro.board.platform`, and whether RAM is under 1.5 GB.
///
/// Always stays consistent with `render_scale::android_class` for measured Snapdragons, and extends coverage to
/// Unisoc T618/T820, MediaTek Dimensity/Helio, Google Tensor, Exynos, Rockchip, and Snapdragon 4xx/6xx/7xx/8xx.
/// When `soc_model` is present, its chip classification takes priority over `platform` so a weaker chip sharing a
/// Qualcomm board codename (such as SM7325 on `lahaina`) is never promoted by the board name.
pub fn from_android(soc_model: &str, platform: &str, small_memory: bool) -> DeviceTier {
    if let Some(class) = render_scale::android_class(soc_model, platform) {
        return from_class(class);
    }
    let soc = soc_model.trim().to_ascii_uppercase();
    let plat = platform.trim().to_ascii_lowercase();

    if !soc.is_empty() {
        if let Some(tier) = classify_android_soc(&soc) {
            return tier;
        }
        // A populated but unrecognized SoC model must not inherit a high-end Qualcomm platform codename.
        return if small_memory { DeviceTier::Low } else { DeviceTier::Mid };
    }

    if !plat.is_empty() {
        if let Some(tier) = classify_android_platform(&plat) {
            return tier;
        }
    }

    if small_memory { DeviceTier::Low } else { DeviceTier::Mid }
}

fn classify_android_soc(soc: &str) -> Option<DeviceTier> {
    // Ultra: Snapdragon 8 Gen 2/3/4/Elite, 8s Gen 3/4, G3x Gen 2, Dimensity 9000+, Exynos 2400+.
    if soc.starts_with("SM8550")
        || soc.starts_with("SM8635")
        || soc.starts_with("SM8650")
        || soc.starts_with("SM8735")
        || soc.starts_with("SM8750")
        || soc.starts_with("SM8850")
        || soc.starts_with("CQ7790")
        || soc.starts_with("SG8275")
        || soc.starts_with("QCS8550")
        || soc.contains("G3X GEN 2")
        || soc.contains("G3XGEN2")
        || soc.starts_with("MT6983")
        || soc.starts_with("MT6985")
        || soc.starts_with("MT6989")
        || soc.starts_with("MT6991")
        || soc.contains("DIMENSITY 9")
        || soc.starts_with("S5E9945")
        || soc.contains("EXYNOS 2400")
        || soc.contains("EXYNOS2400")
    {
        return Some(DeviceTier::Ultra);
    }

    // High: Snapdragon 855/865/870/888/8 Gen 1/8+ Gen 1, upper 7+ Gen 2/3 & 7 Gen 3, Dimensity 1100-8400, Tensor, RK3588.
    if soc.starts_with("SM8150")
        || soc.starts_with("SM8250")
        || soc.starts_with("SM8350")
        || soc.starts_with("SM8450")
        || soc.starts_with("SM8475")
        || soc.starts_with("SM7475")
        || soc.starts_with("SM7550")
        || soc.starts_with("SM7675")
        || soc.starts_with("MT6885")
        || soc.starts_with("MT6886")
        || soc.starts_with("MT6889")
        || soc.starts_with("MT6891")
        || soc.starts_with("MT6893")
        || soc.starts_with("MT6895")
        || soc.starts_with("MT6896")
        || soc.starts_with("MT6897")
        || soc.starts_with("MT6899")
        || soc.contains("DIMENSITY 11")
        || soc.contains("DIMENSITY 12")
        || soc.contains("DIMENSITY 13")
        || soc.contains("DIMENSITY 72")
        || soc.contains("DIMENSITY 73")
        || soc.contains("DIMENSITY 8")
        || soc.starts_with("GS101")
        || soc.starts_with("GS201")
        || soc.starts_with("ZUMA")
        || soc.contains("TENSOR")
        || soc.starts_with("S5E9840")
        || soc.starts_with("S5E9925")
        || soc.contains("EXYNOS 2100")
        || soc.contains("EXYNOS2100")
        || soc.contains("EXYNOS 2200")
        || soc.contains("EXYNOS2200")
        || soc.starts_with("RK3588")
    {
        return Some(DeviceTier::High);
    }

    // Low: entry-level chips (1 GB handhelds, budget Android Go SoCs).
    if soc.starts_with("RK3326")
        || soc.starts_with("RK3566")
        || soc.starts_with("RK3568")
        || soc.starts_with("A133")
        || soc.starts_with("H700")
        || soc.starts_with("MT6739")
        || soc.starts_with("MT6761")
        || soc.starts_with("MT6762")
        || soc.starts_with("MT6765")
        || soc.starts_with("SC9832")
        || soc.starts_with("SC9863")
        || soc.starts_with("T310")
        || soc.starts_with("QM215")
        || soc.starts_with("MSM8917")
    {
        return Some(DeviceTier::Low);
    }

    // Mid: Unisoc T820 / T618 / T616 / T612 / T610 / T606, Snapdragon 4xx/6xx/older 7xx/845, Helio G8x/G9x, Dimensity 600-7050, RK3576.
    if soc.starts_with("T820")
        || soc.starts_with("UMS9620")
        || soc.starts_with("T618")
        || soc.starts_with("T616")
        || soc.starts_with("T612")
        || soc.starts_with("T610")
        || soc.starts_with("T606")
        || soc.starts_with("UMS512")
        || soc.starts_with("UMS9230")
        || soc.starts_with("SM4")
        || soc.starts_with("SM6")
        || soc.starts_with("SM7")
        || soc.starts_with("SDM")
        || soc.starts_with("MT6769")
        || soc.starts_with("MT6781")
        || soc.starts_with("MT6785")
        || soc.starts_with("MT6789")
        || soc.starts_with("MT6833")
        || soc.starts_with("MT6835")
        || soc.starts_with("MT6853")
        || soc.starts_with("MT6877")
        || soc.starts_with("MT6879")
        || soc.contains("HELIO G8")
        || soc.contains("HELIO G9")
        || soc.contains("DIMENSITY 6")
        || soc.contains("DIMENSITY 70")
        || soc.starts_with("RK3576")
    {
        return Some(DeviceTier::Mid);
    }

    None
}

fn classify_android_platform(plat: &str) -> Option<DeviceTier> {
    match plat {
        "kalama" | "pineapple" | "sun" | "mt6983" | "mt6985" | "mt6989" | "mt6991" => Some(DeviceTier::Ultra),
        "kona" | "msmnile" | "lahaina" | "taro" | "mt6885" | "mt6886" | "mt6889" | "mt6891" | "mt6893" | "mt6895"
        | "mt6896" | "mt6897" | "mt6899" | "gs101" | "gs201" | "zuma" | "rk3588" => Some(DeviceTier::High),
        "ums9620" | "ums512" | "ums9230" | "sdm845" | "sdm710" | "sdm660" | "bengal" | "lito" | "holi" | "blair"
        | "parrot" | "mt6769" | "mt6781" | "mt6785" | "mt6789" | "mt6833" | "mt6835" | "mt6853" | "mt6877"
        | "mt6879" | "rk3576" => Some(DeviceTier::Mid),
        "rk3326" | "rk3566" | "rk3568" | "mt6739" | "mt6761" | "mt6762" | "mt6765" | "sp9863a" | "sp9832e" => Some(DeviceTier::Low),
        _ => None,
    }
}

/// The `DeviceTier` of the running device.
pub fn here() -> DeviceTier {
    #[cfg(target_os = "android")]
    {
        static TIER: std::sync::OnceLock<DeviceTier> = std::sync::OnceLock::new();
        *TIER.get_or_init(|| {
            let qa = render_scale::android_property("debug.pocketui.soc");
            let soc = if qa.is_empty() { render_scale::android_property("ro.soc.model") } else { qa };
            let platform = render_scale::android_property("ro.board.platform");
            from_android(&soc, &platform, crate::device::small_memory())
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        from_model(crate::device::current().model, crate::device::small_memory(), cfg!(target_arch = "x86_64"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};

    #[test]
    fn linux_models_map_to_expected_tiers_and_agree_with_render_scale() {
        for m in [Model::Pocket6, Model::Nova, Model::Odin2, Model::Odin2Mini, Model::Odin2Portal] {
            assert_eq!(from_model(Some(m), false, false), DeviceTier::Ultra, "{m:?}");
            assert_eq!(render_scale::class(Some(m)).map(from_class), Some(DeviceTier::Ultra));
        }
        for m in [Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::Flip2] {
            assert_eq!(from_model(Some(m), false, false), DeviceTier::High, "{m:?}");
            assert_eq!(render_scale::class(Some(m)).map(from_class), Some(DeviceTier::High));
        }
        for m in [Model::Rg556, Model::RgRotate, Model::PocketClassic, Model::RgVitaPro] {
            assert_eq!(from_model(Some(m), false, false), DeviceTier::Mid, "{m:?}");
        }
        for m in [Model::H700(&H700_BOARDS[0]), Model::Rk3566(&RK3566_BOARDS[0]), Model::Rk3326(&RK3326_BOARDS[0]), Model::RgDsPlus] {
            assert_eq!(from_model(Some(m), true, false), DeviceTier::Low, "{m:?}");
            assert_eq!(from_model(Some(m), false, false), DeviceTier::Low, "{m:?} stays Low even with extra RAM");
        }
        #[cfg(feature = "brick")]
        {
            assert_eq!(from_model(Some(Model::Brick(crate::brick_profile::Board::Brick)), true, false), DeviceTier::Low);
            assert_eq!(from_model(Some(Model::Brick(crate::brick_profile::Board::SmartProS)), true, false), DeviceTier::Mid);
        }

        // Unknown Linux devices: 1 GB -> Low, x86_64 (Steam Deck / PC) -> Ultra, other ARM -> Mid.
        assert_eq!(from_model(None, true, false), DeviceTier::Low);
        assert_eq!(from_model(None, false, true), DeviceTier::Ultra);
        assert_eq!(from_model(None, false, false), DeviceTier::Mid);
    }

    #[test]
    fn android_socs_classify_consistently_with_render_scale_and_cover_all_families() {
        for (soc, plat, want) in [
            ("SM8550", "kalama", DeviceTier::Ultra),
            ("CQ7790S", "", DeviceTier::Ultra),
            ("SM8650", "pineapple", DeviceTier::Ultra),
            ("SM8750", "sun", DeviceTier::Ultra),
            ("SG8275P", "kalama", DeviceTier::Ultra),
            ("MT6989", "mt6989", DeviceTier::Ultra),
            ("SM8250", "kona", DeviceTier::High),
            ("SM8250-AC", "", DeviceTier::High),
            ("", "kona", DeviceTier::High),
            ("SM8350", "lahaina", DeviceTier::High),
            ("SM8450", "taro", DeviceTier::High),
            ("MT6893", "mt6893", DeviceTier::High),
            ("MT6897", "mt6897", DeviceTier::High),
            ("GS201", "gs201", DeviceTier::High),
            ("T820", "ums9620", DeviceTier::Mid),
            ("", "ums9620", DeviceTier::Mid),
            ("T618", "ums512", DeviceTier::Mid),
            ("", "ums512", DeviceTier::Mid),
            ("SM7325", "lahaina", DeviceTier::Mid),
            ("SM6115", "bengal", DeviceTier::Mid),
            ("SM4450", "parrot", DeviceTier::Mid),
            ("MT6789", "mt6789", DeviceTier::Mid),
            ("RK3576", "rk3576", DeviceTier::Mid),
            ("RK3566", "rk3566", DeviceTier::Low),
            ("SC9863A", "sp9863a", DeviceTier::Low),
            ("MT6762", "mt6762", DeviceTier::Low),
        ] {
            assert_eq!(from_android(soc, plat, false), want, "soc={soc:?} plat={plat:?}");
        }
        // An unrecognized SoC model must never be upgraded by a high-end board platform string.
        assert_eq!(from_android("CUSTOM123", "kalama", false), DeviceTier::Mid);
        assert_eq!(from_android("CUSTOM123", "kalama", true), DeviceTier::Low);
        // Empty properties fall back by memory.
        assert_eq!(from_android("", "", false), DeviceTier::Mid);
        assert_eq!(from_android("", "", true), DeviceTier::Low);
        // render_scale::android_class stays strictly unchanged for unmeasured chips.
        assert_eq!(render_scale::android_class("T820", "ums9620"), None);
        assert_eq!(render_scale::android_class("T618", "ums512"), None);
        assert_eq!(render_scale::android_class("MT6893", "mt6893"), None);
    }

    #[test]
    fn tier_roundtrip_and_ordering() {
        assert!(DeviceTier::Low < DeviceTier::Mid && DeviceTier::Mid < DeviceTier::High && DeviceTier::High < DeviceTier::Ultra);
        for tier in DeviceTier::ALL {
            assert_eq!(DeviceTier::parse(tier.as_str()), Some(tier));
            assert_eq!(DeviceTier::parse(&tier.as_str().to_ascii_uppercase()), Some(tier));
        }
        assert_eq!(DeviceTier::parse("extreme"), None);
    }
}
