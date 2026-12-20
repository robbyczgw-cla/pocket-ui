//! Compact capability-based handheld profiles shared across Android and Linux.
//!
//! Consolidates panel shape (square and near-square), dual-screen identity, six-button face layouts,
//! dedicated hardware centre pause keys, and analog stick presence into one small table. Silent
//! defaults follow each capability and always yield to explicit user choices.
//!
//! Note: Android slide or lid events for the Anbernic RG Rotate are intentionally not modelled here
//! until measured directly on hardware.

use crate::device::Model;

/// Known aspect-ratio core option keys across NES, SNES, and PC Engine cores.
pub const ASPECT_OPTION_KEYS: &[&str] = &[
    "nestopia_aspect",
    "fceumm_aspect",
    "snes9x_aspect",
    "bsnes_aspect_ratio",
    "bsnes_video_aspectcorrection",
    "pce_aspect_ratio",
    "pce_fast_aspect_ratio",
];

/// High-level handheld identity resolved from Linux device trees or Android build properties.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HandheldId {
    /// Anbernic RG Rotate (720x720 square swivel panel, no sticks, centre pause key).
    RgRotate,
    /// Retroid Pocket Classic 4-button (1240x1080 near-square panel, no sticks, centre pause key).
    RetroidPocketClassic,
    /// Retroid Pocket Classic 6-button (1240x1080 near-square panel, 6 face buttons, no sticks, centre pause key).
    RetroidPocketClassic6,
    /// Retroid Pocket Duo (built-in dual displays, dual sticks).
    RetroidPocketDuo,
    /// Retroid Pocket Mini V2 (1240x1080 near-square panel, dual sticks).
    RetroidPocketMiniV2,
    /// Anbernic RG556 (1920x1080 widescreen panel, dual sticks).
    Rg556,
    /// Anbernic RG Cube / RG CubeXX (720x720 square panel, dual sticks).
    RgCube,
    /// Anbernic RG ARC-D / RG ARC-S (640x480 panel, 6 face buttons, no sticks).
    RgArc,
    /// Other known built-in dual-screen handhelds (AYN Thor, AYANEO Pocket DS, Anbernic RG DS/DDS, OneXSugar Sugar 1).
    DualScreen,
    /// Standard handheld or unknown device (safe defaults, geometry-aware for unknown square panels).
    #[default]
    Standard,
}

/// Capability flags for one handheld profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandheldCaps {
    pub id: HandheldId,
    /// Panel within 5% of square (such as 720x720): orientation follows the system turn.
    pub square_panel: bool,
    /// Square or near-square panel (aspect <= 1.20, such as 720x720 or 1240x1080): NES, SNES,
    /// and PC Engine default to 8:7 pixel aspect unless the player chose otherwise.
    pub prefer_8_7_aspect: bool,
    /// Six face buttons (A/B/C and X/Y/Z): Mega Drive defaults map C and Z automatically.
    pub six_button: bool,
    /// Dedicated front centre/menu hardware key acts as a pause and speed-chord key on Android
    /// alongside BACK and BUTTON_MODE.
    pub centre_pause_key: bool,
    /// Two built-in displays (Android secondary display presentation or Linux dual-panel output).
    pub dual_screen: bool,
    /// Built-in analog sticks (controls stick-only D-pad fallback and stick-light visibility).
    pub has_sticks: bool,
}

impl Default for HandheldCaps {
    fn default() -> Self {
        Self::standard()
    }
}

impl HandheldCaps {
    /// Clean defaults for an unknown device or a standard widescreen/4:3 handheld.
    pub const fn standard() -> Self {
        HandheldCaps {
            id: HandheldId::Standard,
            square_panel: false,
            prefer_8_7_aspect: false,
            six_button: false,
            centre_pause_key: false,
            dual_screen: false,
            has_sticks: true,
        }
    }

    /// True when `(w, h)` is within 5% of square (matches Android `Orientation.square`).
    pub const fn is_square_panel(w: u32, h: u32) -> bool {
        let (lo, hi) = if w < h { (w, h) } else { (h, w) };
        lo > 0 && (hi as u64) * 100 <= (lo as u64) * 105
    }

    /// True when `(w, h)` is square or near-square (up to 1.20:1, covering 720x720 and 1240x1080).
    pub const fn is_near_square_panel(w: u32, h: u32) -> bool {
        let (lo, hi) = if w < h { (w, h) } else { (h, w) };
        lo > 0 && (hi as u64) * 100 <= (lo as u64) * 120
    }

    /// Consoles that benefit from an 8:7 pixel-aspect default on square and near-square displays.
    pub fn is_8_7_system(system: &str) -> bool {
        matches!(
            system,
            "nes" | "famicom" | "nesh" | "fds"
                | "snes" | "sfc" | "snesh"
                | "pcengine" | "tg16" | "pcenginecd" | "tg16cd" | "supergrafx"
        )
    }

    /// Mega Drive / Genesis family systems that use 6-button C and Z mappings.
    pub fn is_megadrive_system(system: &str) -> bool {
        matches!(
            system,
            "megadrive" | "megadrive-japan" | "genesis" | "genh" | "megadriveh"
                | "segacd" | "megacd" | "megacdjp" | "sega32x"
        )
    }

    /// Resolve capabilities from Android build strings (`Build.MANUFACTURER`, `Build.MODEL`,
    /// `Build.DEVICE`) and panel pixel dimensions (`(0, 0)` when not yet known).
    pub fn from_android(manufacturer: &str, model: &str, device: &str, screen: (u32, u32)) -> Self {
        let make = manufacturer.trim().to_ascii_lowercase();
        let mdl = model.trim().to_ascii_lowercase();
        let dev = device.trim().to_ascii_lowercase();
        let combined = format!("{make} {mdl} {dev}");

        // Check 6-button Retroid Pocket Classic before the 4-button Classic match.
        if is_retroid_classic_6(&combined) {
            return HandheldCaps {
                id: HandheldId::RetroidPocketClassic6,
                square_panel: false,
                prefer_8_7_aspect: true,
                six_button: true,
                centre_pause_key: true,
                dual_screen: false,
                has_sticks: false,
            };
        }
        if is_retroid_classic(&combined) {
            return HandheldCaps {
                id: HandheldId::RetroidPocketClassic,
                square_panel: false,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: true,
                dual_screen: false,
                has_sticks: false,
            };
        }
        if is_rg_rotate(&combined) {
            return HandheldCaps {
                id: HandheldId::RgRotate,
                square_panel: true,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: true,
                dual_screen: false,
                has_sticks: false,
            };
        }
        if is_retroid_duo(&make, &mdl, &dev) {
            return HandheldCaps {
                id: HandheldId::RetroidPocketDuo,
                square_panel: false,
                prefer_8_7_aspect: false,
                six_button: false,
                centre_pause_key: false,
                dual_screen: true,
                has_sticks: true,
            };
        }
        if is_other_known_dual(&make, &mdl, &dev) {
            return HandheldCaps {
                id: HandheldId::DualScreen,
                square_panel: false,
                prefer_8_7_aspect: false,
                six_button: false,
                centre_pause_key: false,
                dual_screen: true,
                has_sticks: true,
            };
        }
        if is_rg556(&combined) {
            return HandheldCaps {
                id: HandheldId::Rg556,
                square_panel: false,
                prefer_8_7_aspect: false,
                six_button: false,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: true,
            };
        }
        if is_retroid_mini_v2(&combined) {
            return HandheldCaps {
                id: HandheldId::RetroidPocketMiniV2,
                square_panel: false,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: true,
            };
        }
        if is_rg_cube(&combined) {
            return HandheldCaps {
                id: HandheldId::RgCube,
                square_panel: true,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: true,
            };
        }
        if is_rg_arc(&combined) {
            return HandheldCaps {
                id: HandheldId::RgArc,
                square_panel: false,
                prefer_8_7_aspect: false,
                six_button: true,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: false,
            };
        }

        let square = Self::is_square_panel(screen.0, screen.1);
        let near_square = Self::is_near_square_panel(screen.0, screen.1);
        HandheldCaps {
            square_panel: square,
            prefer_8_7_aspect: near_square,
            ..Self::standard()
        }
    }

    /// Resolve capabilities from Linux `device_model::Model` and the device-tree `reported` string.
    pub fn from_linux(model: Option<Model>, reported: &str) -> Self {
        match model {
            Some(Model::RgRotate) => HandheldCaps {
                id: HandheldId::RgRotate,
                square_panel: true,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: true,
                dual_screen: false,
                has_sticks: false,
            },
            Some(Model::PocketClassic) => {
                let six = is_retroid_classic_6(&reported.to_ascii_lowercase());
                HandheldCaps {
                    id: if six { HandheldId::RetroidPocketClassic6 } else { HandheldId::RetroidPocketClassic },
                    square_panel: false,
                    prefer_8_7_aspect: true,
                    six_button: six,
                    centre_pause_key: true,
                    dual_screen: false,
                    has_sticks: false,
                }
            }
            Some(Model::MiniV2) => HandheldCaps {
                id: HandheldId::RetroidPocketMiniV2,
                square_panel: false,
                prefer_8_7_aspect: true,
                six_button: false,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: true,
            },
            Some(Model::Rg556) => HandheldCaps {
                id: HandheldId::Rg556,
                ..Self::standard()
            },
            Some(Model::RgDsPlus) => HandheldCaps {
                id: HandheldId::DualScreen,
                dual_screen: true,
                ..Self::standard()
            },
            Some(Model::H700(b)) => HandheldCaps {
                id: if b.key == "rgcubexx" { HandheldId::RgCube } else { HandheldId::Standard },
                square_panel: Self::is_square_panel(b.screen.0, b.screen.1),
                prefer_8_7_aspect: Self::is_near_square_panel(b.screen.0, b.screen.1),
                six_button: false,
                centre_pause_key: false,
                dual_screen: false,
                has_sticks: b.sticks,
            },
            Some(Model::Rk3566(b)) => {
                let six = matches!(b.key, "rg-arc-d" | "rg-arc-s");
                HandheldCaps {
                    id: if six { HandheldId::RgArc } else { HandheldId::Standard },
                    square_panel: Self::is_square_panel(b.screen.0, b.screen.1),
                    prefer_8_7_aspect: Self::is_near_square_panel(b.screen.0, b.screen.1),
                    six_button: six,
                    centre_pause_key: false,
                    dual_screen: false,
                    has_sticks: b.sticks,
                }
            }
            Some(Model::Rk3326(b)) => HandheldCaps {
                has_sticks: b.sticks,
                ..Self::standard()
            },
            #[cfg(feature = "brick")]
            Some(Model::Brick(b)) => HandheldCaps {
                has_sticks: b.sticks(),
                ..Self::standard()
            },
            Some(_) | None => Self::standard(),
        }
    }

    /// Capability-driven core option defaults `(key, candidate_values)`.
    ///
    /// `OptionSet::declare` selects the first candidate accepted by the core as the effective default,
    /// so user-saved options (including explicitly selecting `"4:3"` or `"3 button pad"`) always win.
    pub fn core_option_defaults(self, core: &str) -> &'static [(&'static str, &'static [&'static str])] {
        if self.prefer_8_7_aspect {
            match core {
                "nestopia" => return &[("nestopia_aspect", &["uncorrected"])],
                "fceumm" => return &[("fceumm_aspect", &["Pixel Aspect", "uncorrected"])],
                "snes9x" => return &[("snes9x_aspect", &["uncorrected"])],
                "bsnes" => return &[("bsnes_aspect_ratio", &["8:7", "1:1"])],
                "bsnes_hd_beta" => return &[("bsnes_video_aspectcorrection", &["OFF"])],
                "beetle_pce_fast" | "mednafen_pce_fast" => {
                    return &[
                        ("pce_aspect_ratio", &["uncorrected", "Uncorrected", "8:7"]),
                        ("pce_fast_aspect_ratio", &["uncorrected", "Uncorrected", "8:7"]),
                    ];
                }
                _ => {}
            }
        }
        if self.six_button && core == "picodrive" {
            return &[("picodrive_input1", &["6 button pad"])];
        }
        &[]
    }

    /// Effective display aspect ratio when a core does not declare an aspect-ratio core option
    /// (for example a PC Engine core build without `pce_aspect_ratio`).
    ///
    /// When the core declares its own aspect option (`core_has_aspect_opt`) or the player explicitly
    /// saved an aspect override (`user_overrode_aspect`), the core's reported aspect stands untouched.
    pub fn display_aspect(self, system: &str, reported: f32, core_has_aspect_opt: bool, user_overrode_aspect: bool) -> f32 {
        if self.prefer_8_7_aspect && Self::is_8_7_system(system) && !core_has_aspect_opt && !user_overrode_aspect {
            8.0 / 7.0
        } else {
            reported
        }
    }

    /// Whether the Lower screen setting applies to this device (built-in dual screen or a live
    /// secondary display).
    pub const fn offers_lower_screen(self, live_second_display: bool) -> bool {
        self.dual_screen || live_second_display
    }
}

fn is_retroid_classic_6(s: &str) -> bool {
    (s.contains("classic 6")
        || s.contains("classic6")
        || s.contains("classic-6")
        || s.contains("rp-classic-6")
        || s.contains("rpclassic6"))
        && (s.contains("retroid") || s.contains("moorechip") || s.contains("pocket") || s.contains("rp"))
}

fn is_retroid_classic(s: &str) -> bool {
    s.contains("pocket classic")
        || s.contains("rp-classic")
        || s.contains("rp classic")
        || s.contains("rpclassic")
        || ((s.contains("retroid") || s.contains("moorechip")) && s.contains("classic"))
}

fn is_rg_rotate(s: &str) -> bool {
    s.contains("rg rotate") || s.contains("rgrotate") || s.contains("rg-rotate")
}

fn is_retroid_duo(make: &str, mdl: &str, dev: &str) -> bool {
    let brand = make.contains("retroid") || make.contains("moorechip") || mdl.contains("retroid") || dev.contains("retroid");
    let duo = mdl.contains("duo") || dev.contains("duo");
    brand && duo
}

fn is_other_known_dual(make: &str, mdl: &str, dev: &str) -> bool {
    (make.contains("ayn") && (mdl.contains("thor") || dev.contains("thor")))
        || (make.contains("ayaneo") && (mdl.contains("ds") || dev.contains("ds")))
        || (make.contains("anbernic") && (mdl.contains("rg ds") || mdl.contains("rgds") || mdl.contains("dds") || dev.contains("rgds")))
        || make.contains("onexsugar")
        || mdl.contains("sugar 1")
}

fn is_rg556(s: &str) -> bool {
    s.contains("rg556") || s.contains("rg 556") || s.contains("rg-556")
}

fn is_retroid_mini_v2(s: &str) -> bool {
    s.contains("mini v2") || s.contains("miniv2") || s.contains("mini-v2")
}

fn is_rg_cube(s: &str) -> bool {
    s.contains("rg cube") || s.contains("rgcube") || s.contains("rg-cube") || s.contains("rgcubexx")
}

fn is_rg_arc(s: &str) -> bool {
    s.contains("rg arc") || s.contains("rg-arc") || s.contains("rgarc")
}

#[cfg(target_os = "android")]
static ANDROID_SCREEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Records the main Android panel's physical dimensions so an unknown square device can adopt
/// square-panel defaults once Android reports its display size.
#[cfg(target_os = "android")]
pub fn set_android_screen(w: u32, h: u32) {
    let packed = ((w as u64) << 32) | (h as u64);
    ANDROID_SCREEN.store(packed, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(target_os = "android")]
fn android_screen() -> (u32, u32) {
    let packed = ANDROID_SCREEN.load(std::sync::atomic::Ordering::Relaxed);
    ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32)
}

/// Capabilities of the handheld this process is running on.
pub fn current() -> HandheldCaps {
    #[cfg(target_os = "android")]
    {
        static BASE: std::sync::OnceLock<(String, String, String)> = std::sync::OnceLock::new();
        let (make, model, dev) = BASE.get_or_init(|| {
            let qa = crate::render_scale::android_property("debug.pocketui.device");
            if !qa.is_empty() {
                (String::new(), qa, String::new())
            } else {
                (
                    crate::render_scale::android_property("ro.product.manufacturer"),
                    crate::render_scale::android_property("ro.product.model"),
                    crate::render_scale::android_property("ro.product.device"),
                )
            }
        });
        HandheldCaps::from_android(make, model, dev, android_screen())
    }
    #[cfg(not(target_os = "android"))]
    {
        let d = crate::device::current();
        HandheldCaps::from_linux(d.model, &d.reported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rg_rotate_profile_sets_square_8_7_centre_key_and_no_sticks() {
        for (make, model, dev, screen) in [
            ("Anbernic", "RG Rotate", "rgrotate", (720, 720)),
            ("ANBERNIC", "Anbernic RG Rotate", "", (0, 0)),
            ("", "rgrotate", "", (720, 720)),
        ] {
            let caps = HandheldCaps::from_android(make, model, dev, screen);
            assert_eq!(caps.id, HandheldId::RgRotate, "{make}/{model}");
            assert!(caps.square_panel, "RG Rotate has a square panel");
            assert!(caps.prefer_8_7_aspect, "RG Rotate defaults NES/SNES/PCE to 8:7");
            assert!(caps.centre_pause_key, "RG Rotate uses its centre key for pause");
            assert!(!caps.six_button, "RG Rotate is a 4-button handheld");
            assert!(!caps.dual_screen, "RG Rotate has one display");
            assert!(!caps.has_sticks, "RG Rotate has no analog sticks");
            assert!(!caps.offers_lower_screen(false), "Lower screen hidden on single-display RG Rotate");
        }

        let linux = HandheldCaps::from_linux(Some(Model::RgRotate), "Anbernic RG Rotate");
        assert_eq!(linux.id, HandheldId::RgRotate);
        assert!(linux.square_panel && linux.prefer_8_7_aspect && linux.centre_pause_key && !linux.six_button && !linux.has_sticks && !linux.dual_screen);
    }

    #[test]
    fn retroid_pocket_classic_distinguishes_4_button_and_6_button_models() {
        let classic4 = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic", "rp_classic", (1240, 1080));
        assert_eq!(classic4.id, HandheldId::RetroidPocketClassic);
        assert!(!classic4.square_panel, "1240x1080 is near-square, not within 5% of square");
        assert!(classic4.prefer_8_7_aspect, "1240x1080 defaults NES/SNES/PCE to 8:7");
        assert!(!classic4.six_button, "4-button Classic does not force 6-button Mega Drive remap");
        assert!(classic4.centre_pause_key, "Retroid Pocket Classic has a hardware centre pause key");
        assert!(!classic4.dual_screen && !classic4.has_sticks);

        for (make, model, dev) in [
            ("Retroid", "Retroid Pocket Classic 6", "rp_classic_6"),
            ("Moorechip", "Retroid Pocket Classic 6 Rev Q", ""),
            ("", "rp-classic-6", ""),
        ] {
            let classic6 = HandheldCaps::from_android(make, model, dev, (1240, 1080));
            assert_eq!(classic6.id, HandheldId::RetroidPocketClassic6, "{make}/{model}");
            assert!(classic6.prefer_8_7_aspect && classic6.six_button && classic6.centre_pause_key);
            assert!(!classic6.square_panel && !classic6.dual_screen && !classic6.has_sticks);
        }

        let linux4 = HandheldCaps::from_linux(Some(Model::PocketClassic), "Retroid Pocket Classic Rev Q");
        let linux6 = HandheldCaps::from_linux(Some(Model::PocketClassic), "Retroid Pocket Classic 6 Rev Q");
        assert!(!linux4.six_button && linux4.prefer_8_7_aspect && linux4.centre_pause_key);
        assert!(linux6.six_button && linux6.prefer_8_7_aspect && linux6.centre_pause_key);
    }

    #[test]
    fn retroid_duo_and_rg556_profiles_match_their_hardware() {
        for (make, model) in [("Retroid", "Retroid Pocket Duo"), ("Moorechip", "Retroid Pocket Duo")] {
            let duo = HandheldCaps::from_android(make, model, "", (1920, 1080));
            assert_eq!(duo.id, HandheldId::RetroidPocketDuo);
            assert!(duo.dual_screen && duo.has_sticks);
            assert!(duo.offers_lower_screen(false) && duo.offers_lower_screen(true));
            assert!(!duo.square_panel && !duo.prefer_8_7_aspect && !duo.six_button && !duo.centre_pause_key);
        }

        let rg556 = HandheldCaps::from_android("Anbernic", "RG556", "rg556", (1920, 1080));
        assert_eq!(rg556.id, HandheldId::Rg556);
        assert!(rg556.has_sticks);
        assert!(!rg556.square_panel && !rg556.prefer_8_7_aspect && !rg556.six_button && !rg556.centre_pause_key && !rg556.dual_screen);
        assert!(!rg556.offers_lower_screen(false));
    }

    #[test]
    fn unknown_device_keeps_clean_standard_defaults() {
        let unknown_phone = HandheldCaps::from_android("Google", "Pixel 9", "tokay", (2424, 1080));
        assert_eq!(unknown_phone, HandheldCaps::standard());
        assert!(unknown_phone.core_option_defaults("bsnes").is_empty());
        assert!(unknown_phone.core_option_defaults("nestopia").is_empty());
        assert!(unknown_phone.core_option_defaults("snes9x").is_empty());
        assert!(unknown_phone.core_option_defaults("mednafen_pce_fast").is_empty());
        assert!(unknown_phone.core_option_defaults("picodrive").is_empty());
        assert!(!unknown_phone.offers_lower_screen(false));

        let unknown_unset = HandheldCaps::from_android("", "", "", (0, 0));
        assert_eq!(unknown_unset, HandheldCaps::standard());

        let unknown_linux = HandheldCaps::from_linux(None, "Some New Handheld");
        assert_eq!(unknown_linux, HandheldCaps::standard());

        // Geometry-aware fallback: an unknown square panel still receives square and 8:7 defaults.
        let unknown_square = HandheldCaps::from_android("Acme", "Square 1", "", (1080, 1080));
        assert_eq!(unknown_square.id, HandheldId::Standard);
        assert!(unknown_square.square_panel && unknown_square.prefer_8_7_aspect);
        assert!(!unknown_square.six_button && !unknown_square.centre_pause_key && !unknown_square.dual_screen);
    }

    #[test]
    fn linux_h700_and_rk3566_boards_derive_caps_from_hardware_table() {
        let plus = crate::device::H700_BOARDS.iter().find(|b| b.key == "rg35xx-plus").unwrap();
        let cubexx = crate::device::H700_BOARDS.iter().find(|b| b.key == "rgcubexx").unwrap();
        let arc_d = crate::device::RK3566_BOARDS.iter().find(|b| b.key == "rg-arc-d").unwrap();
        let rgb30 = crate::device::RK3566_BOARDS.iter().find(|b| b.key == "rgb30").unwrap();

        let c_plus = HandheldCaps::from_linux(Some(Model::H700(plus)), plus.name);
        assert!(!c_plus.prefer_8_7_aspect && !c_plus.square_panel && !c_plus.has_sticks && !c_plus.six_button);

        let c_cube = HandheldCaps::from_linux(Some(Model::H700(cubexx)), cubexx.name);
        assert!(c_cube.square_panel && c_cube.prefer_8_7_aspect && c_cube.has_sticks && !c_cube.six_button);

        let c_arc = HandheldCaps::from_linux(Some(Model::Rk3566(arc_d)), arc_d.name);
        assert!(c_arc.six_button && !c_arc.has_sticks && !c_arc.prefer_8_7_aspect);

        let c_rgb30 = HandheldCaps::from_linux(Some(Model::Rk3566(rgb30)), rgb30.name);
        assert!(c_rgb30.square_panel && c_rgb30.prefer_8_7_aspect && c_rgb30.has_sticks);
    }

    #[test]
    fn display_aspect_fallback_applies_8_7_only_when_core_and_user_did_not_specify() {
        let rotate = HandheldCaps::from_android("Anbernic", "RG Rotate", "", (720, 720));
        let classic = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic", "", (1240, 1080));
        let duo = HandheldCaps::from_android("Retroid", "Retroid Pocket Duo", "", (1920, 1080));

        for caps in [rotate, classic] {
            for sys in ["nes", "snes", "pcengine", "tg16", "sfc", "famicom"] {
                let got = caps.display_aspect(sys, 4.0 / 3.0, false, false);
                assert!((got - 8.0 / 7.0).abs() < 1e-6, "{sys}: {got}");
                // When the core owns an aspect option, its reported geometry already reflects the effective choice.
                assert_eq!(caps.display_aspect(sys, 4.0 / 3.0, true, false), 4.0 / 3.0, "{sys} with core option");
                // User override always wins.
                assert_eq!(caps.display_aspect(sys, 4.0 / 3.0, false, true), 4.0 / 3.0, "{sys} with user override");
            }
            // Non-8:7 systems stay untouched.
            for sys in ["gba", "megadrive", "psx", "gb"] {
                assert_eq!(caps.display_aspect(sys, 4.0 / 3.0, false, false), 4.0 / 3.0, "{sys}");
            }
        }
        // Standard / widescreen dual-screen handhelds never override aspect.
        assert_eq!(duo.display_aspect("snes", 4.0 / 3.0, false, false), 4.0 / 3.0);
        assert_eq!(HandheldCaps::standard().display_aspect("pcengine", 1.2, false, false), 1.2);
    }
}
