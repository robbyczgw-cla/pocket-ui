//! Core options: the settings a libretro core declares for itself (palette, colour correction,
//! sprite limit, …). pocket-core collects the declarations, answers the core's questions about
//! their values and writes a JSON snapshot the pause menu reads; pocket-ui shows it as the
//! "Emulator" group and sends changes back as `opt <key> <value>` over the command FIFO.
//!
//! Declarations come in five dialects: `SET_VARIABLES` (v0, "Label; a|b|c"), `SET_CORE_OPTIONS`
//! (v1), `_INTL` (v1 with a translation) and `SET_CORE_OPTIONS_V2` / `_V2_INTL` (v2, with categories
//! and per-option visibility). The `Raw*` structs mirror libretro.h byte for byte; everything is
//! copied out of the core's memory at once, because the core may free its tables afterwards.
//!
//! A value's origin, lowest to highest: the core's own default (0), RetroArch's underlay on Linux 3D cores (1),
//! our curated default for the core (2), device-tier defaults (3), matched per-game compatibility profile (4),
//! explicit pocket-ui comfort rows (5), and what the user saved for the console or the game (`opt.<key>`, 6).

use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::controls::ControlsFile;

/// Prefix of core option keys inside the per-console / per-game settings files.
pub const KEY_PREFIX: &str = "opt.";

/// `RETRO_NUM_CORE_OPTION_VALUES_MAX`.
const MAX_VALUES: usize = 128;

#[repr(C)]
pub struct RawVariable {
    pub key: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
pub struct RawValue {
    pub value: *const c_char,
    pub label: *const c_char,
}

/// `retro_core_option_definition` (v1).
#[repr(C)]
pub struct RawDefinition {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub info: *const c_char,
    pub values: [RawValue; MAX_VALUES],
    pub default_value: *const c_char,
}

/// `retro_core_options_intl`.
#[repr(C)]
pub struct RawIntl {
    pub us: *const RawDefinition,
    pub local: *const RawDefinition,
}

#[repr(C)]
pub struct RawCategory {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub info: *const c_char,
}

/// `retro_core_option_v2_definition`.
#[repr(C)]
pub struct RawDefinitionV2 {
    pub key: *const c_char,
    pub desc: *const c_char,
    pub desc_categorised: *const c_char,
    pub info: *const c_char,
    pub info_categorised: *const c_char,
    pub category_key: *const c_char,
    pub values: [RawValue; MAX_VALUES],
    pub default_value: *const c_char,
}

/// `retro_core_options_v2`.
#[repr(C)]
pub struct RawV2 {
    pub categories: *const RawCategory,
    pub definitions: *const RawDefinitionV2,
}

/// `retro_core_options_v2_intl`.
#[repr(C)]
pub struct RawV2Intl {
    pub us: *const RawV2,
    pub local: *const RawV2,
}

/// `retro_core_option_display`.
#[repr(C)]
pub struct RawDisplay {
    pub key: *const c_char,
    pub visible: bool,
}

/// # Safety
/// `p` is null or points to a NUL-terminated string.
unsafe fn cstr(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Category {
    pub key: String,
    pub label: String,
    pub info: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct OptionDef {
    pub key: String,
    pub label: String,
    pub info: String,
    pub category: Option<String>,
    /// (value, label)
    pub values: Vec<(String, String)>,
    /// Our default for this game: Layer 4 game profile > Layer 3 tier/system > Layer 2 curation > Layer 0 core default.
    pub default: String,
    /// System/console default (Layers 0..3, without Layer 4 per-game profile) when Layer 4 overrides `default`.
    pub system_default: Option<String>,
    /// True when Layer 1 RetroArch underlay differs from `system_default` and neither Layer 2 nor Layer 3 covers it.
    pub system_underlay: bool,
    /// The core can hide options that don't apply right now (`SET_CORE_OPTIONS_DISPLAY`).
    pub visible: bool,
    /// Left out of the menu by our curation; the default still applies.
    pub hidden: bool,
}

impl OptionDef {
    fn has_value(&self, v: &str) -> bool {
        self.values.iter().any(|(value, _)| value == v)
    }

    pub fn label_of<'a>(&'a self, value: &'a str) -> &'a str {
        self.values.iter().find(|(v, _)| v == value).map_or(value, |(_, l)| l.as_str())
    }
}

/// # Safety
/// `values` came from a core's definition table.
unsafe fn read_values(values: &[RawValue; MAX_VALUES]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for v in values {
        let Some(value) = cstr(v.value) else { break };
        let label = cstr(v.label).filter(|l| !l.is_empty()).unwrap_or_else(|| value.clone());
        out.push((value, label));
    }
    out
}

fn finish(
    key: String,
    label: Option<String>,
    info: Option<String>,
    category: Option<String>,
    values: Vec<(String, String)>,
    default: Option<String>,
) -> OptionDef {
    let default = default.filter(|d| values.iter().any(|(v, _)| v == d)).or_else(|| values.first().map(|(v, _)| v.clone())).unwrap_or_default();
    OptionDef {
        label: label.filter(|l| !l.is_empty()).unwrap_or_else(|| key.clone()),
        key,
        info: info.unwrap_or_default(),
        category,
        values,
        default,
        system_default: None,
        system_underlay: false,
        visible: true,
        hidden: false,
    }
}

/// `SET_VARIABLES`: an array of {key, "Label; first|second|…"} ended by a NULL key. The first value is the default.
///
/// # Safety
/// `v` points to a table ended by a NULL key, as libretro requires.
pub unsafe fn parse_variables(mut v: *const RawVariable) -> Vec<OptionDef> {
    let mut out = Vec::new();
    while !v.is_null() && !(*v).key.is_null() && !(*v).value.is_null() {
        let key = cstr((*v).key).unwrap_or_default();
        let decl = cstr((*v).value).unwrap_or_default();
        let (label, vals) = decl.split_once("; ").unwrap_or((key.as_str(), ""));
        let values: Vec<(String, String)> = vals.split('|').filter(|s| !s.is_empty()).map(|s| (s.to_string(), s.to_string())).collect();
        out.push(finish(key.clone(), Some(label.to_string()), None, None, values, None));
        v = v.add(1);
    }
    out
}

/// `SET_CORE_OPTIONS` (v1): definitions ended by a NULL key.
///
/// # Safety
/// `d` points to a table ended by a NULL key.
pub unsafe fn parse_v1(mut d: *const RawDefinition) -> Vec<OptionDef> {
    let mut out = Vec::new();
    while !d.is_null() && !(*d).key.is_null() {
        let def = &*d;
        let values = read_values(&def.values);
        out.push(finish(cstr(def.key).unwrap_or_default(), cstr(def.desc), cstr(def.info), None, values, cstr(def.default_value)));
        d = d.add(1);
    }
    out
}

/// `SET_CORE_OPTIONS_V2`. Inside a category the shorter `*_categorised` texts are used, because the
/// category page already gives the context.
///
/// # Safety
/// `raw` points to a valid `retro_core_options_v2`.
pub unsafe fn parse_v2(raw: *const RawV2) -> (Vec<Category>, Vec<OptionDef>) {
    if raw.is_null() {
        return (Vec::new(), Vec::new());
    }
    let mut cats = Vec::new();
    let mut c = (*raw).categories;
    while !c.is_null() && !(*c).key.is_null() {
        let key = cstr((*c).key).unwrap_or_default();
        cats.push(Category { label: cstr((*c).desc).filter(|l| !l.is_empty()).unwrap_or_else(|| key.clone()), info: cstr((*c).info).unwrap_or_default(), key });
        c = c.add(1);
    }
    let mut out = Vec::new();
    let mut d = (*raw).definitions;
    while !d.is_null() && !(*d).key.is_null() {
        let def = &*d;
        let category = cstr(def.category_key).filter(|k| cats.iter().any(|c| c.key == *k));
        let (label, info) = if category.is_some() {
            (cstr(def.desc_categorised).or_else(|| cstr(def.desc)), cstr(def.info_categorised).or_else(|| cstr(def.info)))
        } else {
            (cstr(def.desc), cstr(def.info))
        };
        let values = read_values(&def.values);
        out.push(finish(cstr(def.key).unwrap_or_default(), label, info, category, values, cstr(def.default_value)));
        d = d.add(1);
    }
    (cats, out)
}

/// PSP defaults on the Brick card (`curation`).
pub const BRICK_PPSSPP: &[(&str, &str)] = &[
    ("ppsspp_frameskip", "disabled"),
    ("ppsspp_frameskiptype", "Number of frames"),
    ("ppsspp_auto_frameskip", "disabled"),
    ("ppsspp_internal_resolution", "480x272"),
    ("ppsspp_cpu_core", "JIT"),
    ("ppsspp_fast_memory", "enabled"),
    PPSSPP_GL,
];

/// PSP defaults on the Smart Pro S (Allwinner A523, Mali-G57 MC1 capped at 600 MHz, 1280x720 panel):
/// 2x internal resolution (`960x544`) with frameskip off, JIT, fast memory, and GLES backend, staying
/// thermal-balanced within 1 GB LPDDR4 + 512 MB zram while remaining user-overridable.
pub const SMARTPROS_PPSSPP: &[(&str, &str)] = &[
    ("ppsspp_frameskip", "disabled"),
    ("ppsspp_frameskiptype", "Number of frames"),
    ("ppsspp_auto_frameskip", "disabled"),
    ("ppsspp_internal_resolution", "960x544"),
    ("ppsspp_cpu_core", "JIT"),
    ("ppsspp_fast_memory", "enabled"),
    PPSSPP_GL,
];

/// PSP everywhere pocket-core runs on Linux (`curation`): PPSSPP draws with OpenGL (ES), the only hardware context pocket-core
/// gives a core (`hw_render`). ROCKNIX's RetroArch options set "vulkan" on RK3566 (retroarch-core-options.cfg), pocket-core
/// reads those for 3D cores (`hw_render::retroarch_options`), and with "vulkan" PPSSPP asks only for Vulkan, gets a refusal
/// ("[hw] refused context type 6") and draws in software: 18 instead of 59 fps on the RG556 with an RK3566 card (28.11.2026).
/// A curated key keeps the RetroArch value out (`filter_retroarch`), `BINDING` a value saved for a game or console from the
/// time the row was shown. Hidden: "vulkan" ends in software.
pub const PPSSPP_GL: (&str, &str) = ("ppsspp_backend", "opengl");
/// PPSSPP 2's "VR Mode (Vulkan)": it needs a headset's stereo views from the frontend, which no handheld has.
const PPSSPP_VR: &str = "ppsspp_vr_mode";
const PPSSPP_HIDDEN: &[&str] = &["ppsspp_backend", PPSSPP_VR];

/// N64 defaults on the Brick card (`curation`).
pub const BRICK_MUPEN64: &[(&str, &str)] =
    &[("mupen64plus-EnableCopyColorToRDRAM", "Off"), ("mupen64plus-ThreadedRenderer", "True"), ("mupen64plus-EnableNativeResFactor", "1")];

/// N64 defaults on the Smart Pro S (8x Cortex-A55, Mali-G57 MC1 capped at 600 MHz): 2x internal resolution (640x480)
/// with the threaded renderer and fast default RDRAM copy off (per-game compatibility profiles still enable Async/Sync
/// for titles that need framebuffer readbacks).
pub const SMARTPROS_MUPEN64: &[(&str, &str)] = &[
    ("mupen64plus-EnableCopyColorToRDRAM", "Off"),
    ("mupen64plus-EnableCopyDepthToRDRAM", "Off"),
    ("mupen64plus-ThreadedRenderer", "True"),
    ("mupen64plus-EnableNativeResFactor", "2"),
];

/// Dreamcast (Flycast) defaults on the Brick card (`curation`).
pub const BRICK_FLYCAST: &[(&str, &str)] = &[
    ("flycast_per_content_vmus", "VMU A1"),
    ("flycast_internal_resolution", "640x480"),
    ("flycast_threaded_rendering", "enabled"),
    ("flycast_alpha_sorting", "per-triangle (normal)"),
    ("flycast_anisotropic_filtering", "off"),
    ("flycast_mipmapping", "disabled"),
];

/// Dreamcast (Flycast) defaults on the Smart Pro S (Mali-G57 MC1 capped at 600 MHz): 640x480 native resolution with
/// threaded rendering and per-triangle alpha sorting to stay cool and within 1 GB LPDDR4, while enabling hardware
/// mipmapping and 4x anisotropic filtering that PowerVR GE8300 disables.
pub const SMARTPROS_FLYCAST: &[(&str, &str)] = &[
    ("flycast_per_content_vmus", "VMU A1"),
    ("flycast_internal_resolution", "640x480"),
    ("flycast_threaded_rendering", "enabled"),
    ("flycast_alpha_sorting", "per-triangle (normal)"),
    ("flycast_anisotropic_filtering", "4"),
    ("flycast_mipmapping", "enabled"),
];

const FLYCAST_HIDDEN: &[&str] = &[
    "flycast_per_content_vmus",
    "flycast_vmu*",
    "flycast_lightgun*",
    "flycast_show_*",
    "flycast_network_output",
    "flycast_upnp",
    "flycast_emulate_bba",
];

/// Our curation of one core: values that suit a handheld better than the core's own defaults, and
/// options that only confuse there (they keep their default and stay out of the menu). Keys a core
/// doesn't have, and values it doesn't offer, are ignored, so entries for newer or older versions
/// of a core are harmless. A key ending in `*` stands for every key with that start.
#[derive(Clone, Copy, Default)]
pub struct Curation {
    pub defaults: &'static [(&'static str, &'static str)],
    pub hidden: &'static [&'static str],
    /// When not empty, the menu shows only these (the other way round from `hidden`, for cores with dozens of knobs).
    pub only: &'static [&'static str],
}

fn key_matches(pattern: &str, key: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => key.starts_with(prefix),
        None => pattern == key,
    }
}

impl Curation {
    fn shows(&self, key: &str) -> bool {
        (self.only.is_empty() || self.only.iter().any(|p| key_matches(p, key))) && !self.hidden.iter().any(|p| key_matches(p, key))
    }
}

/// Per-game defaults resolved from `assets/data/game-profiles/*.toml` (`game_profiles`) by filename stem only
/// (no image I/O on this compatibility path). Callers with a full ROM path and system should call
/// `crate::game_profiles::resolve` directly to include N64 header identification and device-tier defaults.
pub fn game_defaults(core: &str, rom: &Path) -> Vec<(&'static str, &'static str)> {
    let stem = rom.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let id = crate::game_profiles::RomIdentity::from_stem(&stem);
    crate::game_profiles::resolve_profile_only("", core, &id, crate::device_tier::here(), crate::game_profiles::Capabilities::here()).options
}

/// Defaults fill missing keys only. Prefer passing `OptionLayers` into `OptionSet::with_layers` so
/// recommended profiles sit strictly above RetroArch's underlay and survive `Restore defaults`.
pub fn add_game_defaults(options: &mut Vec<(&str, &str)>, core: &str, rom: &Path) {
    for (key, value) in game_defaults(core, rom) {
        if !options.iter().any(|(k, _)| *k == key) {
            options.push((key, value));
        }
    }
}

/// Hardware curation tier on Linux: PowerVR GE8300 TrimUI boards, Mali-G57 Smart Pro S, or standard Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrickCuration {
    Standard,
    PowerVr,
    SmartProS,
}

fn active_brick_curation() -> BrickCuration {
    #[cfg(feature = "brick")]
    {
        match crate::brick_profile::board() {
            Some(crate::brick_profile::Board::SmartProS) => BrickCuration::SmartProS,
            Some(_) | None => BrickCuration::PowerVr,
        }
    }
    #[cfg(not(feature = "brick"))]
    {
        BrickCuration::Standard
    }
}

/// Curation by the core's file name without `_libretro.so` (`gambatte`, `mgba`, …).
/// Checked against the option lists on the device (`pocket-core --dump-options`, 2026-10-21): gambatte,
/// mgba, nestopia, snes9x, genesis_plus_gx, beetle_pce_fast, pcsx_rearmed, picodrive. The pinned Android
/// Sega cores have additional defaults in `android_curation`; installed Linux profiles stay as before.
pub fn curation(core: &str) -> Curation {
    curation_for_profile(core, active_brick_curation())
}

pub(crate) fn curation_for_profile(core: &str, profile: BrickCuration) -> Curation {
    match core {
        // Game Boy and Game Boy Color. A DMG game gets its game-specific colours when the core knows
        // them (Auto), else the classic green. The start-up logo animation of an official boot ROM
        // costs seconds on every start, so it is off.
        "gambatte" => Curation {
            defaults: &[("gambatte_gb_colorization", "auto"), ("gambatte_gb_bootloader", "disabled")],
            hidden: &[
                "gambatte_audio_resampler",
                "gambatte_gb_hwmode",
                "gambatte_gb_bootloader",
                // Fan palette packs: each has its own option, which this version of the core shows whatever
                // "Internal Palette" says. The built-in GB and GBC palettes are plenty.
                "gambatte_gb_palette_*",
                "gambatte_turbo_period",
                "gambatte_rumble_level",
                "gambatte_show_gb_link_settings",
                "gambatte_gb_link_*",
            ],
            only: &[],
        },
        // Game Boy Advance: gpSP is the default on H700.
        "gpsp" => Curation {
            // A cartridge keeps ticking while the game is off, including after loading an old deterministic state.
            defaults: &[("gpsp_rtc_time_source", "system")],
            hidden: &[],
            only: &[],
        },
        // Game Boy Advance. mGBA also plays Game Boy games, but those run on gambatte here, so the
        // Game Boy palette and model options are left out, as are BIOS choices (the intro is skipped)
        // and frameskip (the host paces frames itself).
        "mgba" => Curation {
            defaults: &[("mgba_skip_bios", "ON")],
            hidden: &["mgba_gb_*", "mgba_use_bios", "mgba_skip_bios", "mgba_sgb_borders", "mgba_force_gbp", "mgba_idle_optimization", "mgba_frameskip*"],
            only: &[],
        },
        // arqGBA (the GBA default on Android and the Brick, Runs on elsewhere): Game Boy Advance, Game Boy and Game Boy Color. A small set, as for mGBA: frame skip, the
        // colour correction of each screen, the Game Boy's colours and the BIOS. The core shows only those of the game's
        // console. Its intro, boot logo and restart combo are off as on the other cores (Console boot screen brings the
        // intro back, `boot_screen`); L2/R2 and L3 leave fast-forward to pocket-ui's own (pause menu, hotkeys). Its link,
        // netplay, save-folder and backup options stay hidden: the in-game save is the one every core shares.
        // Checked against `pocket-core --dump-options` of arqGBA 2.6.1 (111 options).
        "armgba" => Curation {
            defaults: &[
                ("arq_gba_skip_bios", "enabled"),
                ("arq_gba_gb_boot_rom", "disabled"),
                ("arq_gba_restart_buttons", "off"),
                ("arq_gba_l2_r2", "turbo"),
                ("arq_gba_l3_button", "off"),
            ],
            hidden: &[],
            only: &["arq_gba_frame_skip", "arq_gba_color_correction", "arq_gba_gb_color_correction", "arq_gba_gb_screen", "arq_gba_bios"],
        },
        // GBA DS (optional dual-screen GBA core): pocket-ui splits the packed 480x640 stacked frame across two displays
        // itself rather than using the SET_VIDEO_VIEWS extension, so gbads_views stays off and hidden.
        "gba_ds" => Curation {
            defaults: &[("gbads_views", "disabled")],
            hidden: &["gbads_views"],
            only: &[],
        },
        // NES. Removing the sprite limit stops the flicker many games show, at no cost in accuracy that anyone sees.
        "nestopia" => Curation {
            defaults: &[("nestopia_nospritelimit", "enabled")],
            hidden: &[
                "nestopia_fds_savefile_format",
                "nestopia_dmc_pop_reducer",
                "nestopia_genie_distortion",
                "nestopia_show_advanced_av_settings",
                "nestopia_audio_vol_*",
                "nestopia_select_adapter",
                "nestopia_button_shift",
                "nestopia_arkanoid_*",
                "nestopia_zapper_device",
                "nestopia_show_crosshair",
                "nestopia_turbo_pulse",
                "nestopia_ram_power_state",
            ],
            only: &[],
        },
        // SNES. Light guns, per-channel volumes and layer switches are for debugging or for hardware this device doesn't have.
        "snes9x" => Curation {
            defaults: &[],
            hidden: &[
                "snes9x_region",
                "snes9x_audio_interpolation",
                "snes9x_superfx_timing",
                "snes9x_randomize_memory",
                "snes9x_block_invalid_vram_access",
                "snes9x_echo_buffer_hack",
                "snes9x_msu1_enhanced_audio",
                "snes9x_show_lightgun_settings",
                "snes9x_lightgun_mode",
                "snes9x_superscope_*",
                "snes9x_justifier*",
                "snes9x_rifle_*",
                "snes9x_show_advanced_av_settings",
                "snes9x_layer_*",
                "snes9x_gfx_transp",
                "snes9x_sndchan_volume_*",
            ],
            only: &[],
        },
        // Mega Drive, Master System, Game Gear (and Mega CD). The low-pass filter takes the harshness out of the FM chip, as the
        // analog output stage of the real console did.
        "genesis_plus_gx" | "genesis_plus_gx_wide" => Curation {
            defaults: &[("genesis_plus_gx_no_sprite_limit", "enabled"), ("genesis_plus_gx_audio_filter", "low-pass")],
            hidden: &[
                "genesis_plus_gx_system_hw",
                "genesis_plus_gx_vdp_mode",
                "genesis_plus_gx_bios",
                "genesis_plus_gx_system_bram",
                "genesis_plus_gx_cart_bram",
                "genesis_plus_gx_cart_size",
                "genesis_plus_gx_add_on",
                "genesis_plus_gx_lock_on",
                "genesis_plus_gx_render",
                "genesis_plus_gx_frameskip*",
                "genesis_plus_gx_ym2413*",
                "genesis_plus_gx_cdda_volume",
                "genesis_plus_gx_pcm_volume",
                "genesis_plus_gx_audio_eq_*",
                "genesis_plus_gx_gun_*",
                "genesis_plus_gx_invert_mouse",
                "genesis_plus_gx_enhanced_vscroll*",
                "genesis_plus_gx_overclock",
                "genesis_plus_gx_force_dtack",
                "genesis_plus_gx_addr_error",
                "genesis_plus_gx_cd_*",
                "genesis_plus_gx_show_advanced_audio_settings",
                "genesis_plus_gx_*_channel_*",
            ],
            only: &[],
        },
        // PC Engine / TurboGrafx-16 and PC Engine CD.
        "beetle_pce_fast" | "mednafen_pce_fast" => Curation {
            defaults: &[("pce_fast_nospritelimit", "enabled")],
            hidden: &[],
            only: &[
                "pce_fast_palette",
                "pce_fast_nospritelimit",
                "pce_fast_default_joypad_type_p1",
                "pce_fast_cdbios",
                "pce_fast_hoverscan",
                "pce_fast_aspect_ratio",
            ],
        },
        // PlayStation: only what changes the picture or the sound; the rest are CPU tricks and gun calibration.
        "pcsx_rearmed" => Curation {
            defaults: &[("pcsx_rearmed_show_bios_bootlogo", "disabled"), ("pcsx_rearmed_display_info", "disabled")],
            hidden: &[],
            only: &[
                "pcsx_rearmed_neon_enhancement_enable",
                "pcsx_rearmed_dithering",
                "pcsx_rearmed_spu_reverb",
                "pcsx_rearmed_spu_interpolation",
                "pcsx_rearmed_region",
                "pcsx_rearmed_memcard1",
            ],
        },
        // PlayStation (SwanStation): Auto renderer selects GLES3 today and switches to Vulkan once available;
        // Libretro memory card 1 keeps `.srm` saves shared with PCSX ReARMed.
        "swanstation" => Curation {
            defaults: &[
                ("swanstation_GPU_Renderer", "Auto"),
                ("swanstation_BIOS_PatchFastBoot", "true"),
                ("swanstation_Display_ShowOSDMessages", "false"),
                ("swanstation_MemoryCards_Card1Type", "Libretro"),
            ],
            hidden: &[],
            only: &[
                "swanstation_GPU_ResolutionScale",
                "swanstation_GPU_PGXPEnable",
                "swanstation_GPU_PGXPCulling",
                "swanstation_GPU_PGXPTextureCorrection",
                "swanstation_GPU_WidescreenHack",
                "swanstation_Display_AspectRatio",
                "swanstation_GPU_TrueColor",
                "swanstation_GPU_TextureFilter",
                "swanstation_GPU_DownsampleMode",
                "swanstation_GPU_Renderer",
                "swanstation_Controller1_Type",
            ],
        },
        // DOS (DOSBox Pure): touchpad mouse, L3 on-screen keyboard and CRT 4:3 aspect correction.
        "dosbox_pure" => Curation {
            defaults: &[
                ("dosbox_pure_mouse_input", "pad"),
                ("dosbox_pure_on_screen_keyboard", "keyboard"),
                ("dosbox_pure_aspect_correction", "true"),
            ],
            hidden: &[],
            only: &[],
        },
        "picodrive" => Curation {
            defaults: &[("picodrive_sprlim", "enabled")],
            hidden: &[],
            only: &[
                "picodrive_region",
                "picodrive_aspect",
                "picodrive_ggghost",
                "picodrive_sprlim",
                "picodrive_audio_filter",
                "picodrive_lowpass_range",
                "picodrive_input1",
                "picodrive_input2",
            ],
        },
        // Dreamcast. One memory card per game, as ROCKNIX's standalone Flycast keeps them; pocket-core
        // links it to that emulator's file (`vfs::share_flycast_vmus`), so saves carry over both ways.
        // On PowerVR GE8300 TrimUI boards, Flycast keeps its fast PowerVR defaults; Smart Pro S (Mali-G57)
        // keeps 640x480 threaded rendering while enabling hardware mipmapping and 4x anisotropic filtering.
        "flycast" if profile == BrickCuration::PowerVr => Curation { defaults: BRICK_FLYCAST, hidden: FLYCAST_HIDDEN, only: &[] },
        "flycast" if profile == BrickCuration::SmartProS => Curation { defaults: SMARTPROS_FLYCAST, hidden: FLYCAST_HIDDEN, only: &[] },
        "flycast" => Curation {
            defaults: &[("flycast_per_content_vmus", "VMU A1")],
            hidden: FLYCAST_HIDDEN,
            only: &[],
        },
        // Dreamcast (Nodosumi): fast hardware depth on tile GPUs (accurate depth remains selectable),
        // 640x480 native internal resolution, 1x RTT, and debug statistics logging hidden.
        "nodosumi" => Curation {
            defaults: &[
                ("nodosumi_internal_resolution", "640x480"),
                ("nodosumi_rtt_upscale", "1x"),
                ("nodosumi_accurate_depth", "disabled"),
                ("nodosumi_bios", "disabled"),
                ("nodosumi_stats", "disabled"),
            ],
            hidden: &["nodosumi_bios", "nodosumi_stats"],
            only: &[],
        },
        // Nintendo DS. The 1240x1080 screen is nearly square, so the two screens stacked fill it best
        // (720x1080, each screen 2.8x); R3 cycles to side by side (the standalone melonDS layout) and to
        // each screen alone. Touch: right stick moves the pointer, R2 touches (or the touch screen).
        // Controls adds remappable DS actions; on a pad without sticks L2 toggles stylus and R2 cycles layouts.
        // PSP on the TrimUI Brick and Smart Pro (one card, A133P): Frameskip stays off (disabled) with the PSP's own
        // 480x272, JIT and fast memory. Measured on the Brick in GTA: Chinatown Wars 3D city (29.11.2026): frameskip=1
        // dropped it to 15.0 visible fps (57.3 ms core p50, 22,063 active dropped audio frames in 60 s), while
        // frameskip=disabled held full 30 real game fps / 60 Hz paced (8.9 ms core p50, 0 missed refreshes in steady
        // state, 0 ALSA xruns, 0 active dropped audio frames). Defaults only: a value chosen in Options › Emulator wins.
        // Auto frameskip stays off: it skips by the wall clock, and the player paces the core itself.
        "ppsspp" if profile == BrickCuration::PowerVr => Curation { defaults: BRICK_PPSSPP, hidden: PPSSPP_HIDDEN, only: &[] },
        // PSP on the Smart Pro S (Mali-G57 capped at 600 MHz, 1280x720 panel): 2x (960x544), frameskip off, JIT and fast memory.
        "ppsspp" if profile == BrickCuration::SmartProS => Curation { defaults: SMARTPROS_PPSSPP, hidden: PPSSPP_HIDDEN, only: &[] },
        // PSP on every other Linux handheld, the small chips (H700, RK3566, RK3326) included since 0.8.1: OpenGL (ES) only
        // (`PPSSPP_GL`), the core's own speed defaults otherwise.
        "ppsspp" => Curation { defaults: &[PPSSPP_GL], hidden: PPSSPP_HIDDEN, only: &[] },
        // N64 on the TrimUI Brick and Smart Pro (A133P, PowerVR GE8300). GLideN64 copies every picture back into the N64's memory
        // by default ("Async"): on this GPU that cost about 2.7 ms a frame, and with the picture on the screen directly
        // (`brick_gles`, the direct way) what it copied back showed as old pictures and noise in the black frame around the
        // N64's picture; the read-back had a strip of it on the left. Off: Super Mario 64 44.7 -> 51.8 fps in a 30 s run, the
        // frame clean (Brick, 2026-11-26). The threaded renderer (ROCKNIX's default on every handheld, and ours on Android) emulates
        // and draws on two cores: the worst frames 20 instead of 36 ms. The N64's own resolution (factor 1, ROCKNIX's H700 and
        // RK3326 default) instead of 640x480: busy scenes waited for the GPU, Banjo-Kazooie's intro 37 -> 53 fps, Zelda's title
        // flight 41 -> 46 fps. The card has no Resolution row (`render_scale`). Defaults only: Options › Emulator wins, e.g. for
        // a game whose effect needs the copy.
        "mupen64plus_next" if profile == BrickCuration::PowerVr => Curation { defaults: BRICK_MUPEN64, ..Curation::default() },
        // N64 on the Smart Pro S (Mali-G57 capped at 600 MHz): 2x internal resolution (640x480) with threaded rendering;
        // per-game compatibility profiles sit above this layer for games that need colour or depth readbacks.
        "mupen64plus_next" if profile == BrickCuration::SmartProS => Curation { defaults: SMARTPROS_MUPEN64, ..Curation::default() },
        // dsperate_gpu3d_scale: Options → Picture → Resolution decides it where the handheld has the row (`render_scale`, its GPU
        // raster); elsewhere it stays 1, the software renderer. Read at load only (the core's "(restart)").
        "dsperate" => Curation {
            defaults:&[("dsperate_frameskip","auto"),("dsperate_slot2","empty"),("dsperate_analog","off")],
            hidden:&["dsperate_jit","dsperate_frameskip","dsperate_gpu3d_scale"],
            only:&[],
        },
        "melondsds" => Curation {
            defaults: &[
                ("melonds_number_of_screen_layouts", "4"),
                ("melonds_screen_layout1", "top-bottom"),
                ("melonds_screen_layout2", "left-right"),
                ("melonds_screen_layout3", "top"),
                ("melonds_screen_layout4", "bottom"),
                ("melonds_touch_mode", "auto"),
                ("melonds_mic_input", "blow"),
                ("melonds_mic_input_active", "hold"),
                ("melonds_show_cursor", "timeout"),
            ],
            hidden: &[
                "melonds_jit_*",
                "melonds_mic_input*",
                "melonds_network_mode",
                "melonds_mac_address_mode",
                "melonds_firmware_wfc_dns",
                "melonds_dsi_*",
                "melonds_homebrew_*",
                "melonds_sysfile_mode",
                "melonds_battery_update_interval",
                "melonds_ds_battery_ok_threshold",
                "melonds_solar_sensor_host_sensor",
                "melonds_show_unsupported_features",
                "melonds_show_bios_warnings",
                "melonds_audio_bitdepth",
                // The renderer and its resolution stay the core's: software, the DS's own 256x192 a screen. Switching to OpenGL
                // mid-game asks for a new GL context, which pocket-core makes only while a game loads; and OpenGL (Classic) at 2x
                // drew the 3D textures as stripes on the Mini V2 (HeartGold's floors, Super Mario 64 DS's grass; docs/HOST.md,
                // "DS 2x"). Android's core has no OpenGL at all.
                "melonds_render_mode",
                "melonds_opengl_resolution",
            ],
            only: &[],
        },
        // Nintendo 3DS (Azahar): Auto selects Vulkan when available and GLES 3.2 otherwise; hardware shaders and
        // disk shader cache stay on, and the stacked default layout matches the dual-screen splitter.
        "azahar" => Curation {
            defaults: &[
                ("citra_graphics_api", "Auto"),
                ("citra_use_hw_shader", "enabled"),
                ("citra_use_disk_shader_cache", "enabled"),
                ("citra_layout_option", "default"),
                ("citra_swap_screen", "Top"),
                ("citra_render_3d", "off"),
            ],
            hidden: &["citra_dump_textures", "citra_custom_textures", "citra_use_virtual_sd", "citra_use_libretro_save_path"],
            only: &[
                "citra_resolution_factor",
                "citra_graphics_api",
                "citra_layout_option",
                "citra_swap_screen",
                "citra_is_new_3ds",
                "citra_use_hw_shader",
                "citra_use_disk_shader_cache",
                "citra_shaders_accurate_mul",
                "citra_texture_filter",
                "citra_region_value",
                "citra_language_value",
            ],
        },
        // GameCube and Wii (Dolphin): hardware renderer (Vulkan negotiation v2 with GLES 3.2/3.0 fallback),
        // asynchronous ubershaders to avoid shader-compile stutter, OSD messages hidden, right-stick IR pointer for Wii.
        "dolphin" => Curation {
            defaults: &[
                ("dolphin_renderer", "Hardware"),
                ("dolphin_osd_enabled", "disabled"),
                ("dolphin_shader_compilation_mode", "2"),
                ("dolphin_skip_gc_bios", "enabled"),
                ("dolphin_fastmem", "enabled"),
                ("dolphin_dsp_hle", "enabled"),
                ("dolphin_widescreen", "enabled"),
                ("dolphin_ir_mode", "1"),
            ],
            hidden: &[
                "dolphin_log_*",
                "dolphin_debug_*",
                "dolphin_vr_*",
                "dolphin_bluetooth_passthrough",
                "dolphin_osd_enabled",
            ],
            only: &[
                "dolphin_efb_scale",
                "dolphin_shader_compilation_mode",
                "dolphin_wait_for_shaders",
                "dolphin_aspect_ratio",
                "dolphin_widescreen",
                "dolphin_widescreen_hack",
                "dolphin_anti_aliasing",
                "dolphin_max_anisotropy",
                "dolphin_ir_mode",
                "dolphin_language",
            ],
        },
        _ => Curation::default(),
    }
}

/// Platform-specific defaults retain the common option policy unless Android needs a different clock.
pub fn android_curation(core: &str) -> Curation {
    match core {
        // Android already clocks retro_run and presentation. Yaba's busy-wait limiter
        // otherwise consumes the paint budget: 60 core pictures became 15 presentations/s.
        "yabasanshiro" => Curation { defaults: &[("yabasanshiro_frameskip", "disabled")], ..curation(core) },
        // PSP on Android keeps the core's own choice: Android's player says it prefers GLES 3 (`android_hw_render`), and the
        // pinned core is built for GLES only (cores.lock.json), so "auto" already draws with GLES there.
        "ppsspp" => Curation { hidden: &[PPSSPP_VR], ..Curation::default() },
        // A locked 30/20-Hz title can emit more than one vblank's sound per retro_run.
        // Let the core report that cadence instead of running its game and PCM at twice speed.
        // An explicit disabled setting still wins for games with an unlocked frame rate.
        "flycast" => Curation {
            defaults: &[
                ("reicast_per_content_vmus", "VMU A1"), ("flycast_per_content_vmus", "VMU A1"),
                ("reicast_detect_vsync_swap_interval", "enabled"), ("flycast_detect_vsync_swap_interval", "enabled"),
            ],
            hidden: &[
                "reicast_per_content_vmus", "reicast_vmu*", "reicast_lightgun*", "reicast_show_*",
                "reicast_network_output", "reicast_upnp", "reicast_emulate_bba",
                "flycast_per_content_vmus", "flycast_vmu*", "flycast_lightgun*", "flycast_show_*",
                "flycast_network_output", "flycast_upnp", "flycast_emulate_bba",
            ],
            ..curation(core)
        },
        // N64 as on Linux: ROCKNIX's RetroArch options (every device's, SM8250's too) run GLideN64's threaded renderer, so the
        // N64 itself runs on the core's own thread and retro_run only replays its GL calls. Android had the core's default
        // (off): emulation and every GL call on the player's one thread, 9 ms a picture at the clock the governor gives it,
        // peaks over 20 ms, a repeated or doubled picture in 15 of 60 a second on the Retroid Pocket Mini V2 (17.11.2026).
        "mupen64plus_next" => Curation { defaults: &[("mupen64plus-ThreadedRenderer", "True")], ..curation(core) },
        // SNES on Android. bsnes declares 26 knobs in its own words ("PPU Deinterlace", "Coprocessor Prefer HLE"); a player
        // gets the six that change what they see or feel, in plain words (`plain_name`). The rest keep bsnes's defaults.
        "bsnes" => Curation {
            only: &["bsnes_aspect_ratio", "bsnes_ppu_no_sprite_limit", "bsnes_ppu_show_overscan", "bsnes_blur_emulation", "bsnes_cpu_overclock", "bsnes_sfx_overclock"],
            ..curation(core)
        },
        // Sega 32X on Android: default to standard 4:3 TV aspect instead of raw PAR while keeping aspect selectable.
        "picodrive" => Curation {
            defaults: &[("picodrive_sprlim", "enabled"), ("picodrive_aspect", "4/3")],
            ..curation(core)
        },
        _ => curation(core),
    }
}

/// An emulator option's name as a player reads it (Android's pause sheet, Options): for the options whose core words say
/// nothing to someone who only plays ("PPU No sprite limit", "SuperFX Coprocessor Overclocking"). None: the core's name
/// stays.
pub fn plain_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "bsnes_aspect_ratio" => "Aspect ratio",
        "bsnes_ppu_no_sprite_limit" | "snes9x_reduce_sprite_flicker" => "Less sprite flicker",
        "bsnes_ppu_show_overscan" => "Show screen edges",
        "bsnes_blur_emulation" => "TV blur",
        "bsnes_cpu_overclock" => "Console speed (less slowdown)",
        "bsnes_sfx_overclock" => "Super FX speed (Star Fox)",
        _ => return None,
    })
}

/// The option as a player reads it: its plain name (`plain_name`) and, for a speed in percent, "120%" instead of "120".
pub fn make_plain(option: &mut FileOption) {
    if let Some(name) = plain_name(&option.key) {
        option.label = name.into();
    }
    if option.key.ends_with("_overclock") {
        for value in &mut option.values {
            if !value.label.is_empty() && value.label.bytes().all(|b| b.is_ascii_digit()) {
                value.label = format!("{}%", value.label);
            }
        }
    }
}

/// Whether an option's name is in the emulator's own words, for those who know that core: a chip's or a technique's
/// name (PPU, DSP, HLE, VRAM, "Coprocessor", "Overclocking", "Hack"). Android's pause sheet puts those in the closed
/// "Advanced (this emulator)" group, whatever the core, so the open sections read as a player's settings.
pub fn insider_words(label: &str) -> bool {
    // Short capitals a player knows: picture and console names.
    const KNOWN: [&str; 25] = ["TV", "CRT", "LCD", "HD", "GB", "GBC", "GBA", "NES", "SNES", "DS", "PAL", "NTSC", "RGB", "FPS",
        "3D", "2D", "VMU", "UI", "ON", "OFF", "N64", "PSP", "PS1", "FM", "FX"];
    let lower = label.to_lowercase();
    // Phrases anywhere ("Overclocking", "Speed Hack"); short ones only as a whole word ("Controller" has no "LLE").
    let phrases = ["overclock", "coprocessor", "hack", "recompiler", "deinterlac", "entropy", "hotfix", "fast math", "interpolation",
        "delayed sync", "shadow ram", "blocking", "bios"];
    let short = ["hle", "lle", "jit", "vram", "dynarec"];
    phrases.iter().any(|w| lower.contains(w))
        || lower.split(|c: char| !c.is_alphanumeric()).any(|t| short.contains(&t))
        || label.split(|c: char| !c.is_alphanumeric()).any(|t| {
            t.len() >= 2 && t.chars().any(|c| c.is_ascii_alphabetic()) && t.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                && !KNOWN.contains(&t)
        })
}

/// The section of Android's Options page an emulator option goes in: 0 Picture, 1 Sound, 2 Controls, 3 Speed, 5 the closed
/// "Advanced (this emulator)" group (4 is Cheats, the player's own). By words of its key and name; one that needs a
/// `restart`, one in the emulator's own words (`insider_words`) and anything unknown go to Advanced. An option with a
/// plain name (`plain_name`) goes by that name alone: `bsnes_cpu_overclock` has "clock" in its key.
pub fn player_section(key: &str, label: &str, restart: bool) -> usize {
    let s = if plain_name(key).is_some() { label.to_lowercase() } else { format!("{key} {label}").to_lowercase() };
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if restart
        || insider_words(label)
        || has(&["bios", "model", "hardware", "preset", "sgb", "super game boy", "region", "boot", "firmware", "rtc", "system type", "revision", "memory", "ram ", "language", "date", "clock", "debug", "log"])
    {
        return 5;
    }
    if has(&["audio", "sound", "volume", "apu", "channel", "sample", "music", "sfx", "psg", "reverb", "stereo", "mono"]) {
        1
    } else if has(&["input", "controller", "pad", "turbo", "analog", "rumble", "mouse", "touch", "stylus", "button", "joystick", "lightgun", "gun", "keyboard", "deadzone"]) {
        2
    } else if has(&["frameskip", "frame skip", "overclock", "cpu", "speed", "cycle", "runahead", "sync", "lag", "timing", "accuracy", "underclock", "threads"]) {
        3
    } else if has(&["palette", "color", "colour", "filter", "blend", "blur", "video", "scale", "border", "aspect", "overscan", "crop", "resolution", "render", "screen", "display", "layout", "gamma", "lcd", "ghost", "interlac", "scanline", "texture", "upscal", "brightness", "contrast", "sprite"]) {
        0
    } else {
        5
    }
}

/// The core's id as used in `curation`: `mgba_libretro.so` and Android's
/// `libmgba_libretro.so` both name `mgba`. Custom library names stay unchanged.
pub fn core_id(core_path: &Path) -> String {
    let stem = core_path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    match stem.strip_suffix("_libretro") {
        Some(core) => core.strip_prefix("lib").unwrap_or(core).to_string(),
        None => stem.to_string(),
    }
}

/// Layered option inputs passed to [`OptionSet::with_layers`].
///
/// Precedence from lowest to highest:
/// 0. Core-declared default (`SET_CORE_OPTIONS*`)
/// 1. `underlay`: filtered RetroArch underlay (Linux 3D cores only), strictly below curation and profiles
/// 2. `curation`: core curation (`curation` / `android_curation`)
/// 2b. handheld capability defaults (`OptionSet::with_profile_defaults`, `handheld_profile`): above curation, below device tier
/// 3. `recommended`: system/device-tier defaults (console-wide, applies to every game on this console)
/// 4. `game_profile`: matched per-game compatibility profile (`game_profiles`, applies to this game only)
/// 5. `saved`: explicit pocket-ui comfort rows and manual user `opt.*` choices (always wins, except `BINDING`)
#[derive(Clone, Debug, Default)]
pub struct OptionLayers {
    pub underlay: Vec<(String, String)>,
    pub recommended: Vec<(String, String)>,
    pub game_profile: Vec<(String, String)>,
    pub saved: Vec<(String, String)>,
}

impl OptionLayers {
    /// The layers of a start in Android's player. The pinned Flycast there names every option `reicast_*`, while the device
    /// tiers and game profiles name them `flycast_*`: their values go in under both names, or none of them would reach the
    /// core. A `reicast_*` value already in the list stays (`render_scale::StartOption::place_recommended`).
    ///
    /// Not for Linux: dArkOS's Flycast reads `reicast_*` too, and there its start script turns `reicast_threaded_rendering`
    /// off in the RetroArch file beneath these layers, because that build crashes saving a state with it on.
    pub fn for_android(
        core: &str,
        mut recommended: Vec<(String, String)>,
        mut game_profile: Vec<(String, String)>,
        saved: Vec<(String, String)>,
    ) -> Self {
        if core == "flycast" {
            for layer in [&mut recommended, &mut game_profile] {
                let named: Vec<_> = layer
                    .iter()
                    .filter_map(|(k, v)| Some((format!("reicast_{}", k.strip_prefix("flycast_")?), v.clone())))
                    .filter(|(k, _)| !layer.iter().any(|(have, _)| have == k))
                    .collect();
                layer.extend(named);
            }
        }
        OptionLayers { underlay: Vec::new(), recommended, game_profile, saved }
    }
}

/// All options of the running core and their current values.
#[derive(Default)]
pub struct OptionSet {
    pub categories: Vec<Category>,
    pub options: Vec<OptionDef>,
    current: HashMap<String, String>,
    /// Every value `GET_VARIABLE` has handed to the core, by value. libretro lets a core keep that pointer (many
    /// compare it with the next one, or read it again later), so none is freed while the core runs: a change
    /// from the pause menu or a repeated `SET_VARIABLES` leaves them alone. One copy per distinct value, so
    /// this stays as small as the core's value lists. A `CString` keeps its bytes in place when the map grows.
    handed_out: HashMap<String, CString>,
    /// Layer 1: filtered RetroArch underlay (Linux 3D cores), strictly below curation and recommended profiles.
    underlay: HashMap<String, String>,
    /// Layer 2: core curation defaults.
    curated: HashMap<String, String>,
    /// Layer 2b: handheld capability defaults `(key, candidate_values)` (`handheld_profile::HandheldCaps::core_option_defaults`):
    /// above curation and the RetroArch underlay, below device-tier, game profile and saved values.
    profile_defaults: Vec<(&'static str, &'static [&'static str])>,
    /// Layer 3: console-wide system/device-tier defaults (without per-game profile).
    recommended: HashMap<String, String>,
    /// Layer 4: matched per-game compatibility profile (this game only; overlaid onto `OptionDef.default`).
    game_profile: HashMap<String, String>,
    curation: Curation,
    /// Layers 5 & 6: explicit pocket-ui rows and user-saved values (`opt.*` of the console/game file), without the prefix.
    saved: HashMap<String, String>,
    /// Values the core is given for now in place of the player's (`hold`); the menu and the saved ones know nothing of them.
    held: HashMap<String, String>,
    /// A value changed since the core last asked (`GET_VARIABLE_UPDATE`).
    changed: bool,
    /// The snapshot file is out of date.
    dirty: bool,
    /// Options a pocket-ui row decides instead (`render_scale::CORE_KEYS` where Options → Picture → Resolution is there):
    /// left out of the Emulator page like `curation`'s hidden ones, so there is one place for them.
    pub row_decides: Vec<&'static str>,
}

/// Curated values no saved choice overrides: the menu has no row for them, and every other value breaks the game. Only where
/// the curation sets the key (Android's PPSSPP keeps its own choice).
const BINDING: &[&str] = &[PPSSPP_GL.0, "melonds_mic_input", "melonds_mic_input_active"];

/// The saved values without the ones `BINDING` makes ours. Their files stay as they are.
fn unbound(curation: &Curation, saved: &[(String, String)]) -> HashMap<String, String> {
    let binds = |k: &str| BINDING.contains(&k) && curation.defaults.iter().any(|(c, _)| *c == k);
    saved.iter().filter(|(k, _)| !binds(k)).cloned().collect()
}

impl OptionSet {
    pub fn new(curation: Curation, saved: &[(String, String)]) -> Self {
        Self::with_layers(curation, &OptionLayers { saved: saved.to_vec(), ..Default::default() })
    }

    /// Creates an option set with full precedence layering (underlay < curation < recommended < game_profile < saved).
    pub fn with_layers(curation: Curation, layers: &OptionLayers) -> Self {
        OptionSet {
            underlay: unbound(&curation, &layers.underlay),
            curated: curation.defaults.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            recommended: unbound(&curation, &layers.recommended),
            game_profile: unbound(&curation, &layers.game_profile),
            saved: unbound(&curation, &layers.saved),
            curation,
            ..Default::default()
        }
    }

    /// Attaches handheld profile default candidates (`handheld_profile::HandheldCaps::core_option_defaults`).
    pub fn with_profile_defaults(mut self, defaults: &[(&'static str, &'static [&'static str])]) -> Self {
        self.profile_defaults = defaults.to_vec();
        self
    }

    /// True when the core declared at least one of `keys`.
    pub fn has_any_option(&self, keys: &[&str]) -> bool {
        self.options.iter().any(|o| keys.contains(&o.key.as_str()))
    }

    /// True when the player explicitly saved at least one of `keys`.
    pub fn has_any_saved(&self, keys: &[&str]) -> bool {
        keys.iter().any(|k| self.saved.contains_key(*k))
    }

    /// The first handheld profile candidate (Layer 2b) the core offers for `def`.
    fn handheld_default(&self, def: &OptionDef) -> Option<&'static str> {
        let (_, candidates) = self.profile_defaults.iter().find(|(k, _)| *k == def.key)?;
        candidates.iter().copied().find(|v| def.has_value(v))
    }

    /// True when Layer 2 (curation), Layer 2b (handheld profile) or Layer 3 (system/device-tier defaults) supplies a
    /// valid default for `def`.
    fn has_system_recommended_or_curated(&self, def: &OptionDef) -> bool {
        self.recommended.get(&def.key).is_some_and(|v| def.has_value(v))
            || self.handheld_default(def).is_some()
            || self.curated.get(&def.key).is_some_and(|v| def.has_value(v))
    }

    /// True when Layer 2 (curation), Layer 3 (device-tier), or Layer 4 (per-game profile) supplies a valid default.
    fn has_recommended_or_curated(&self, def: &OptionDef) -> bool {
        self.game_profile.get(&def.key).is_some_and(|v| def.has_value(v))
            || self.has_system_recommended_or_curated(def)
    }

    /// Effective value when no Layer 5/6 user or comfort-row choice is saved for `def`:
    /// Layer 4/3 (`recommended`) > Layer 2 (`curated`) > Layer 1 (`underlay`) > Layer 0 (core default).
    fn effective_default<'a>(&'a self, def: &'a OptionDef) -> &'a str {
        if !self.has_recommended_or_curated(def) {
            if let Some(u) = self.underlay.get(&def.key).filter(|u| def.has_value(u)) {
                return u.as_str();
            }
        }
        def.default.as_str()
    }

    /// The core declares (or re-declares) its options. Values already chosen stay when still valid.
    pub fn declare(&mut self, categories: Vec<Category>, defs: Vec<OptionDef>) {
        let old_visible: HashMap<String, bool> = self.options.iter().map(|o| (o.key.clone(), o.visible)).collect();
        self.categories = categories;
        self.options.clear();
        for mut def in defs {
            if def.values.is_empty() {
                continue;
            }
            if let Some(c) = self.curated.get(&def.key).filter(|c| def.has_value(c)) {
                def.default = c.clone();
            }
            if let Some(h) = self.handheld_default(&def) {
                def.default = h.to_string();
            }
            if let Some(r) = self.recommended.get(&def.key).filter(|r| def.has_value(r)) {
                def.default = r.clone();
            }
            let system_default = def.default.clone();
            def.system_underlay = !self.has_system_recommended_or_curated(&def)
                && self.underlay.get(&def.key).is_some_and(|u| u != &system_default && def.has_value(u));
            if let Some(g) = self.game_profile.get(&def.key).filter(|g| def.has_value(g)) {
                def.default = g.clone();
            }
            def.system_default = (system_default != def.default).then_some(system_default);
            def.hidden = !self.curation.shows(&def.key) || self.row_decides.iter().any(|k| *k == def.key);
            def.visible = old_visible.get(&def.key).copied().unwrap_or(true);
            let value = self
                .current
                .get(&def.key)
                .map(String::as_str)
                .filter(|v| def.has_value(v))
                .or_else(|| self.saved.get(&def.key).map(String::as_str).filter(|v| def.has_value(v)))
                .unwrap_or_else(|| self.effective_default(&def))
                .to_string();
            self.current.insert(def.key.clone(), value);
            if let Some(slot) = self.options.iter_mut().find(|o| o.key == def.key) {
                *slot = def;
            } else {
                self.options.push(def);
            }
        }
        self.current.retain(|k, _| self.options.iter().any(|o| o.key == *k));
        self.changed = true;
        self.dirty = true;
    }

    /// Visible options where Layer 1 (`underlay`) actually supplies the effective default (not overridden by
    /// Layer 2 curation or Layer 3/4 recommended profiles) and differs from `option.default`.
    pub fn active_underlay(&self, visible: &[FileOption]) -> BTreeMap<String, String> {
        visible
            .iter()
            .filter_map(|o| {
                let def = self.def(&o.key)?;
                if self.has_recommended_or_curated(def) {
                    return None;
                }
                let u = self.underlay.get(&o.key)?;
                (u != &o.default && o.values.iter().any(|fv| fv.value == *u)).then(|| (o.key.clone(), u.clone()))
            })
            .collect()
    }

    pub fn def(&self, key: &str) -> Option<&OptionDef> {
        self.options.iter().find(|o| o.key == key)
    }

    /// The answer to `GET_VARIABLE`: the current value as a C string that stays valid as long as this option
    /// set (until the next `Core::load`), see `handed_out`.
    pub fn get_c(&mut self, key: &str) -> Option<*const c_char> {
        let value = self.held.get(key).or_else(|| self.current.get(key))?;
        if let Some(c) = self.handed_out.get(value) {
            return Some(c.as_ptr());
        }
        let c = CString::new(value.as_str()).unwrap_or_default();
        let ptr = c.as_ptr();
        self.handed_out.insert(value.clone(), c);
        Some(ptr)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.current.get(key).map(String::as_str)
    }

    /// Sets a value if the core offers it. Returns true when it changed.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let Some(def) = self.def(key) else { return false };
        if !def.has_value(value) || self.get(key) == Some(value) {
            return false;
        }
        self.current.insert(key.to_string(), value.to_string());
        self.changed = true;
        self.dirty = true;
        true
    }

    /// Gives the core `value` for `key` until `None` gives it the player's own again. Nothing of it is shown or saved.
    pub fn hold(&mut self, key: &str, value: Option<&str>) {
        let given = |o: &Self| o.held.get(key).or_else(|| o.current.get(key)).cloned();
        let before = given(self);
        match value.filter(|v| self.def(key).is_some_and(|d| d.has_value(v))) {
            Some(v) => self.held.insert(key.to_string(), v.to_string()),
            None => self.held.remove(key),
        };
        self.changed |= given(self) != before;
    }

    /// The core shows or hides an option (`SET_CORE_OPTIONS_DISPLAY`).
    pub fn set_visible(&mut self, key: &str, visible: bool) {
        if let Some(o) = self.options.iter_mut().find(|o| o.key == key) {
            if o.visible != visible {
                o.visible = visible;
                self.dirty = true;
            }
        }
    }

    /// Back to recommended/curated/underlay defaults + the given saved values (the pause menu's Restore defaults or a
    /// reload after saving). Returns true when any value changed.
    pub fn reload(&mut self, saved: &[(String, String)]) -> bool {
        self.saved = unbound(&self.curation, saved);
        let mut any = false;
        let wanted: Vec<(String, String)> = self
            .options
            .iter()
            .map(|o| {
                let v = self
                    .saved
                    .get(&o.key)
                    .filter(|v| o.has_value(v))
                    .map(String::as_str)
                    .unwrap_or_else(|| self.effective_default(o));
                (o.key.clone(), v.to_string())
            })
            .collect();
        for (k, v) in wanted {
            any |= self.set(&k, &v);
        }
        any
    }

    /// True once after a value changed; this is the answer to `GET_VARIABLE_UPDATE`.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// True once after something the snapshot file shows has changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// What the menu shows: visible, not curated away, and with a real choice.
    pub fn snapshot(&self) -> (Vec<FileCategory>, Vec<FileOption>) {
        let options: Vec<FileOption> = self
            .options
            .iter()
            .filter(|o| o.visible && !o.hidden && o.values.len() > 1)
            .map(|o| FileOption {
                key: o.key.clone(),
                label: o.label.clone(),
                info: o.info.clone(),
                category: o.category.clone(),
                values: o.values.iter().map(|(value, label)| FileValue { value: value.clone(), label: label.clone() }).collect(),
                default: o.default.clone(),
                system_default: o.system_default.clone(),
                system_underlay: o.system_underlay,
                current: self.get(&o.key).unwrap_or(&o.default).to_string(),
            })
            .collect();
        let categories = self
            .categories
            .iter()
            .filter(|c| options.iter().any(|o| o.category.as_deref() == Some(&c.key)))
            .map(|c| FileCategory { key: c.key.clone(), label: c.label.clone(), info: c.info.clone() })
            .collect();
        (categories, options)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct FileValue {
    pub value: String,
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct FileCategory {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub info: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct FileOption {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub info: String,
    #[serde(default)]
    pub category: Option<String>,
    pub values: Vec<FileValue>,
    pub default: String,
    /// System/core default (Layers 0..3, without Layer 4 per-game profile) when a per-game profile overrides `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_default: Option<String>,
    /// True when Layer 1 RetroArch underlay applies at system scope (not covered by curation or device-tier defaults).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system_underlay: bool,
    pub current: String,
}

impl FileOption {
    pub fn label_of<'a>(&'a self, value: &'a str) -> &'a str {
        self.values.iter().find(|v| v.value == value).map_or(value, |v| v.label.as_str())
    }

    /// Default for every game of this console (Layers 0..3: core, curation, device tier), excluding any per-game profile.
    pub fn system_default(&self) -> &str {
        self.system_default.as_deref().unwrap_or(self.default.as_str())
    }

    /// True when `value` matches the default for the target scope (`console_scope`: every game of the console,
    /// otherwise this game only), without RetroArch underlay checks.
    pub fn is_default_for_scope(&self, value: &str, console_scope: bool) -> bool {
        if console_scope {
            value == self.system_default()
        } else {
            value == self.default
        }
    }
}

/// What pocket-core tells the pause menu about the running game: options and button names.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct CoreOptionsFile {
    pub core: String,
    /// The ROM this snapshot belongs to, so a file left by an earlier game is not mistaken for this one.
    pub rom: String,
    #[serde(default)]
    pub categories: Vec<FileCategory>,
    #[serde(default)]
    pub options: Vec<FileOption>,
    #[serde(default)]
    pub controls: ControlsFile,
    /// Visible options where RetroArch's underlay (`retroarch-core-options.cfg` / `<Core>.opt`) supplies a valid
    /// value different from `option.default`. Without an explicit saved `opt.<key>`, pocket-core would import
    /// that RetroArch value again on the next start instead of keeping `option.default`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retroarch_underlay: BTreeMap<String, String>,
    /// Player-friendly summary of the matched per-game compatibility/performance profile (`game_profiles`), when one
    /// applies to this game; drives the pause menu's "Tuned for this game" hint and "Reset to recommended" label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_summary: Option<String>,
}

/// A line of the pause menu's Emulator page: one of the core's categories (a page of its own) or an option. The page
/// is the same on Linux (`emu_menu::EmuMenu`, from pocket-core's snapshot) and in Android's player (from the core it
/// runs): `page_entries` and `page_rows` build it for both.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PageEntry {
    /// Index into the categories.
    Category(usize),
    /// Index into the options.
    Option(usize),
}

/// Footer note for options the core only reads when it starts.
pub const RESTART_NOTE: &str = "Takes effect the next time the game starts. Save it, then start the game again.";

/// mupen64plus-next's options it reads once, when the game starts, though none of their names says so: the `if (startup)`
/// block of `update_variables` (libretro/libretro.c), all of GLideN64's among them, with the N64's internal resolution.
const MUPEN64_AT_START: &[&str] = &[
    "169screensize", "43screensize", "aspect", "BackgroundMode", "BilinearMode", "CorrectTexrectCoords",
    "CountPerOp", "CountPerOpDenomPot", "cpucore", "DitheringPattern", "DitheringQuantization",
    "EnableCopyAuxToRDRAM", "EnableCopyColorFromRDRAM", "EnableCopyColorToRDRAM", "EnableCopyDepthToRDRAM",
    "EnableEnhancedHighResStorage", "EnableEnhancedTextureStorage", "EnableFBEmulation", "EnableFragmentDepthWrite",
    "EnableHiResAltCRC", "EnableHWLighting", "EnableInaccurateTextureCoordinates", "EnableLegacyBlending",
    "EnableLODEmulation", "EnableN64DepthCompare", "EnableNativeResFactor", "EnableNativeResTexrects",
    "EnableOverscan", "EnableShadersStorage", "EnableTexCoordBounds", "EnableTextureCache", "ForceDisableExtraMem",
    "FrameDuping", "Framerate", "FXAA", "GLideN64IniBehaviour", "HybridFilter", "IgnoreTLBExceptions",
    "MaxHiResTxVramLimit", "MaxTxCacheSize", "MultiSampling", "OverscanBottom", "OverscanLeft", "OverscanRight",
    "OverscanTop", "rdp-plugin", "RDRAMImageDitheringMode", "rsp-plugin", "ThreadedRenderer", "txCacheCompression",
    "txEnhancementMode", "txFilterIgnoreBG", "txFilterMode", "txHiresEnable", "txHiresFullAlphaChannel", "virefresh",
];

/// The option is read at the core's start only: the core says so ("(Restart)", "(Requires restart)"), or its source does.
pub fn needs_restart(key: &str, label: &str) -> bool {
    let l = label.to_ascii_lowercase();
    l.contains("(restart") || l.contains("(reload core") || l.contains("(requires restart") || l.contains("restart required")
        || key.strip_prefix("mupen64plus-").is_some_and(|k| MUPEN64_AT_START.contains(&k))
}

/// Lines of the Emulator page: at the top level (`cat` None) the categories, then the options that have none; inside a
/// category its options.
pub fn page_entries(categories: &[FileCategory], options: &[FileOption], cat: Option<usize>) -> Vec<PageEntry> {
    let in_cat = |o: &FileOption| match cat {
        Some(c) => categories.get(c).is_some_and(|c| o.category.as_deref() == Some(c.key.as_str())),
        None => o.category.is_none() || !categories.iter().any(|c| o.category.as_deref() == Some(c.key.as_str())),
    };
    let mut out: Vec<PageEntry> = if cat.is_none() { (0..categories.len()).map(PageEntry::Category).collect() } else { Vec::new() };
    out.extend(options.iter().enumerate().filter(|(_, o)| in_cat(o)).map(|(i, _)| PageEntry::Option(i)));
    out
}

/// The Emulator page's rows as (name, value, explanation): a category ends in ">", an option shows its value's label
/// (`current`: its value now) in a player's words (`make_plain`), and says when it needs a restart and that L1 and R1
/// skip through a long list.
/// `restart_note`: what is said about an option that needs a new start ([`RESTART_NOTE`], or that the game restarts by itself,
/// `core_reload::NOTE`).
pub fn page_rows(categories: &[FileCategory], options: &[FileOption], cat: Option<usize>, restart_note: &str, current: impl Fn(&FileOption) -> String) -> Vec<(String, String, String)> {
    page_entries(categories, options, cat)
        .into_iter()
        .map(|e| match e {
            PageEntry::Category(i) => {
                let c = &categories[i];
                (c.label.clone(), ">".into(), c.info.clone())
            }
            PageEntry::Option(i) => {
                let o = &options[i];
                let now = current(o);
                let mut plain = o.clone();
                make_plain(&mut plain);
                let mut desc = o.info.clone();
                if needs_restart(&o.key, &o.label) {
                    desc = format!("{desc}\n{restart_note}").trim().to_string();
                }
                if o.values.len() > LONG_LIST {
                    desc = format!("{desc}\nL1 and R1 skip five choices at a time.").trim().to_string();
                }
                let value = plain.label_of(&now).to_string();
                (plain.label, value, desc)
            }
        })
        .collect()
}

/// An option with more values than this: L1 and R1 skip `LONG_STEP` at a time.
pub const LONG_LIST: usize = 12;
pub const LONG_STEP: i32 = 5;

pub fn file_path(data_dir: &Path, system: &str) -> PathBuf {
    data_dir.join("core-options").join(format!("{system}.json"))
}

impl CoreOptionsFile {
    /// Written through a temporary file, so the menu never reads half a file.
    pub fn write(&self, path: &Path) -> bool {
        serde_json::to_vec_pretty(self).is_ok_and(|json| crate::fsutil::write_atomic(path, &json).is_ok())
    }

    /// The snapshot for `rom`, if pocket-core has written one for that very game.
    pub fn read(path: &Path, rom: &Path) -> Option<CoreOptionsFile> {
        let file: CoreOptionsFile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (file.rom == rom.to_string_lossy()).then_some(file)
    }

    /// Value pocket-core reloads for `option` when `opt.<key>` is absent from saved settings:
    /// RetroArch's underlay value when it is not overridden by curation or a game profile, else `option.default`
    /// (which already holds the recommended device-tier and game-profile default).
    pub fn effective_default<'a>(&'a self, option: &'a FileOption) -> &'a str {
        self.retroarch_underlay.get(&option.key).map_or(option.default.as_str(), String::as_str)
    }

    /// True when `value` matches the target scope's default and can be omitted from saved `opt.*` settings:
    /// - In console scope (`console_scope == true`), compares against `option.system_default()` (core + curation +
    ///   device-tier default, without this game's per-game profile), preserving explicit choices when a RetroArch
    ///   underlay applies at the system level.
    /// - In game scope (`console_scope == false`), compares against `option.default` (which includes any matched
    ///   per-game profile), preserving explicit choices when a RetroArch underlay applies to this game.
    pub fn is_scope_default(&self, option: &FileOption, value: &str, console_scope: bool) -> bool {
        if self.retroarch_underlay.contains_key(&option.key) {
            return false;
        }
        if console_scope {
            !option.system_underlay && value == option.system_default()
        } else {
            value == option.default
        }
    }
}

/// Options that change the pace the player keeps itself, with the value that leaves it alone. `scripts/game-profiles-gen.py`
/// reads the same table: no tier and no game's profile sets anything else.
const HOST_PACED: &str = include_str!("../assets/data/host-paced-options.tsv");

/// The key and neutral value of every row of the table.
pub fn host_paced() -> impl Iterator<Item = (&'static str, &'static str)> {
    HOST_PACED.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t'))
}

/// Keys pocket-core must not inherit from RetroArch's option files (`retroarch-core-options.cfg` /
/// `<Core>.opt`), even when they are not in `curation(core).defaults`: the ones of `host_paced`.
///
/// ROCKNIX's RK3566 `retroarch-core-options.cfg` sets `ppsspp_frameskip=1`, `ppsspp_auto_frameskip=enabled`,
/// `ppsspp_frameskip_type="Number of frames"` and `ppsspp_frame_duplication=disabled`. In PPSSPP's libretro core
/// (`Core/HLE/sceDisplay.cpp`), disabling frame duplication or enabling frameskip suppresses `duplicateFrames`,
/// while `libretro/libretro.cpp` never calls `g_frameTiming.PostSubmit()`, so 30 fps games run at 200% (up to
/// 400%) speed at 60 Hz. Deliberate pocket-ui defaults (such as `BRICK_PPSSPP`) and explicit saved `opt.*`
/// choices still apply.
pub fn retroarch_ignored(core: &str, key: &str) -> bool {
    key.strip_prefix(core).is_some_and(|rest| rest.starts_with('_')) && host_paced().any(|(k, _)| k == key)
}

/// Filters RetroArch options for `core` before placing them beneath saved settings: removes keys covered by
/// `curation(core).defaults` and keys rejected by `retroarch_ignored`.
pub fn filter_retroarch(core: &str, raw: Vec<(String, String)>) -> Vec<(String, String)> {
    let curated = curation(core).defaults;
    raw.into_iter()
        .filter(|(k, _)| !curated.iter().any(|(c, _)| c == k) && !retroarch_ignored(core, k))
        .collect()
}

/// 3D cores run with the options RetroArch's setup gave them (resolution factor, renderer, ...), the lowest layer:
/// curated defaults and ignored keys were already left out of `ra` (`filter_retroarch`), and this skips keys
/// already set in `above` (the user's saved values, the system's required options, pocket-ui rows).
pub fn retroarch_beneath(ra: &[(String, String)], above: &[(&str, &str)]) -> Vec<(String, String)> {
    ra.iter().filter(|(k, _)| !above.iter().any(|(a, _)| a == k)).cloned().collect()
}

/// Visible options where RetroArch's underlay (`ra_options`, last value wins like `OptionSet`) supplies a valid
/// value different from `option.default`.
pub fn retroarch_underlay(options: &[FileOption], ra_options: &[(String, String)]) -> BTreeMap<String, String> {
    let ra: HashMap<&str, &str> = ra_options.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    options
        .iter()
        .filter_map(|o| {
            let v = *ra.get(o.key.as_str())?;
            (v != o.default && o.values.iter().any(|fv| fv.value == v)).then(|| (o.key.clone(), v.to_string()))
        })
        .collect()
}

/// Saved choices under names a core has since given up, brought to its present ones (`game_settings::Files::read`, before
/// anything looks at them). arqGBA was armGBA (2.1.1 still is): every option `armgba_*` became `arq_gba_*`, with the same values but
/// one (Player 1's save folder was named after the core). A choice already under the new name stays; the old one goes, so
/// setting an option back to its default isn't undone by it.
pub fn rename_old_choices(values: &mut BTreeMap<String, String>) {
    const OLD: &str = "opt.armgba_";
    let old: Vec<String> = values.keys().filter(|k| k.starts_with(OLD)).cloned().collect();
    for key in old {
        let Some(mut value) = values.remove(&key) else { continue };
        let name = &key[OLD.len()..];
        if name == "player1_saves" && value == "armgba" {
            value = "arq_gba".into();
        }
        values.entry(format!("{KEY_PREFIX}arq_gba_{name}")).or_insert(value);
    }
}

/// `opt.<key>` entries of a settings map, as (key, value) pairs.
pub fn saved_from(values: &BTreeMap<String, String>) -> Vec<(String, String)> {
    values.iter().filter_map(|(k, v)| k.strip_prefix(KEY_PREFIX).map(|k| (k.to_string(), v.clone()))).collect()
}

#[cfg(test)]
mod tests {
    /// A choice under arqGBA's own option name is the later one: an older name beside it goes, and never replaces it.
    #[test]
    fn an_old_arqgba_choice_never_replaces_a_new_one() {
        let mut values = std::collections::BTreeMap::from([("opt.armgba_frame_skip".to_string(), "auto".to_string()), ("opt.arq_gba_frame_skip".to_string(), "1".to_string())]);
        super::rename_old_choices(&mut values);
        assert_eq!(values, std::collections::BTreeMap::from([("opt.arq_gba_frame_skip".to_string(), "1".to_string())]));
    }

    /// The one value arqGBA 2.6.1 renamed (its save folder's, the core's own name); the same word elsewhere stays.
    #[test]
    fn the_arqgba_value_named_after_the_core_is_renamed_with_it() {
        let mut values = std::collections::BTreeMap::from([("opt.armgba_player1_saves".to_string(), "armgba".to_string()), ("opt.armgba_other".to_string(), "armgba".to_string())]);
        super::rename_old_choices(&mut values);
        assert_eq!(values, std::collections::BTreeMap::from([("opt.arq_gba_player1_saves".to_string(), "arq_gba".to_string()), ("opt.arq_gba_other".to_string(), "armgba".to_string())]));
    }

    /// bsnes on Android, as declared at the pinned revision (android/cores.lock.json): every option a player sees has a
    /// plain name, in no emulator's words, and the others are not shown (Odin 2 Mini 13.11.: "PPU Deinterlace" and
    /// "PPU No sprite limit" in the player's Picture section).
    #[test]
    fn a_player_reads_the_snes_options_in_plain_words() {
        let declared = [("bsnes_aspect_ratio", "Aspect Ratio"), ("bsnes_blur_emulation", "Blur emulation"), ("bsnes_entropy", "Entropy (randomization)"),
            ("bsnes_hotfixes", "Hotfixes"), ("bsnes_cpu_overclock", "CPU Overclocking"), ("bsnes_cpu_fastmath", "CPU Fast Math"),
            ("bsnes_sa1_overclock", "SA1 Coprocessor Overclocking"), ("bsnes_sfx_overclock", "SuperFX Coprocessor Overclocking"),
            ("bsnes_ppu_fast", "PPU Fast mode"), ("bsnes_ppu_deinterlace", "PPU Deinterlace"), ("bsnes_ppu_no_sprite_limit", "PPU No sprite limit"),
            ("bsnes_ppu_no_vram_blocking", "PPU No VRAM blocking"), ("bsnes_ppu_show_overscan", "Show Overscan"), ("bsnes_mode7_scale", "HD Mode 7 Scale"),
            ("bsnes_mode7_perspective", "HD Mode 7 Perspective correction"), ("bsnes_mode7_supersample", "HD Mode 7 Supersampling"),
            ("bsnes_mode7_mosaic", "HD Mode 7 HD->SD Mosaic"), ("bsnes_dsp_fast", "DSP Fast mode"), ("bsnes_dsp_cubic", "DSP Cubic interpolation"),
            ("bsnes_dsp_echo_shadow", "DSP Echo shadow RAM"), ("bsnes_coprocessor_delayed_sync", "Coprocessor Delayed Sync"),
            ("bsnes_coprocessor_prefer_hle", "Coprocessor Prefer HLE"), ("bsnes_sgb_bios", "Preferred Super GameBoy BIOS (restart)"),
            ("bsnes_run_ahead_frames", "Amount of frames for run-ahead"), ("bsnes_touchscreen_lightgun", "Enable Touchscreen Lightgun"),
            ("bsnes_touchscreen_lightgun_superscope_reverse", "Super Scope Reverse Trigger Buttons")];
        let curation = android_curation("bsnes");
        let mut shown = Vec::new();
        for (key, label) in declared {
            if !curation.shows(key) {
                continue;
            }
            let mut option = FileOption { key: key.into(), label: label.into(),
                values: ["100", "120"].iter().map(|v| FileValue { value: (*v).into(), label: (*v).into() }).collect(), ..Default::default() };
            make_plain(&mut option);
            assert!(!insider_words(&option.label), "{key} shows as {:?}", option.label);
            assert_ne!(option.label, label, "{key} keeps the core's name");
            shown.push(option);
        }
        assert_eq!(shown.len(), 6, "{:?}", shown.iter().map(|o| &o.label).collect::<Vec<_>>());
        // Each in the open section a player looks in (emulator 13.11.: blur and both speeds fell into Advanced).
        let section = |key: &str| { let o = shown.iter().find(|o| o.key == key).unwrap(); player_section(&o.key, &o.label, false) };
        for (key, want) in [("bsnes_aspect_ratio", 0), ("bsnes_ppu_no_sprite_limit", 0), ("bsnes_ppu_show_overscan", 0), ("bsnes_blur_emulation", 0),
            ("bsnes_cpu_overclock", 3), ("bsnes_sfx_overclock", 3)] {
            assert_eq!(section(key), want, "{key}");
        }
        let speed = shown.iter().find(|o| o.key == "bsnes_cpu_overclock").unwrap();
        assert_eq!(speed.label_of("120"), "120%");
        assert!(!curation.shows("bsnes_ppu_deinterlace") && !curation.shows("bsnes_coprocessor_prefer_hle"));
    }
    /// The class: any core's option in its emulator's words goes to the closed Advanced group on Android; a player's
    /// words stay where a player looks.
    #[test]
    fn emulator_words_are_told_from_a_players_words() {
        for insider in ["PPU Deinterlace", "PPU No sprite limit", "DSP Cubic interpolation", "Coprocessor Prefer HLE", "CPU Overclocking",
            "GPU Hack: Skip frames", "Dynarec", "PSX BIOS", "SPU IRQ Always Enabled", "Enhanced Resolution (Speed Hack)"] {
            assert!(insider_words(insider), "{insider}");
        }
        for player in ["Color Correction", "Aspect ratio", "Less sprite flicker", "Show screen edges", "TV blur", "Interframe Blending",
            "GB Colorization", "Internal Palette", "Console speed (less slowdown)", "Super FX speed (Star Fox)", "3D resolution", "Screen layout", "Controller type", "Parallel port"] {
            assert!(!insider_words(player), "{player}");
        }
    }

    use super::*;
    use crate::testutil::TestDir;

    struct Strings(Vec<CString>);
    impl Strings {
        fn p(&mut self, s: &str) -> *const c_char {
            self.0.push(CString::new(s).unwrap());
            self.0.last().unwrap().as_ptr()
        }
    }

    fn values(s: &mut Strings, list: &[(&str, &str)]) -> [RawValue; MAX_VALUES] {
        let mut out: [RawValue; MAX_VALUES] = std::array::from_fn(|_| RawValue { value: std::ptr::null(), label: std::ptr::null() });
        for (i, (v, l)) in list.iter().enumerate() {
            out[i] = RawValue { value: s.p(v), label: if l.is_empty() { std::ptr::null() } else { s.p(l) } };
        }
        out
    }

    #[test]
    fn parses_the_old_variable_format() {
        let mut s = Strings(Vec::new());
        let table = [
            RawVariable { key: s.p("nes_palette"), value: s.p("Palette; consumer|ntsc|pal") },
            RawVariable { key: s.p("nes_clip"), value: s.p("Clip overscan; enabled|disabled") },
            RawVariable { key: std::ptr::null(), value: std::ptr::null() },
        ];
        let defs = unsafe { parse_variables(table.as_ptr()) };
        assert_eq!(defs.len(), 2);
        assert_eq!((defs[0].key.as_str(), defs[0].label.as_str(), defs[0].default.as_str()), ("nes_palette", "Palette", "consumer"));
        assert_eq!(defs[0].values.len(), 3);
        assert_eq!(defs[1].values[1].0, "disabled");
    }

    #[test]
    fn parses_v1_with_labels_default_and_missing_info() {
        let mut s = Strings(Vec::new());
        let table = [
            RawDefinition {
                key: s.p("gb_pal"),
                desc: s.p("GB palette"),
                info: s.p("Pick one.\nIt applies at once."),
                values: values(&mut s, &[("a", "Alpha"), ("b", ""), ("c", "Gamma")]),
                default_value: s.p("b"),
            },
            RawDefinition {
                key: std::ptr::null(),
                desc: std::ptr::null(),
                info: std::ptr::null(),
                values: values(&mut s, &[]),
                default_value: std::ptr::null(),
            },
        ];
        let defs = unsafe { parse_v1(table.as_ptr()) };
        assert_eq!(defs.len(), 1);
        let d = &defs[0];
        assert_eq!((d.label.as_str(), d.default.as_str()), ("GB palette", "b"));
        assert_eq!(d.values[1], ("b".to_string(), "b".to_string()), "a missing label falls back to the value");
        assert!(d.info.contains('\n'));
    }

    #[test]
    fn parses_v2_categories_and_uses_the_categorised_texts() {
        let mut s = Strings(Vec::new());
        let cats = [
            RawCategory { key: s.p("video"), desc: s.p("Video"), info: s.p("Picture options.") },
            RawCategory { key: std::ptr::null(), desc: std::ptr::null(), info: std::ptr::null() },
        ];
        let defs = [
            RawDefinitionV2 {
                key: s.p("color"),
                desc: s.p("Colour correction (video)"),
                desc_categorised: s.p("Colour correction"),
                info: s.p("Long info."),
                info_categorised: s.p("Short info."),
                category_key: s.p("video"),
                values: values(&mut s, &[("off", "Off"), ("on", "On")]),
                default_value: std::ptr::null(),
            },
            RawDefinitionV2 {
                key: s.p("loose"),
                desc: s.p("Loose option"),
                desc_categorised: s.p("Loose (cat)"),
                info: s.p("Info."),
                info_categorised: std::ptr::null(),
                category_key: s.p("no-such-category"),
                values: values(&mut s, &[("x", "X")]),
                default_value: std::ptr::null(),
            },
            RawDefinitionV2 {
                key: std::ptr::null(),
                desc: std::ptr::null(),
                desc_categorised: std::ptr::null(),
                info: std::ptr::null(),
                info_categorised: std::ptr::null(),
                category_key: std::ptr::null(),
                values: values(&mut s, &[]),
                default_value: std::ptr::null(),
            },
        ];
        let raw = RawV2 { categories: cats.as_ptr(), definitions: defs.as_ptr() };
        let (c, d) = unsafe { parse_v2(&raw) };
        assert_eq!(c.len(), 1);
        assert_eq!((d[0].label.as_str(), d[0].info.as_str(), d[0].category.as_deref()), ("Colour correction", "Short info.", Some("video")));
        assert_eq!(d[0].default, "off", "no default means the first value");
        assert_eq!((d[1].label.as_str(), d[1].category.clone()), ("Loose option", None), "an unknown category is no category");
    }

    fn def(key: &str, values: &[&str]) -> OptionDef {
        finish(key.into(), Some(key.into()), None, None, values.iter().map(|v| (v.to_string(), v.to_string())).collect(), None)
    }

    #[test]
    fn value_precedence_core_then_curated_then_saved() {
        let cur = Curation { defaults: &[("pal", "green"), ("sprites", "limited")], hidden: &["tech"], only: &[] };
        let mut o = OptionSet::new(cur, &[("pal".to_string(), "blue".to_string()), ("bogus".to_string(), "x".to_string())]);
        o.declare(vec![], vec![def("pal", &["grey", "green", "blue"]), def("sprites", &["off", "on"]), def("tech", &["a", "b"]), def("plain", &["1", "2"])]);
        assert_eq!(o.get("pal"), Some("blue"), "saved wins");
        assert_eq!(o.def("pal").unwrap().default, "green", "the menu's default is the curated one");
        assert_eq!(o.get("sprites"), Some("off"), "a curated value the core doesn't offer is ignored");
        assert_eq!(o.get("plain"), Some("1"));
        let (_, shown) = o.snapshot();
        assert!(shown.iter().all(|s| s.key != "tech"), "curated away");
        assert_eq!(o.get("tech"), Some("a"), "but still has a value");
    }

    /// PPSSPP's own lists at the Brick's pin (fa50bb19, libretro/libretro_core_options.h): the curated values must be ones it offers.
    fn ppsspp_defs() -> Vec<OptionDef> {
        vec![
            def("ppsspp_frameskip", &["disabled", "1", "2", "3", "4", "5", "6", "7", "8"]),
            def("ppsspp_frameskiptype", &["Number of frames", "Percent of FPS"]),
            def("ppsspp_auto_frameskip", &["disabled", "enabled"]),
            def("ppsspp_internal_resolution", &["480x272", "960x544", "1440x816"]),
            def("ppsspp_cpu_core", &["JIT", "IR JIT", "Interpreter"]),
            def("ppsspp_fast_memory", &["enabled", "disabled"]),
        ]
    }

    #[cfg(feature = "brick")]
    #[test]
    fn brick_psp_starts_with_frameskip_disabled_at_1x_on_the_jit_and_the_players_choice_wins() {
        let mut o = OptionSet::new(curation("ppsspp"), &[]);
        o.declare(vec![], ppsspp_defs());
        for (key, value) in [("ppsspp_frameskip", "disabled"), ("ppsspp_frameskiptype", "Number of frames"), ("ppsspp_auto_frameskip", "disabled"),
                             ("ppsspp_internal_resolution", "480x272"), ("ppsspp_cpu_core", "JIT"), ("ppsspp_fast_memory", "enabled")] {
            assert_eq!(o.get(key), Some(value), "{key}");
            assert_eq!(o.def(key).unwrap().default, value, "{key}: Restore defaults comes back here");
            assert!(o.snapshot().1.iter().any(|s| s.key == key), "{key} stays in Options › Emulator");
        }
        // Chosen in Options › Emulator (saved for the game or the console): that value, not ours.
        let saved = [("ppsspp_frameskip".to_string(), "1".to_string()), ("ppsspp_cpu_core".to_string(), "IR JIT".to_string())];
        let mut o = OptionSet::new(curation("ppsspp"), &saved);
        o.declare(vec![], ppsspp_defs());
        assert_eq!((o.get("ppsspp_frameskip"), o.get("ppsspp_cpu_core")), (Some("1"), Some("IR JIT")));
        assert_eq!(o.get("ppsspp_internal_resolution"), Some("480x272"));
    }

    /// Mupen64Plus-Next's own lists for the two curated keys (libretro/libretro_core_options.h, GLES 3 build).
    fn mupen64_defs() -> Vec<OptionDef> {
        let with = |key: &str, values: &[&str], default: &str| {
            finish(key.into(), Some(key.into()), None, None, values.iter().map(|v| (v.to_string(), v.to_string())).collect(), Some(default.into()))
        };
        vec![
            with("mupen64plus-EnableCopyColorToRDRAM", &["Off", "Sync", "Async", "TripleBuffer"], "Async"),
            with("mupen64plus-ThreadedRenderer", &["True", "False"], "False"),
            with("mupen64plus-EnableNativeResFactor", &["0", "1", "2", "3", "4", "5", "6", "7", "8"], "0"),
        ]
    }

    #[cfg(feature = "brick")]
    #[test]
    fn brick_n64_starts_without_the_copy_to_rdram_on_two_threads_at_its_own_resolution_and_the_players_choice_wins() {
        let mut o = OptionSet::new(curation("mupen64plus_next"), &[]);
        o.declare(vec![], mupen64_defs());
        for (key, value) in [("mupen64plus-EnableCopyColorToRDRAM", "Off"), ("mupen64plus-ThreadedRenderer", "True"), ("mupen64plus-EnableNativeResFactor", "1")] {
            assert_eq!(o.get(key), Some(value), "{key}");
            assert_eq!(o.def(key).unwrap().default, value, "{key}: Restore defaults comes back here");
            assert!(o.snapshot().1.iter().any(|s| s.key == key), "{key} stays in Options › Emulator");
        }
        // A game whose effect needs the copy: chosen in Options › Emulator, that value.
        let saved = [("mupen64plus-EnableCopyColorToRDRAM".to_string(), "Async".to_string())];
        let mut o = OptionSet::new(curation("mupen64plus_next"), &saved);
        o.declare(vec![], mupen64_defs());
        assert_eq!(o.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Async"));
        assert_eq!(o.get("mupen64plus-ThreadedRenderer"), Some("True"));
    }

    #[cfg(not(feature = "brick"))]
    #[test]
    fn n64_elsewhere_keeps_the_cores_own_copy_to_rdram() {
        let mut o = OptionSet::new(curation("mupen64plus_next"), &[]);
        o.declare(vec![], mupen64_defs());
        assert_eq!(o.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Async"));
        assert!(curation("mupen64plus_next").defaults.is_empty());
    }

    #[cfg(not(feature = "brick"))]
    #[test]
    fn psp_elsewhere_keeps_ppsspps_own_defaults() {
        let mut o = OptionSet::new(curation("ppsspp"), &[]);
        o.declare(vec![], ppsspp_defs());
        assert_eq!(o.get("ppsspp_frameskip"), Some("disabled"));
        assert_eq!(curation("ppsspp").defaults, [PPSSPP_GL], "only the renderer (`PPSSPP_GL`), none of the Brick's speed knobs");
        assert!(android_curation("ppsspp").defaults.is_empty());
    }

    /// PSP draws with OpenGL (ES) on every Linux handheld, the Brick card included (`PPSSPP_GL`); Android keeps the core's own
    /// "auto", which already gives GLES there (`android_curation`).
    #[test]
    fn psp_backend_is_opengl_on_linux_and_the_cores_own_on_android() {
        assert!(curation("ppsspp").defaults.contains(&PPSSPP_GL), "Linux, Brick card or not");
        assert!(!curation("ppsspp").shows("ppsspp_backend"));
        assert!(android_curation("ppsspp").defaults.iter().all(|(k, _)| *k != "ppsspp_backend"), "Android: unchanged");
        assert!(android_curation("ppsspp").shows("ppsspp_backend"), "Android: unchanged");
    }

    #[test]
    fn psp_vr_mode_is_offered_nowhere() {
        let every = [
            ("Linux", curation_for_profile("ppsspp", BrickCuration::Standard)),
            ("Brick", curation_for_profile("ppsspp", BrickCuration::PowerVr)),
            ("Smart Pro S", curation_for_profile("ppsspp", BrickCuration::SmartProS)),
            ("Android", android_curation("ppsspp")),
        ];
        for (name, curation) in every {
            let mut o = OptionSet::new(curation, &[]);
            o.declare(vec![], vec![def("ppsspp_vr_mode", &["Off", "Stereoscopic", "Immersive"]), def("ppsspp_backend", &["auto", "opengl", "vulkan"]), def("ppsspp_cpu_core", &["JIT", "IR JIT"])]);
            let shown: Vec<String> = o.snapshot().1.iter().map(|s| s.key.clone()).collect();
            assert!(!shown.iter().any(|k| k == "ppsspp_vr_mode"), "{name}: {shown:?}");
            assert!(shown.iter().any(|k| k == "ppsspp_cpu_core"), "{name}: the other rows stay");
            assert_eq!(shown.iter().any(|k| k == "ppsspp_backend"), name == "Android", "{name}: GLES or Vulkan is Android's choice");
            assert_eq!(o.get("ppsspp_vr_mode"), Some("Off"), "{name}");
        }
    }

    /// Options › Emulator used to show PPSSPP's Backend row, so a game or console can have `ppsspp_backend = vulkan` saved.
    /// On Linux that value must not come back, at the start or on a reload (Restore defaults, a
    /// changed setting): the PSP would draw in software. On Android a saved value still counts as before.
    #[test]
    fn a_psp_backend_saved_before_the_row_was_hidden_gives_way_to_opengl_on_linux() {
        let backend = || vec![def("ppsspp_backend", &["auto", "opengl", "vulkan"]), def("ppsspp_cpu_core", &["JIT", "IR JIT"])];
        let saved = [("ppsspp_backend".to_string(), "vulkan".to_string()), ("ppsspp_cpu_core".to_string(), "IR JIT".to_string())];
        let mut o = OptionSet::new(curation("ppsspp"), &saved);
        o.declare(vec![], backend());
        assert_eq!(o.get("ppsspp_backend"), Some("opengl"), "at the start");
        assert_eq!(o.get("ppsspp_cpu_core"), Some("IR JIT"), "every other saved choice still counts");
        o.reload(&saved);
        assert_eq!(o.get("ppsspp_backend"), Some("opengl"), "after a reload");
        let mut a = OptionSet::new(android_curation("ppsspp"), &saved);
        a.declare(vec![], backend());
        assert_eq!(a.get("ppsspp_backend"), Some("vulkan"), "Android: unchanged");
    }

    #[test]
    fn set_validates_and_flags_the_core() {
        let mut o = OptionSet::default();
        o.declare(vec![], vec![def("a", &["x", "y"])]);
        assert!(o.take_changed(), "declaring counts as a change: the core reads everything once");
        assert!(!o.take_changed());
        assert!(!o.set("a", "nope") && !o.set("missing", "x") && !o.set("a", "x"));
        assert!(!o.take_changed());
        assert!(o.set("a", "y"));
        assert!(o.take_changed() && !o.take_changed());
        assert_eq!(unsafe { CStr::from_ptr(o.get_c("a").unwrap()) }, c"y");
    }

    #[test]
    fn values_handed_to_the_core_outlive_changes() {
        let mut o = OptionSet::default();
        o.declare(vec![], vec![def("a", &["x", "y"])]);
        let x = o.get_c("a").unwrap();
        assert_eq!(o.get_c("a"), Some(x), "the same value is handed out once");
        o.set("a", "y");
        let y = o.get_c("a").unwrap();
        o.declare(vec![], vec![def("a", &["x", "y"])]);
        o.set("a", "x");
        assert_eq!(o.get_c("a"), Some(x), "back to a value handed out before: the same string");
        unsafe {
            assert_eq!((CStr::from_ptr(x), CStr::from_ptr(y)), (c"x", c"y"));
        }
    }

    #[test]
    fn redeclaring_keeps_chosen_values_and_visibility() {
        let mut o = OptionSet::default();
        o.declare(vec![], vec![def("a", &["x", "y"]), def("b", &["1", "2"])]);
        o.set("a", "y");
        o.set_visible("b", false);
        o.declare(vec![], vec![def("a", &["x", "y", "z"]), def("b", &["1", "2"])]);
        assert_eq!(o.get("a"), Some("y"));
        assert!(!o.def("b").unwrap().visible);
        let (_, shown) = o.snapshot();
        assert_eq!(shown.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["a"], "hidden options stay out of the menu");
    }

    #[test]
    fn reload_goes_back_to_defaults_plus_saved() {
        let mut o = OptionSet::default();
        o.declare(vec![], vec![def("a", &["x", "y"]), def("b", &["1", "2", "3"])]);
        o.set("a", "y");
        o.set("b", "3");
        o.take_changed();
        assert!(o.reload(&[("b".to_string(), "2".to_string())]));
        assert_eq!((o.get("a"), o.get("b")), (Some("x"), Some("2")));
        assert!(o.take_changed());
        assert!(!o.reload(&[("b".to_string(), "2".to_string())]), "nothing left to change");
    }

    #[test]
    fn single_value_options_and_empty_categories_are_not_shown() {
        let mut o = OptionSet::default();
        let mut one = def("one", &["only"]);
        one.category = Some("cat".into());
        let mut two = def("two", &["a", "b"]);
        two.category = Some("other".into());
        o.declare(
            vec![
                Category { key: "cat".into(), label: "Cat".into(), info: String::new() },
                Category { key: "other".into(), label: "Other".into(), info: String::new() },
            ],
            vec![one, two],
        );
        let (cats, opts) = o.snapshot();
        assert_eq!((cats.len(), opts.len()), (1, 1));
        assert_eq!(cats[0].key, "other");
    }

    #[test]
    fn file_roundtrip_and_rom_check() {
        let dir = TestDir::new("coreopts");
        let path = file_path(&dir, "gbc");
        let file = CoreOptionsFile {
            core: "Gambatte".into(),
            rom: "/roms/gbc/a.gbc".into(),
            categories: vec![],
            options: vec![FileOption {
                key: "k".into(),
                label: "K".into(),
                values: vec![FileValue { value: "v".into(), label: "V".into() }],
                default: "v".into(),
                current: "v".into(),
                ..Default::default()
            }],
            controls: Default::default(),
            retroarch_underlay: Default::default(),
            profile_summary: None,
        };
        assert!(file.write(&path));
        assert_eq!(CoreOptionsFile::read(&path, Path::new("/roms/gbc/a.gbc")), Some(file));
        assert_eq!(CoreOptionsFile::read(&path, Path::new("/roms/gbc/b.gbc")), None, "another game's snapshot is ignored");
    }

    #[test]
    fn saved_keys_are_picked_out_by_prefix() {
        let mut m = BTreeMap::new();
        m.insert("opt.gambatte_x".to_string(), "1".to_string());
        m.insert("scaling".to_string(), "native".to_string());
        m.insert("ctl.a".to_string(), "b".to_string());
        assert_eq!(saved_from(&m), vec![("gambatte_x".to_string(), "1".to_string())]);
    }

    #[test]
    fn game_defaults_preserve_user_choice_and_match_filename_variants() {
        let mut options = vec![("ppsspp_skip_gpu_readbacks", "disabled")];
        add_game_defaults(&mut options, "ppsspp", Path::new("Wild Arms XF.iso"));
        assert_eq!(options, vec![("ppsspp_skip_gpu_readbacks", "disabled")]);
        for name in ["Wild_ARMs_XF.chd", "WildARMs XF.iso", "ULUS-10339.iso", "ULES_01085.cso", "UCAS40161.iso", "Wild Arms - Crossfire.iso",
            "Crisis_Core_Final_Fantasy_VII.iso", "ULES-01046.iso", "ULJM05275.iso", "game [ULUS-10339].iso"] {
            assert_eq!(game_defaults("ppsspp", Path::new(name)).len(), 1, "{name}");
        }
        for name in ["ULUS103390.iso", "NotWild Arms XF.iso", "Crisis Coreish.iso", "EBOOT.PBP"] {
            assert!(game_defaults("ppsspp", Path::new(name)).is_empty(), "{name}");
        }
    }

    #[test]
    fn known_hanging_psp_games_skip_read_backs_and_others_do_not() {
        let wa = game_defaults("ppsspp", Path::new("/storage/roms/psp/Wild Arms XF (USA).chd"));
        assert_eq!(wa, vec![("ppsspp_skip_gpu_readbacks", "enabled")]);
        assert_eq!(game_defaults("ppsspp", Path::new("/storage/roms/psp/Crisis Core - Final Fantasy VII (USA).chd")).len(), 1);
        assert!(game_defaults("ppsspp", Path::new("/storage/roms/psp/Valkyria Chronicles II (USA).chd")).is_empty());
        assert!(game_defaults("flycast", Path::new("/storage/roms/psp/Wild Arms XF (USA).chd")).is_empty());
        assert!(crate::game_profiles::PROFILES.iter().all(|p| !p.why.is_empty() && !p.summary.is_empty()));
    }

    #[test]
    fn curation_hides_by_name_prefix_or_whitelist() {
        let c = Curation { defaults: &[], hidden: &["x_vol_*", "x_one"], only: &[] };
        assert!(c.shows("x_other") && !c.shows("x_vol_3") && !c.shows("x_one") && c.shows("x_one_more"));
        let c = Curation { defaults: &[], hidden: &["x_bad"], only: &["x_good*", "x_bad"] };
        assert!(c.shows("x_good_1") && !c.shows("x_bad") && !c.shows("x_none"));
    }

    #[test]
    fn every_curated_default_names_a_real_looking_key() {
        // A typo in the table would silently do nothing: keys start with their core's prefix.
        for (core, prefix) in [
            ("gambatte", "gambatte_"),
            ("mgba", "mgba_"),
            ("armgba", "arq_gba_"),
            ("gba_ds", "gbads_"),
            ("nestopia", "nestopia_"),
            ("snes9x", "snes9x_"),
            ("genesis_plus_gx", "genesis_plus_gx_"),
            ("beetle_pce_fast", "pce_fast_"),
            ("pcsx_rearmed", "pcsx_rearmed_"),
            ("picodrive", "picodrive_"),
        ] {
            let c = curation(core);
            for (k, v) in c.defaults {
                assert!(k.starts_with(prefix) && !v.is_empty(), "{core}: {k}");
            }
            for k in c.hidden.iter().chain(c.only) {
                assert!(k.starts_with(prefix), "{core}: {k}");
            }
        }
    }

    /// DSperate's 3D resolution is never an Emulator-page row: Options → Picture → Resolution sets it at the start where the
    /// handheld has the GPU raster (`render_scale`), and elsewhere it stays the software renderer's 1x.
    #[test]
    fn dsperate_resolution_is_not_an_emulator_page_row() {
        let mut o = OptionSet::new(curation("dsperate"), &[]);
        o.declare(vec![], vec![def("dsperate_gpu3d_scale", &["1", "2", "3", "4"]), def("dsperate_solar", &["5", "0"])]);
        let rows: Vec<String> = o.snapshot().1.iter().map(|s| s.key.clone()).collect();
        assert!(!rows.iter().any(|k| k == "dsperate_gpu3d_scale"), "{rows:?}");
        assert!(rows.iter().any(|k| k == "dsperate_solar"), "{rows:?}");
        assert_eq!(o.get("dsperate_gpu3d_scale"), Some("1"), "nothing chosen: the core's own 1x");
    }

    /// melonDS DS's renderer and its resolution are not on the Emulator page: a switch mid-game asks for a GL context pocket-core
    /// doesn't make then, and OpenGL at 2x drew broken 3D textures on the Mini V2 (07.12.2026). Its other options stay, and a
    /// value saved there before still reaches the core.
    #[test]
    fn ds_mic_uses_the_built_in_blow_sample_even_after_reload() {
        let saved = [("melonds_mic_input".into(), "microphone".into()), ("melonds_mic_input_active".into(), "always".into())];
        for profile in [curation("melondsds"), android_curation("melondsds")] {
            let mut o = OptionSet::new(profile, &saved);
            o.declare(vec![], vec![
                def("melonds_mic_input", &["silence", "blow", "microphone"]),
                def("melonds_mic_input_active", &["toggle", "hold", "always"]),
            ]);
            for _ in 0..2 {
                assert_eq!(o.get("melonds_mic_input"), Some("blow"));
                assert_eq!(o.get("melonds_mic_input_active"), Some("hold"));
                o.reload(&saved);
            }
        }
    }

    #[test]
    fn melonds_renderer_is_not_an_emulator_page_row() {
        let defs = || vec![
            def("melonds_render_mode", &["software", "opengl", "compute"]),
            def("melonds_opengl_resolution", &["1", "2", "3", "4", "5", "6", "7", "8"]),
            def("melonds_screen_gap", &["0", "1", "2"]),
        ];
        let saved = [("melonds_render_mode".to_string(), "opengl".to_string())];
        let mut o = OptionSet::new(curation("melondsds"), &saved);
        o.declare(vec![], defs());
        let rows: Vec<String> = o.snapshot().1.iter().map(|s| s.key.clone()).collect();
        assert!(!rows.iter().any(|k| k == "melonds_render_mode" || k == "melonds_opengl_resolution"), "{rows:?}");
        assert!(rows.iter().any(|k| k == "melonds_screen_gap"), "{rows:?}");
        assert_eq!(o.get("melonds_render_mode"), Some("opengl"), "hidden, not dropped");
    }

    #[test]
    fn android_sega_current_flycast_gets_its_vmu_and_adaptive_timing() {
        // Real names and values from the pinned Flycast libretro option table. It still
        // uses the historical reicast namespace; a profile with only flycast keys is ignored.
        let mut options = OptionSet::new(android_curation("flycast"), &[]);
        options.declare(vec![], vec![
            def("reicast_per_content_vmus", &["disabled", "VMU A1", "All VMUs"]),
            def("reicast_detect_vsync_swap_interval", &["disabled", "enabled"]),
        ]);
        assert_eq!(options.get("reicast_per_content_vmus"), Some("VMU A1"), "the VMU must belong to this game");
        assert_eq!(options.get("reicast_detect_vsync_swap_interval"), Some("enabled"), "a 30-Hz game must not run at twice its audio rate");
        let mut chosen = OptionSet::new(android_curation("flycast"), &[("reicast_detect_vsync_swap_interval".into(), "disabled".into())]);
        chosen.declare(vec![], vec![def("reicast_detect_vsync_swap_interval", &["disabled", "enabled"])]);
        assert_eq!(chosen.get("reicast_detect_vsync_swap_interval"), Some("disabled"), "an unlocked game's explicit choice still wins");
    }

    #[test]
    fn android_n64_runs_the_threaded_renderer_as_linux_does() {
        // Real name and values from Mupen64Plus-Next's option table; the core's own default is "False".
        let declare = |o: &mut OptionSet| o.declare(vec![], vec![finish("mupen64plus-ThreadedRenderer".into(), Some("Threaded Renderer".into()), None, None,
            vec![("True".into(), "Enabled".into()), ("False".into(), "Disabled".into())], Some("False".into()))]);
        let id = core_id(Path::new("/data/app/x/lib/arm64/libmupen64plus_next_libretro.so"));
        let mut android = OptionSet::new(android_curation(&id), &[]);
        declare(&mut android);
        assert_eq!(android.get("mupen64plus-ThreadedRenderer"), Some("True"), "Android's N64 must not emulate and render on the player's one thread");
        let mut chosen = OptionSet::new(android_curation(&id), &[("mupen64plus-ThreadedRenderer".into(), "False".into())]);
        declare(&mut chosen);
        assert_eq!(chosen.get("mupen64plus-ThreadedRenderer"), Some("False"), "a player's own choice still wins");
    }

    #[test]
    fn android_sega_saturn_has_only_the_frontend_clock() {
        let mut options = OptionSet::new(android_curation("yabasanshiro"), &[]);
        options.declare(vec![], vec![def("yabasanshiro_frameskip", &["enabled", "disabled"])]);
        assert_eq!(options.get("yabasanshiro_frameskip"), Some("disabled"), "the core's busy wait must not batch several pictures into one Android presentation");
        let mut linux = OptionSet::new(curation("yabasanshiro"), &[]);
        linux.declare(vec![], vec![def("yabasanshiro_frameskip", &["enabled", "disabled"])]);
        assert_eq!(linux.get("yabasanshiro_frameskip"), Some("enabled"), "this Android correction does not change Linux's existing setup");
    }

    #[test]
    fn android_flycast_library_keeps_the_linux_vmu_defaults() {
        for core in ["flycast", "mgba", "gambatte", "pcsx_rearmed"] {
            let android = core_id(Path::new(&format!("/app/lib/arm64/lib{core}_libretro.so")));
            let linux = core_id(Path::new(&format!("/usr/lib/libretro/{core}_libretro.so")));
            assert_eq!(android, linux, "a library prefix must not discard the player's curated settings");
            assert_eq!(curation(&android).defaults, curation(&linux).defaults);
        }
        assert!(curation(&core_id(Path::new("libflycast_libretro.so"))).defaults.contains(&("flycast_per_content_vmus", "VMU A1")));
    }

    #[test]
    fn core_id_strips_the_libretro_suffix() {
        assert_eq!(core_id(Path::new("/usr/lib/libretro/mgba_libretro.so")), "mgba");
        assert_eq!(core_id(Path::new("/x/custom.so")), "custom");
    }

    #[test]
    fn android_curation_sets_picodrive_4_3_aspect_and_curates_mednafen_pce_fast() {
        let mut pico = OptionSet::new(android_curation("picodrive"), &[]);
        pico.declare(vec![], vec![
            def("picodrive_aspect", &["PAR", "4/3", "CRT"]),
            def("picodrive_sprlim", &["disabled", "enabled"]),
        ]);
        assert_eq!(pico.get("picodrive_aspect"), Some("4/3"), "32X on Android must default to 4:3 aspect");
        assert_eq!(pico.get("picodrive_sprlim"), Some("enabled"));
        let mut override_pico = OptionSet::new(android_curation("picodrive"), &[("picodrive_aspect".into(), "PAR".into())]);
        override_pico.declare(vec![], vec![def("picodrive_aspect", &["PAR", "4/3", "CRT"])]);
        assert_eq!(override_pico.get("picodrive_aspect"), Some("PAR"), "explicit user choice overrides default");

        let mut pce = OptionSet::new(android_curation("mednafen_pce_fast"), &[]);
        pce.declare(vec![], vec![
            def("pce_fast_nospritelimit", &["disabled", "enabled"]),
            def("pce_fast_cdbios", &["System Card 3", "System Card 2", "System Card 1", "Games Express"]),
            def("pce_fast_ocmultiplier", &["1", "2"]),
        ]);
        assert_eq!(pce.get("pce_fast_nospritelimit"), Some("enabled"));
        assert!(android_curation("mednafen_pce_fast").shows("pce_fast_cdbios"));
        assert!(!android_curation("mednafen_pce_fast").shows("pce_fast_ocmultiplier"));
    }

    /// Full 7-layer precedence test and regression guard for legacy bugs #1 and #2:
    /// 0: Core default < 1: RetroArch underlay < 2: Core curation < 3: DeviceTier default
    /// < 4: Game profile (= recommended) < 5: Explicit pocket-ui comfort row < 6: Manual user opt.*
    /// (with BINDING keys still protected).
    #[test]
    fn seven_layer_precedence_beats_retroarch_underlay_and_survives_restore_defaults() {
        let with = |key: &str, values: &[&str], default: &str| {
            finish(
                key.into(),
                Some(key.into()),
                None,
                None,
                values.iter().map(|v| (v.to_string(), v.to_string())).collect(),
                Some(default.into()),
            )
        };
        let n64_defs = || {
            vec![
                with("mupen64plus-rdp-plugin", &["gliden64", "parallel"], "gliden64"),
                with("mupen64plus-ThreadedRenderer", &["False", "True"], "False"),
                with("mupen64plus-EnableFBEmulation", &["False", "True"], "False"),
                with("mupen64plus-EnableCopyColorToRDRAM", &["Off", "Sync", "Async", "TripleBuffer"], "Async"),
                with("mupen64plus-EnableCopyAuxToRDRAM", &["False", "True"], "False"),
                with("mupen64plus-EnableCopyDepthToRDRAM", &["Off", "Software", "FromMem"], "Software"),
                with("mupen64plus-EnableNativeResFactor", &["0", "1", "2", "3", "4"], "0"),
                with("mupen64plus-BilinearMode", &["standard", "3point"], "standard"),
            ]
        };

        // Resolve Pokemon Snap on Low tier (no Vulkan ParaLLEl-RDP):
        // Layer 3 (Low tier): CopyColor=Off, CopyDepth=Off, NativeResFactor=1, ThreadedRenderer=True.
        // Layer 4 (Pokemon Snap): CopyColor=Sync, CopyAux=True, CopyDepth=Software, EnableFBEmulation=True.
        let snap_id = crate::game_profiles::RomIdentity {
            game_code: Some("NPFE".into()),
            game_code_base: Some("NPF".into()),
            internal_name: Some("POKEMON SNAP".into()),
            file_stem: "Pokemon Snap (USA)".into(),
            ..Default::default()
        };
        let resolved = crate::game_profiles::resolve(
            "n64",
            "mupen64plus_next",
            &snap_id,
            crate::device_tier::DeviceTier::Low,
            crate::game_profiles::Capabilities::default(),
        );
        // Layer 1 (RetroArch underlay): tries to force CopyColor=Off (must LOSE to Layer 4 "Sync"!)
        // and sets BilinearMode=3point (not covered by curation/profile, so Layer 1 WINS over Layer 0!).
        let underlay = vec![
            ("mupen64plus-EnableCopyColorToRDRAM".into(), "Off".into()),
            ("mupen64plus-BilinearMode".into(), "3point".into()),
        ];

        // Case A: No user overrides -> Layer 4 beats Layer 3, Layer 3 beats Layer 2/1/0, Layer 1 beats Layer 0.
        let layers = OptionLayers {
            underlay: underlay.clone(),
            recommended: resolved.tier_owned_pairs(),
            game_profile: resolved.game_owned_pairs(),
            saved: Vec::new(),
        };
        let mut o = OptionSet::with_layers(curation("mupen64plus_next"), &layers);
        o.declare(vec![], n64_defs());
        assert_eq!(o.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Sync"), "Layer 4 game profile must beat RetroArch underlay Off and Low tier Off");
        assert_eq!(o.def("mupen64plus-EnableCopyColorToRDRAM").unwrap().default, "Sync", "recommended becomes OptionDef.default");
        assert_eq!(o.def("mupen64plus-EnableCopyColorToRDRAM").unwrap().system_default.as_deref(), Some("Off"), "Layer 3 Low tier default is preserved as system_default");
        assert_eq!(o.get("mupen64plus-EnableNativeResFactor"), Some("1"), "Layer 3 Low tier default applies where Layer 4 leaves it unset");
        assert_eq!(o.get("mupen64plus-BilinearMode"), Some("3point"), "Layer 1 RetroArch underlay still applies when not covered by curation or profile");
        assert_eq!(o.def("mupen64plus-BilinearMode").unwrap().default, "standard");

        // Active underlay in CoreOptionsFile must NOT include keys owned by Layer 3/4, so emu_menu never
        // freezes or misreports them, while preserving BilinearMode=3point.
        let (_, visible) = o.snapshot();
        let active_ra = o.active_underlay(&visible);
        assert!(!active_ra.contains_key("mupen64plus-EnableCopyColorToRDRAM"), "profiled key excluded from retroarch_underlay");
        assert_eq!(active_ra.get("mupen64plus-BilinearMode").map(String::as_str), Some("3point"));

        // Case B: Manual user opt.* (Layer 6) ALWAYS wins over Layer 4, even when set back to raw core default "Async" or "Off".
        let layers_user = OptionLayers {
            underlay: underlay.clone(),
            recommended: resolved.tier_owned_pairs(),
            game_profile: resolved.game_owned_pairs(),
            saved: vec![("mupen64plus-EnableCopyColorToRDRAM".into(), "Off".into())],
        };
        let mut user_o = OptionSet::with_layers(curation("mupen64plus_next"), &layers_user);
        user_o.declare(vec![], n64_defs());
        assert_eq!(user_o.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Off"), "manual user override always wins");
        assert_eq!(user_o.def("mupen64plus-EnableCopyColorToRDRAM").unwrap().default, "Sync", "recommended default stays Sync");

        // Case C: Restore defaults (`reload(&[])`) restores Layer 4 ("Sync"), Layer 3 ("1"), and Layer 1 ("3point")!
        assert!(user_o.reload(&[]), "reload after clearing saved opt.* changes back to recommended");
        assert_eq!(user_o.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Sync"), "Restore defaults returns to game profile, not core default or RetroArch Off");
        assert_eq!(user_o.get("mupen64plus-EnableNativeResFactor"), Some("1"), "Restore defaults keeps Low tier 1x");
        assert_eq!(user_o.get("mupen64plus-BilinearMode"), Some("3point"), "Restore defaults keeps uncovered RetroArch underlay");
    }

    /// Guard that BINDING crash-protection keys (Linux ppsspp_backend=opengl) cannot be overridden by underlay,
    /// recommended profiles, or saved user options.
    #[test]
    fn binding_curation_keys_cannot_be_overridden_by_recommended_or_underlay() {
        let layers = OptionLayers {
            underlay: vec![("ppsspp_backend".into(), "vulkan".into())],
            recommended: vec![("ppsspp_backend".into(), "vulkan".into())],
            game_profile: vec![
                ("ppsspp_backend".into(), "vulkan".into()),
                ("ppsspp_skip_gpu_readbacks".into(), "enabled".into()),
            ],
            saved: vec![("ppsspp_backend".into(), "vulkan".into())],
        };
        let mut o = OptionSet::with_layers(curation("ppsspp"), &layers);
        o.declare(
            vec![],
            vec![
                def("ppsspp_backend", &["auto", "opengl", "vulkan"]),
                def("ppsspp_skip_gpu_readbacks", &["disabled", "enabled"]),
            ],
        );
        assert_eq!(o.get("ppsspp_backend"), Some("opengl"), "Linux PPSSPP backend stays bound to opengl");
        assert_eq!(o.get("ppsspp_skip_gpu_readbacks"), Some("enabled"), "non-binding recommended profile applies");
        o.reload(&[]);
        assert_eq!(o.get("ppsspp_backend"), Some("opengl"));
        assert_eq!(o.get("ppsspp_skip_gpu_readbacks"), Some("enabled"), "Restore defaults keeps Wild Arms XF / Crisis Core fix");
    }

    #[test]
    fn handheld_profile_sets_8_7_defaults_on_square_and_classic_and_yields_to_user_override() {
        use crate::handheld_profile::HandheldCaps;

        let rotate = HandheldCaps::from_android("Anbernic", "RG Rotate", "rgrotate", (720, 720));
        let classic = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic", "rp_classic", (1240, 1080));
        let classic6 = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic 6", "", (1240, 1080));
        let duo = HandheldCaps::from_android("Retroid", "Retroid Pocket Duo", "", (1920, 1080));
        let unknown = HandheldCaps::from_android("Google", "Pixel 9", "", (2424, 1080));

        let cases: &[(&str, &str, &[&str], &str, &str)] = &[
            ("nestopia", "nestopia_aspect", &["auto", "ntsc", "pal", "4:3", "uncorrected"], "uncorrected", "4:3"),
            ("snes9x", "snes9x_aspect", &["4:3", "uncorrected", "auto", "ntsc", "pal"], "uncorrected", "4:3"),
            ("bsnes", "bsnes_aspect_ratio", &["Auto", "4:3", "8:7", "1:1", "NTSC", "PAL"], "8:7", "4:3"),
            ("mednafen_pce_fast", "pce_aspect_ratio", &["auto", "6:5", "4:3", "uncorrected"], "uncorrected", "4:3"),
            ("beetle_pce_fast", "pce_fast_aspect_ratio", &["auto", "6:5", "4:3", "uncorrected"], "uncorrected", "4:3"),
        ];

        for (core, key, values, want_8_7, user_choice) in cases {
            for (label, caps) in [("RG Rotate", rotate), ("Retroid Classic", classic), ("Retroid Classic 6", classic6)] {
                let mut opts = OptionSet::new(android_curation(core), &[]).with_profile_defaults(caps.core_option_defaults(core));
                opts.declare(vec![], vec![def(key, values)]);
                assert_eq!(opts.get(key), Some(*want_8_7), "{label} {core} {key} default");
                assert_eq!(opts.def(key).unwrap().default, *want_8_7, "{label} {core} effective default reflects profile");
                assert!(opts.has_any_option(crate::handheld_profile::ASPECT_OPTION_KEYS));
                assert!(!opts.has_any_saved(crate::handheld_profile::ASPECT_OPTION_KEYS));

                // Explicit user override (even back to 4:3) always beats the profile default and persists distinct from default.
                let mut overridden = OptionSet::new(android_curation(core), &[(key.to_string(), user_choice.to_string())])
                    .with_profile_defaults(caps.core_option_defaults(core));
                overridden.declare(vec![], vec![def(key, values)]);
                assert_eq!(overridden.get(key), Some(*user_choice), "{label} {core} user override wins");
                assert_ne!(overridden.def(key).unwrap().default, *user_choice, "override stays saved rather than stripped as default");
                assert!(overridden.has_any_saved(crate::handheld_profile::ASPECT_OPTION_KEYS));

                // Restore defaults returns to the handheld's 8:7 default.
                assert!(overridden.reload(&[]));
                assert_eq!(overridden.get(key), Some(*want_8_7), "{label} {core} Restore defaults restores 8:7");
            }

            // Standard and dual-screen widescreen handhelds keep the core's own default untouched.
            for (label, caps) in [("Retroid Duo", duo), ("Unknown", unknown)] {
                let mut opts = OptionSet::new(android_curation(core), &[]).with_profile_defaults(caps.core_option_defaults(core));
                opts.declare(vec![], vec![def(key, values)]);
                assert_eq!(opts.get(key), Some(values[0]), "{label} {core} keeps core default");
            }
        }

        // 6-button handheld defaults PicoDrive to 6 button pad while respecting explicit 3-button override.
        let mut pico6 = OptionSet::new(curation("picodrive"), &[]).with_profile_defaults(classic6.core_option_defaults("picodrive"));
        pico6.declare(vec![], vec![def("picodrive_input1", &["3 button pad", "6 button pad"])]);
        assert_eq!(pico6.get("picodrive_input1"), Some("6 button pad"));
        let mut pico6_user = OptionSet::new(curation("picodrive"), &[("picodrive_input1".into(), "3 button pad".into())])
            .with_profile_defaults(classic6.core_option_defaults("picodrive"));
        pico6_user.declare(vec![], vec![def("picodrive_input1", &["3 button pad", "6 button pad"])]);
        assert_eq!(pico6_user.get("picodrive_input1"), Some("3 button pad"), "user override beats 6-button profile default");

        let mut pico_std = OptionSet::new(curation("picodrive"), &[]).with_profile_defaults(unknown.core_option_defaults("picodrive"));
        pico_std.declare(vec![], vec![def("picodrive_input1", &["3 button pad", "6 button pad"])]);
        assert_eq!(pico_std.get("picodrive_input1"), Some("3 button pad"), "unknown handheld keeps core default");
    }

    #[test]
    fn nodosumi_and_brick_flycast_curations_apply_fast_powervr_defaults() {
        let mut n = OptionSet::new(curation("nodosumi"), &[]);
        n.declare(
            vec![],
            vec![
                def("nodosumi_region", &["japan", "usa", "europe"]),
                def("nodosumi_internal_resolution", &["1280x960", "640x480", "320x240"]),
                def("nodosumi_rtt_upscale", &["2x", "1x"]),
                def("nodosumi_accurate_depth", &["enabled", "disabled"]),
                def("nodosumi_bios", &["enabled", "disabled"]),
                def("nodosumi_stats", &["enabled", "disabled"]),
            ],
        );
        assert_eq!(n.get("nodosumi_internal_resolution"), Some("640x480"));
        assert_eq!(n.get("nodosumi_rtt_upscale"), Some("1x"));
        assert_eq!(n.get("nodosumi_accurate_depth"), Some("disabled"));
        assert_eq!(n.get("nodosumi_bios"), Some("disabled"));
        assert_eq!(n.get("nodosumi_stats"), Some("disabled"));
        let (_, visible) = n.snapshot();
        let keys: Vec<&str> = visible.iter().map(|s| s.key.as_str()).collect();
        assert!(keys.contains(&"nodosumi_internal_resolution") && keys.contains(&"nodosumi_accurate_depth"), "{keys:?}");
        assert!(!keys.contains(&"nodosumi_bios") && !keys.contains(&"nodosumi_stats"), "debug/bios switches stay hidden: {keys:?}");

        let mut f = OptionSet::new(curation("flycast"), &[]);
        f.declare(
            vec![],
            vec![
                def("flycast_per_content_vmus", &["disabled", "VMU A1"]),
                def("flycast_internal_resolution", &["1280x960", "640x480"]),
                def("flycast_threaded_rendering", &["disabled", "enabled"]),
                def("flycast_alpha_sorting", &["per-pixel (accurate)", "per-triangle (normal)"]),
                def("flycast_anisotropic_filtering", &["4", "off"]),
                def("flycast_mipmapping", &["enabled", "disabled"]),
            ],
        );
        assert_eq!(f.get("flycast_per_content_vmus"), Some("VMU A1"));
        #[cfg(feature = "brick")]
        {
            assert_eq!(f.get("flycast_internal_resolution"), Some("640x480"));
            assert_eq!(f.get("flycast_threaded_rendering"), Some("enabled"));
            assert_eq!(f.get("flycast_alpha_sorting"), Some("per-triangle (normal)"));
            assert_eq!(f.get("flycast_anisotropic_filtering"), Some("off"));
            assert_eq!(f.get("flycast_mipmapping"), Some("disabled"));
        }
        // Standard Linux, PowerVR GE8300, and Mali-G57 (Smart Pro S) stay cleanly separated.
        assert_eq!(curation_for_profile("flycast", BrickCuration::Standard).defaults, &[("flycast_per_content_vmus", "VMU A1")]);
        assert_eq!(curation_for_profile("ppsspp", BrickCuration::Standard).defaults, &[PPSSPP_GL]);
        assert!(curation_for_profile("mupen64plus_next", BrickCuration::Standard).defaults.is_empty());
        assert_eq!(curation_for_profile("flycast", BrickCuration::PowerVr).defaults, BRICK_FLYCAST);
        assert_eq!(curation_for_profile("ppsspp", BrickCuration::PowerVr).defaults, BRICK_PPSSPP);
        assert_eq!(curation_for_profile("mupen64plus_next", BrickCuration::PowerVr).defaults, BRICK_MUPEN64);
        assert_eq!(curation_for_profile("flycast", BrickCuration::SmartProS).defaults, SMARTPROS_FLYCAST);
        assert_eq!(curation_for_profile("ppsspp", BrickCuration::SmartProS).defaults, SMARTPROS_PPSSPP);
        assert_eq!(curation_for_profile("mupen64plus_next", BrickCuration::SmartProS).defaults, SMARTPROS_MUPEN64);
    }

    #[test]
    fn smartpros_mali_g57_3d_core_defaults_avoid_powervr_compromises_and_respect_overrides() {
        let psp_defs_with_backend = || {
            let mut defs = ppsspp_defs();
            defs.push(def("ppsspp_backend", &["auto", "opengl", "vulkan"]));
            defs
        };
        // PPSSPP on Smart Pro S: crisp 2x (960x544), no frameskip, JIT + fast memory, GLES backend bound,
        // and user overrides still win for resolution while backend stays bound to OpenGL.
        let mut psp = OptionSet::new(curation_for_profile("ppsspp", BrickCuration::SmartProS), &[]);
        psp.declare(vec![], psp_defs_with_backend());
        assert_eq!(psp.get("ppsspp_internal_resolution"), Some("960x544"), "Smart Pro S uses 2x PSP instead of PowerVR 480x272");
        assert_eq!(psp.get("ppsspp_frameskip"), Some("disabled"));
        assert_eq!(psp.get("ppsspp_auto_frameskip"), Some("disabled"));
        assert_eq!(psp.get("ppsspp_cpu_core"), Some("JIT"));
        assert_eq!(psp.get("ppsspp_fast_memory"), Some("enabled"));
        assert_eq!(psp.get("ppsspp_backend"), Some("opengl"));
        let mut psp_user = OptionSet::new(
            curation_for_profile("ppsspp", BrickCuration::SmartProS),
            &[("ppsspp_internal_resolution".into(), "480x272".into()), ("ppsspp_backend".into(), "vulkan".into())],
        );
        psp_user.declare(vec![], psp_defs_with_backend());
        assert_eq!(psp_user.get("ppsspp_internal_resolution"), Some("480x272"), "player resolution override wins");
        assert_eq!(psp_user.get("ppsspp_backend"), Some("opengl"), "GLES backend stays bound");

        // Flycast on Smart Pro S: 640x480 threaded + per-triangle (thermal-safe under 600 MHz cap + 1 GB RAM),
        // with hardware mipmapping and 4x anisotropic filtering enabled (unlike PowerVR GE8300).
        let mut dc = OptionSet::new(curation_for_profile("flycast", BrickCuration::SmartProS), &[]);
        dc.declare(
            vec![],
            vec![
                def("flycast_per_content_vmus", &["disabled", "VMU A1"]),
                def("flycast_internal_resolution", &["1280x960", "640x480"]),
                def("flycast_threaded_rendering", &["disabled", "enabled"]),
                def("flycast_alpha_sorting", &["per-pixel (accurate)", "per-triangle (normal)"]),
                def("flycast_anisotropic_filtering", &["off", "2", "4", "8"]),
                def("flycast_mipmapping", &["disabled", "enabled"]),
            ],
        );
        assert_eq!(dc.get("flycast_per_content_vmus"), Some("VMU A1"));
        assert_eq!(dc.get("flycast_internal_resolution"), Some("640x480"));
        assert_eq!(dc.get("flycast_threaded_rendering"), Some("enabled"));
        assert_eq!(dc.get("flycast_alpha_sorting"), Some("per-triangle (normal)"));
        assert_eq!(dc.get("flycast_anisotropic_filtering"), Some("4"));
        assert_eq!(dc.get("flycast_mipmapping"), Some("enabled"));

        // Nodosumi on Smart Pro S: clean 640x480 + 1x RTT + fast hardware depth, debug hidden.
        let mut nodo = OptionSet::new(curation_for_profile("nodosumi", BrickCuration::SmartProS), &[]);
        nodo.declare(
            vec![],
            vec![
                def("nodosumi_internal_resolution", &["1280x960", "640x480"]),
                def("nodosumi_rtt_upscale", &["2x", "1x"]),
                def("nodosumi_accurate_depth", &["enabled", "disabled"]),
                def("nodosumi_bios", &["enabled", "disabled"]),
                def("nodosumi_stats", &["enabled", "disabled"]),
            ],
        );
        assert_eq!(nodo.get("nodosumi_internal_resolution"), Some("640x480"));
        assert_eq!(nodo.get("nodosumi_rtt_upscale"), Some("1x"));
        assert_eq!(nodo.get("nodosumi_accurate_depth"), Some("disabled"));

        // Mupen64Plus-Next on Smart Pro S: 2x N64 (640x480) + threaded renderer, while per-game profiles
        // (such as Ocarina of Time on DeviceTier::Mid) still override CopyColorToRDRAM above curation.
        let mut n64 = OptionSet::new(curation_for_profile("mupen64plus_next", BrickCuration::SmartProS), &[]);
        n64.declare(vec![], mupen64_defs());
        assert_eq!(n64.get("mupen64plus-EnableNativeResFactor"), Some("2"), "Smart Pro S runs N64 at 2x instead of PowerVR 1x");
        assert_eq!(n64.get("mupen64plus-ThreadedRenderer"), Some("True"));
        assert_eq!(n64.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Off"));

        let oot_id = crate::game_profiles::RomIdentity {
            game_code: Some("NZLE".into()),
            game_code_base: Some("NZL".into()),
            internal_name: Some("THE LEGEND OF ZELDA".into()),
            file_stem: "Ocarina of Time (USA)".into(),
            ..Default::default()
        };
        let resolved = crate::game_profiles::resolve(
            "n64",
            "mupen64plus_next",
            &oot_id,
            crate::device_tier::DeviceTier::Mid,
            crate::game_profiles::Capabilities::default(),
        );
        let mut n64_oot = OptionSet::with_layers(
            curation_for_profile("mupen64plus_next", BrickCuration::SmartProS),
            &OptionLayers {
                recommended: resolved.tier_owned_pairs(),
                game_profile: resolved.game_owned_pairs(),
                ..Default::default()
            },
        );
        n64_oot.declare(vec![], mupen64_defs());
        assert_eq!(n64_oot.get("mupen64plus-EnableNativeResFactor"), Some("2"), "Mid tier preserves Smart Pro S 2x N64");
        assert_eq!(n64_oot.get("mupen64plus-EnableCopyColorToRDRAM"), Some("Async"), "per-game profile overrides default CopyColor");

        // DSperate on Smart Pro S: software 1x (no Vulkan), automatic underrun-only frameskip.
        let mut ds = OptionSet::new(curation_for_profile("dsperate", BrickCuration::SmartProS), &[]);
        ds.declare(
            vec![],
            vec![
                def("dsperate_frameskip", &["disabled", "auto", "slotplus"]),
                def("dsperate_gpu3d_scale", &["1", "2", "3"]),
                def("dsperate_slot2", &["empty", "rumble pak"]),
            ],
        );
        assert_eq!(ds.get("dsperate_frameskip"), Some("auto"));
        assert_eq!(ds.get("dsperate_gpu3d_scale"), Some("1"));
        assert_eq!(ds.get("dsperate_slot2"), Some("empty"));
    }
}
