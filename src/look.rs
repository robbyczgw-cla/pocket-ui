//! Options → Picture → Look: one row that answers "how should the picture look?" and sets the two saved values behind it,
//! `sharpness` and `effect` (and `lcd_colour` for the GBA's LCD grid). Nothing here is saved: the Look is worked out from the
//! values in use (`derive`), and choosing one writes the two keys in their canonical form (`canonical`). The saved strings,
//! their parsers (`video::Sharpness::parse`, `Effect::parse`) and the shader are untouched, so no picture changes until the
//! player picks a Look. Concept and wording: a picture-options clarity review, variant B.
//!
//! Which Looks a console is offered depends on its kind (`Kind`): a handheld gets LCD grid, a TV console, arcade or
//! computer gets Scanlines and Old TV, and neither gets the other's (historically wrong, and a shorter row). A saved
//! combination the kind doesn't offer shows as Custom with its rows open, as does every Soft + effect pair.

use crate::option_table::HANDHELDS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Clean,
    Smooth,
    Soft,
    Bloom,
    LcdGrid,
    SimpleTex,
    PixelTransparency,
    CrtPhosphor,
    Scanlines,
    OldTv,
    Trinitron,
    /// Sharpness and Effect set one by one; nothing is written by choosing it.
    Custom,
}

/// The order of the Look row's choices, one axis from clean and modern to heavily worked and retro, Custom last.
pub const ALL: [Look; 12] = [Look::Clean, Look::Smooth, Look::Soft, Look::Bloom, Look::LcdGrid, Look::SimpleTex, Look::PixelTransparency, Look::CrtPhosphor, Look::Scanlines, Look::OldTv, Look::Trinitron, Look::Custom];

impl Look {
    /// The value of the Look row's choice (never saved).
    pub fn value(self) -> &'static str {
        match self {
            Look::Clean => "clean",
            Look::Smooth => "smooth",
            Look::Soft => "soft",
            Look::Bloom => "bloom",
            Look::LcdGrid => "lcd",
            Look::SimpleTex => "simpletex",
            Look::PixelTransparency => "pixeltrans",
            Look::CrtPhosphor => "phosphor",
            Look::Scanlines => "scanlines",
            Look::OldTv => "oldtv",
            Look::Trinitron => "trinitron",
            Look::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Look::Clean => "Clean",
            Look::Smooth => "Smooth",
            Look::Soft => "Soft",
            Look::Bloom => "Bloom",
            Look::LcdGrid => "LCD grid",
            Look::SimpleTex => "SimpleTex",
            Look::PixelTransparency => "Pixel Transparency",
            Look::CrtPhosphor => "CRT Phosphor",
            Look::Scanlines => "Scanlines",
            Look::OldTv => "Old TV",
            Look::Trinitron => "Trinitron",
            Look::Custom => "Custom",
        }
    }

    pub fn from_value(v: &str) -> Option<Look> {
        ALL.into_iter().find(|l| l.value() == v)
    }

    /// The `sharpness` and `effect` choosing this Look saves; None for Custom, which saves nothing.
    /// Crisp wherever it looks the same as Sharp at Integer scaling and under Scanlines and Old TV (the shader steers
    /// those by Crisp anyway) and gives equal-sized pixels at Aspect; LCD grid keeps the hard texels under the grid.
    pub fn canonical(self) -> Option<(&'static str, &'static str)> {
        self.canonical_for(small_gpu())
    }

    /// `canonical` for a GPU of the kind given. On a Mali-G31 Bloom keeps Sharp: Crisp under it took the SNES to 56 fps
    /// there, Sharp holds 60 (07.12.2026), and both read back as Bloom (`derive`).
    pub fn canonical_for(self, small_gpu: bool) -> Option<(&'static str, &'static str)> {
        match self {
            Look::Clean => Some(("crisp", "none")),
            Look::Smooth => Some(("crisp", "smooth")),
            Look::Soft => Some(("soft", "none")),
            Look::Bloom if small_gpu => Some(("sharp", "softglow")),
            Look::Bloom => Some(("crisp", "softglow")),
            Look::LcdGrid => Some(("sharp", "grid")),
            Look::SimpleTex => Some(("crisp", "simpletex")),
            Look::PixelTransparency if small_gpu => Some(("sharp", "pixeltrans")),
            Look::PixelTransparency => Some(("crisp", "pixeltrans")),
            Look::CrtPhosphor if small_gpu => Some(("sharp", "phosphor")),
            Look::CrtPhosphor => Some(("crisp", "phosphor")),
            Look::Scanlines => Some(("crisp", "scanlines")),
            Look::OldTv => Some(("crisp", "crt")),
            Look::Trinitron => Some(("crisp", "trinitron")),
            Look::Custom => None,
        }
    }
}

/// What a console is: decides which Looks the row offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The handhelds (`options::HANDHELDS`), DS, 3DS, PSP and PS Vita: LCD grid, SimpleTex and Pixel Transparency.
    Handheld,
    /// Everything else (TV consoles, arcade, computers): CRT Phosphor, Scanlines, Old TV and Trinitron.
    Tv,
}

pub fn kind(system: &str) -> Kind {
    if HANDHELDS.contains(&system) || matches!(system, "nds" | "3ds" | "n3ds" | "psp" | "psvita" | "vita") {
        Kind::Handheld
    } else {
        Kind::Tv
    }
}

/// The effects a Mali-G31 can't draw at 60 fps over a 640x480 picture (measured 07.12.2026 on an RG35XX Plus with
/// pocket-core's bench: SNES and Mega Drive at 27-38 fps, the GBA's smaller picture at 50; the GPU needed 20-30 ms a
/// frame). 648 MHz instead of 600 gains 7 %, not enough.
pub const HEAVY_EFFECTS: [&str; 4] = ["scanlines", "crt", "trinitron", "smooth"];

/// This handheld's GPU is a Mali-G31 (the H700 and RK3326 handhelds, `Model::h700_class`): the heavy effects are left out.
/// Unit tests see no small GPU whatever `POCKETUI_DEVICE` says (the device is read once per process); the small-GPU
/// rules are tested through `offered_for`, `canonical_for` and `effect_full_speed`.
pub fn small_gpu() -> bool {
    #[cfg(any(test, target_os = "android"))]
    {
        false
    }
    #[cfg(not(any(test, target_os = "android")))]
    {
        crate::device::current().model.is_some_and(|m| m.h700_class())
    }
}

/// Whether an effect (`effect`'s saved value) is offered on a GPU of this kind.
pub fn effect_full_speed(effect: &str, small_gpu: bool) -> bool {
    !(small_gpu && HEAVY_EFFECTS.contains(&effect))
}

/// Whether `look` is a choice of the row for `system` on this handheld; with no console (None) every Look the GPU holds is.
pub fn offered(look: Look, system: Option<&str>) -> bool {
    offered_for(look, system, small_gpu())
}

/// `offered` for a GPU of the kind given.
pub fn offered_for(look: Look, system: Option<&str>, small_gpu: bool) -> bool {
    let full_speed = look.canonical_for(small_gpu).is_none_or(|(_, effect)| effect_full_speed(effect, small_gpu));
    full_speed && !matches!((look, system.map(kind)), (Look::LcdGrid | Look::SimpleTex | Look::PixelTransparency, Some(Kind::Tv)) | (Look::CrtPhosphor | Look::Scanlines | Look::OldTv | Look::Trinitron, Some(Kind::Handheld)))
}

/// The Look that shows for the values in use. Sharp and Crisp count as the same (they are, at Integer scaling and under
/// the TV effects; the canonical form is only written when a Look is chosen); Soft is a Look on its own with no effect, and
/// Custom with any. A pair the console's kind isn't offered shows as Custom, values unchanged.
pub fn derive(sharpness: &str, effect: &str, system: Option<&str>) -> Look {
    let look = match (sharpness, effect) {
        ("sharp" | "crisp", "none") => Look::Clean,
        ("soft", "none") => Look::Soft,
        ("sharp" | "crisp", "smooth") => Look::Smooth,
        ("sharp" | "crisp", "softglow") => Look::Bloom,
        ("sharp" | "crisp", "grid") => Look::LcdGrid,
        ("sharp" | "crisp", "simpletex") => Look::SimpleTex,
        ("sharp" | "crisp", "pixeltrans") => Look::PixelTransparency,
        ("sharp" | "crisp", "phosphor") => Look::CrtPhosphor,
        ("sharp" | "crisp", "scanlines") => Look::Scanlines,
        ("sharp" | "crisp", "crt") => Look::OldTv,
        ("sharp" | "crisp", "trinitron") => Look::Trinitron,
        _ => Look::Custom,
    };
    if offered(look, system) {
        look
    } else {
        Look::Custom
    }
}

/// One line for the explanation under the Look row; the other rows' per-value lines are in `options::value_desc`.
pub fn explain(look: Look, gba_colours: bool) -> &'static str {
    match look {
        Look::Clean => "Plain pixels, nothing added, all the same size at any scaling.",
        Look::Smooth => "Pixels stay sharp, but stair-steps on slanted edges get rounded off.",
        Look::Soft => "The whole picture slightly blurred, no hard pixel squares.",
        Look::Bloom => "A clear picture where bright parts glow softly around the edges.",
        Look::LcdGrid if gba_colours => "Thin lines between the pixels, like a handheld's screen, in the GBA screen's colours.",
        Look::LcdGrid => "Thin lines between the pixels, like a handheld's screen.",
        Look::SimpleTex if gba_colours => "Bright LCD texture and fine pixel grid, in the GBA screen's colours.",
        Look::SimpleTex => "Bright LCD texture and fine pixel grid, sharp at any scale.",
        Look::PixelTransparency if gba_colours => "Reflective LCD backing, pixel shadows and grid, in the GBA screen's colours.",
        Look::PixelTransparency => "Reflective LCD backing with soft pixel shadows and a fine grid.",
        Look::CrtPhosphor => "Lightweight CRT scanlines and phosphor mask, tuned for 60 fps on every handheld.",
        Look::Scanlines => "Dark lines between the rows, like a TV. Fades out in hi-res menus.",
        Look::OldTv => "Scanlines plus the glow of a tube TV. The TV around it is a Screen frame.",
        Look::Trinitron => "Bright Trinitron CRT look with adaptive scanlines, fine RGB grille and crisp glow.",
        Look::Custom => "Pick sharpness and effect yourself in the two rows below.",
    }
}

/// The Looks cycled by the Brick F1/F2 "Switch Look" shortcut when no console kind is given.
pub const SHORTCUT_LOOKS: [Look; 5] = [Look::Clean, Look::LcdGrid, Look::PixelTransparency, Look::CrtPhosphor, Look::OldTv];
/// Console-aware shortcut cycle for handheld consoles (Clean -> LCD grid -> Pixel Transparency).
pub const SHORTCUT_LOOKS_HANDHELD: [Look; 3] = [Look::Clean, Look::LcdGrid, Look::PixelTransparency];
/// Console-aware shortcut cycle for TV, arcade and computer consoles (Clean -> CRT Phosphor -> Old TV).
pub const SHORTCUT_LOOKS_TV: [Look; 3] = [Look::Clean, Look::CrtPhosphor, Look::OldTv];

/// Cycles to the next shortcut Look for `system` (skipping heavy CRT effects on `small_gpu`), returning the chosen Look
/// and its canonical `(sharpness, effect)` pair.
pub fn next_shortcut_for(sharpness: &str, effect: &str, system: Option<&str>, small_gpu: bool) -> (Look, &'static str, &'static str) {
    let pool: &[Look] = match system.map(kind) {
        Some(Kind::Handheld) => &SHORTCUT_LOOKS_HANDHELD,
        Some(Kind::Tv) => &SHORTCUT_LOOKS_TV,
        None => &SHORTCUT_LOOKS,
    };
    let available: Vec<Look> = pool
        .iter()
        .copied()
        .filter(|l| l.canonical_for(small_gpu).is_some_and(|(_, e)| effect_full_speed(e, small_gpu)))
        .collect();
    let current = derive(sharpness, effect, None);
    let next = match available.iter().position(|&l| l == current) {
        Some(i) => available[(i + 1) % available.len()],
        None => available[0],
    };
    let (s, e) = next.canonical_for(small_gpu).unwrap_or(("crisp", "none"));
    (next, s, e)
}

/// Cycles to the next Look in [`SHORTCUT_LOOKS`] (skipping heavy CRT effects on `small_gpu`), returning the chosen Look
/// and its canonical `(sharpness, effect)` pair.
pub fn next_shortcut(sharpness: &str, effect: &str, small_gpu: bool) -> (Look, &'static str, &'static str) {
    next_shortcut_for(sharpness, effect, None, small_gpu)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARPNESS: [&str; 3] = ["sharp", "crisp", "soft"];
    const EFFECTS: [&str; 10] = ["none", "grid", "simpletex", "pixeltrans", "phosphor", "scanlines", "crt", "trinitron", "softglow", "smooth"];

    #[test]
    fn every_look_but_custom_has_its_canonical_pair_and_derives_back_to_itself() {
        for look in ALL {
            assert_eq!(Look::from_value(look.value()), Some(look));
            let Some((sharpness, effect)) = look.canonical() else {
                assert_eq!(look, Look::Custom);
                continue;
            };
            // Parsed by the very parsers the shader's settings use: the strings are real ones.
            assert!(["sharp", "crisp", "soft"].contains(&sharpness) && EFFECTS.contains(&effect), "{look:?}");
            assert_eq!(derive(sharpness, effect, None), look, "{look:?}");
            for system in ["gb", "gba", "nds", "snes", "psx"] {
                let want = if offered(look, Some(system)) { look } else { Look::Custom };
                assert_eq!(derive(sharpness, effect, Some(system)), want, "{look:?} on {system}");
            }
        }
    }

    #[test]
    fn all_eighteen_saved_pairs_show_a_look_or_custom_and_none_is_lost() {
        for system in [None, Some("gba"), Some("snes")] {
            for s in SHARPNESS {
                for e in EFFECTS {
                    let look = derive(s, e, system);
                    // Sharp and Crisp are one Look; Soft with an effect is always Custom.
                    if s == "soft" && e != "none" {
                        assert_eq!(look, Look::Custom, "{s}+{e}");
                    }
                    if s != "soft" || e == "none" {
                        assert_eq!(derive("sharp", e, system), derive("crisp", e, system), "{e}");
                    }
                    // The Look's own pair is one of the 18; Custom keeps whatever was saved.
                    if let Some(pair) = look.canonical() {
                        assert_eq!(derive(pair.0, pair.1, system), look);
                    }
                    assert!(offered(look, system), "{s}+{e} derives to a Look the row doesn't offer");
                }
            }
        }
    }

    #[test]
    fn the_kinds_get_their_looks_and_the_rest_is_left_out() {
        for system in ["gb", "gbc", "gba", "gamegear", "atarilynx", "ngp", "ngpc", "wonderswan", "pokemini", "nds", "3ds", "psp", "psvita"] {
            assert_eq!(kind(system), Kind::Handheld, "{system}");
            let offered: Vec<_> = ALL.into_iter().filter(|l| offered(*l, Some(system))).map(Look::value).collect();
            assert_eq!(offered, ["clean", "smooth", "soft", "bloom", "lcd", "simpletex", "pixeltrans", "custom"], "{system}");
        }
        for system in ["nes", "snes", "megadrive", "psx", "n64", "dreamcast", "arcade", "fbneo", "scummvm"] {
            assert_eq!(kind(system), Kind::Tv, "{system}");
            let offered: Vec<_> = ALL.into_iter().filter(|l| offered(*l, Some(system))).map(Look::value).collect();
            assert_eq!(offered, ["clean", "smooth", "soft", "bloom", "phosphor", "scanlines", "oldtv", "trinitron", "custom"], "{system}");
        }
        assert_eq!(ALL.into_iter().filter(|l| offered(*l, None)).count(), 12, "no console: all of them");
    }

    /// Most SNES Looks ran at half speed on an RG40XXV. On a Mali-G31 only what held 60 fps on the
    /// RG35XX Plus is offered, for every console kind; every Look offered there saves a pair whose effect is offered too.
    #[test]
    fn a_small_gpu_is_offered_only_the_looks_that_hold_full_speed() {
        for system in ["gb", "gba", "nds", "psp", "nes", "snes", "megadrive", "psx", "n64", "arcade"] {
            let offered: Vec<_> = ALL.into_iter().filter(|l| offered_for(*l, Some(system), true)).map(Look::value).collect();
            let want: &[&str] = if kind(system) == Kind::Handheld { &["clean", "soft", "bloom", "lcd", "simpletex", "pixeltrans", "custom"] } else { &["clean", "soft", "bloom", "phosphor", "custom"] };
            assert_eq!(offered, want, "{system}");
            for look in ALL.into_iter().filter(|l| offered_for(*l, Some(system), true)) {
                if let Some((sharpness, effect)) = look.canonical_for(true) {
                    assert!(effect_full_speed(effect, true), "{look:?} saves {effect} on {system}");
                    assert_eq!(derive(sharpness, effect, Some(system)), look, "{look:?} reads back on {system}");
                }
            }
        }
        assert_eq!(Look::Bloom.canonical_for(true), Some(("sharp", "softglow")), "Crisp under Bloom missed 60 fps");
        assert_eq!(Look::Bloom.canonical_for(false), Some(("crisp", "softglow")), "elsewhere as before");
        assert_eq!(Look::PixelTransparency.canonical_for(true), Some(("sharp", "pixeltrans")), "small GPU uses Sharp nearest for Pixel Transparency");
        assert_eq!(Look::PixelTransparency.canonical_for(false), Some(("crisp", "pixeltrans")));
        assert_eq!(Look::CrtPhosphor.canonical_for(true), Some(("sharp", "phosphor")), "small GPU uses Sharp non-dependent tap for CRT Phosphor");
        assert_eq!(Look::CrtPhosphor.canonical_for(false), Some(("crisp", "phosphor")));
        assert!(!HEAVY_EFFECTS.contains(&"phosphor"), "CRT Phosphor must stay outside HEAVY_EFFECTS");
        for effect in HEAVY_EFFECTS {
            assert!(!effect_full_speed(effect, true) && effect_full_speed(effect, false), "{effect}");
        }
        for effect in ["none", "grid", "simpletex", "pixeltrans", "phosphor", "softglow"] {
            assert!(effect_full_speed(effect, true), "{effect}");
        }
        // Other GPUs keep every Look of their kind.
        assert_eq!(ALL.into_iter().filter(|l| offered_for(*l, Some("snes"), false)).count(), 9);
    }

    #[test]
    fn a_pair_the_kind_does_not_offer_shows_custom() {
        assert_eq!(derive("sharp", "grid", Some("psx")), Look::Custom, "an LCD grid on a PlayStation");
        assert_eq!(derive("crisp", "simpletex", Some("psx")), Look::Custom, "SimpleTex on a PlayStation");
        assert_eq!(derive("crisp", "pixeltrans", Some("psx")), Look::Custom, "Pixel Transparency on a PlayStation");
        assert_eq!(derive("crisp", "phosphor", Some("gba")), Look::Custom, "CRT Phosphor on a Game Boy Advance");
        assert_eq!(derive("crisp", "crt", Some("gba")), Look::Custom, "Old TV on a Game Boy Advance");
        assert_eq!(derive("crisp", "trinitron", Some("gba")), Look::Custom, "Trinitron on a Game Boy Advance");
        assert_eq!(derive("crisp", "scanlines", Some("gb")), Look::Custom);
        assert_eq!(derive("sharp", "grid", Some("gba")), Look::LcdGrid);
        assert_eq!(derive("crisp", "simpletex", Some("gba")), Look::SimpleTex);
        assert_eq!(derive("crisp", "pixeltrans", Some("gba")), Look::PixelTransparency);
        assert_eq!(derive("sharp", "pixeltrans", Some("gb")), Look::PixelTransparency);
        assert_eq!(derive("sharp", "phosphor", Some("snes")), Look::CrtPhosphor);
        assert_eq!(derive("crisp", "phosphor", Some("snes")), Look::CrtPhosphor);
        assert_eq!(derive("crisp", "trinitron", Some("snes")), Look::Trinitron);
    }

    #[test]
    fn shortcut_cycles_clean_lcd_pixel_transparency_and_old_tv() {
        let mut pair = ("crisp", "none");
        let mut seen = Vec::new();
        for _ in 0..5 {
            let (look, s, e) = next_shortcut(pair.0, pair.1, false);
            seen.push(look);
            pair = (s, e);
        }
        assert_eq!(seen, [Look::LcdGrid, Look::PixelTransparency, Look::CrtPhosphor, Look::OldTv, Look::Clean]);
        // Small GPUs skip Old TV automatically but keep CRT Phosphor.
        let mut small = ("crisp", "none");
        let mut small_seen = Vec::new();
        for _ in 0..4 {
            let (look, s, e) = next_shortcut(small.0, small.1, true);
            small_seen.push(look);
            small = (s, e);
        }
        assert_eq!(small_seen, [Look::LcdGrid, Look::PixelTransparency, Look::CrtPhosphor, Look::Clean]);
        // Console-aware cycles: TV consoles cycle Clean -> CRT Phosphor -> Old TV; handhelds cycle Clean -> LCD grid -> Pixel Transparency.
        let mut tv = ("crisp", "none");
        let mut tv_seen = Vec::new();
        for _ in 0..3 {
            let (look, s, e) = next_shortcut_for(tv.0, tv.1, Some("snes"), false);
            tv_seen.push(look);
            tv = (s, e);
        }
        assert_eq!(tv_seen, [Look::CrtPhosphor, Look::OldTv, Look::Clean]);
        let mut tv_small = ("crisp", "none");
        let mut tv_small_seen = Vec::new();
        for _ in 0..2 {
            let (look, s, e) = next_shortcut_for(tv_small.0, tv_small.1, Some("snes"), true);
            tv_small_seen.push(look);
            tv_small = (s, e);
        }
        assert_eq!(tv_small_seen, [Look::CrtPhosphor, Look::Clean]);
        let mut hh = ("crisp", "none");
        let mut hh_seen = Vec::new();
        for _ in 0..3 {
            let (look, s, e) = next_shortcut_for(hh.0, hh.1, Some("gba"), false);
            hh_seen.push(look);
            hh = (s, e);
        }
        assert_eq!(hh_seen, [Look::LcdGrid, Look::PixelTransparency, Look::Clean]);
        // Any custom or unrelated look steps cleanly to Clean.
        assert_eq!(next_shortcut("soft", "scanlines", false).0, Look::Clean);
    }
}
