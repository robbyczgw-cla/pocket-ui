//! Custom themes (`themes/*.json` or `themes/<slug>/theme.json`), optional custom cabinet wood (`wood.png`),
//! and optional shelf/cabinet wallpaper (`wallpaper.png`).
//!
//! Every colour field is optional and inherits from `base` (default Cocoa). On load, an automatic WCAG-AA
//! contrast guard repairs every text-on-surface pair below 4.5:1 while preserving the author's hue as closely
//! as possible, so no custom JSON can ever make Settings or the shelf unreadable.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cabinet_art::Pic;
use crate::gfx::mix;
use crate::palette::{contrast, luminance, Colours, Palette, Scheme};

/// Folder name inside `<data>/` and `<roms>/pocket-ui/`.
pub const DIR: &str = "themes";
/// Maximum custom themes discovered or stored.
pub const MAX_THEMES: usize = 32;
/// Hard cap for a theme JSON file (64 KiB).
pub const MAX_JSON_BYTES: u64 = 64 << 10;
/// Hard cap for a custom wood PNG file (1 MiB).
pub const MAX_WOOD_BYTES: u64 = 1 << 20;
/// Maximum wood texture edge in pixels.
pub const MAX_WOOD_SIDE: u32 = 512;
/// Maximum wood texture pixels.
pub const MAX_WOOD_PIXELS: u32 = 512 * 512;
/// Maximum PNG decoder internal allocation for wood textures (2 MiB).
pub const WOOD_DECODER_BYTES: usize = 2 << 20;
/// Hard cap for a custom wallpaper PNG file (4 MiB).
pub const MAX_WALLPAPER_BYTES: u64 = 4 << 20;
/// Maximum wallpaper width and height in pixels.
pub const MAX_WALLPAPER_W: u32 = 1920;
pub const MAX_WALLPAPER_H: u32 = 1080;
/// Maximum wallpaper total pixels.
pub const MAX_WALLPAPER_PIXELS: u32 = 1920 * 1080;
/// Maximum PNG decoder internal allocation for wallpapers (16 MiB).
pub const WALLPAPER_DECODER_BYTES: usize = 16 << 20;
/// Maximum wallpaper dim overlay fraction (keeps header text readable).
pub const MAX_WALLPAPER_DIM: f32 = 0.85;
/// Default wallpaper dim fraction when omitted.
pub const DEFAULT_WALLPAPER_DIM: f32 = 0.45;
/// Minimum WCAG AA contrast ratio enforced for text on surfaces.
pub const WCAG_AA_MIN: f64 = 4.5;

/// How a wallpaper image fits the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperFit {
    #[default]
    Cover,
    Contain,
}

/// Optional wallpaper configuration inside `theme.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallpaperSpec {
    pub image: String,
    #[serde(default)]
    pub fit: WallpaperFit,
    #[serde(default = "default_dim")]
    pub dim: f32,
}

fn default_dim() -> f32 {
    DEFAULT_WALLPAPER_DIM
}

fn default_version() -> u32 {
    1
}

/// Partial palette override fields (`#RRGGBB` hex strings).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaletteOverrides {
    pub void: Option<String>,
    pub spine: Option<String>,
    pub label: Option<String>,
    pub ink: Option<String>,
    pub chalk: Option<String>,
    pub dust: Option<String>,
    pub keycap: Option<String>,
    pub alert: Option<String>,
    pub on_alert: Option<String>,
    pub label_dust: Option<String>,
    pub off: Option<String>,
    pub text: Option<String>,
    pub soft: Option<String>,
    pub quiet: Option<String>,
    pub pill: Option<String>,
    pub chip: Option<String>,
    pub band: Option<String>,
    pub select: Option<String>,
    pub amber: Option<String>,
    pub star: Option<String>,
    pub split_bg: Option<String>,
    pub split_dim: Option<String>,
    pub on_wash: Option<String>,
}

/// Partial cabinet wood and nameplate overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CabinetOverrides {
    pub wood_dark: Option<String>,
    pub wood_light: Option<String>,
    pub stain: Option<u8>,
    pub wood_texture: Option<String>,
    pub holder: Option<String>,
    pub card: Option<String>,
    pub card_ink: Option<String>,
    pub lamp: Option<String>,
}

/// Serialized schema of `themes/<slug>/theme.json` or `themes/<slug>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeFile {
    #[serde(default = "default_version")]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub dark: PaletteOverrides,
    #[serde(default)]
    pub light: PaletteOverrides,
    #[serde(default)]
    pub cabinet: CabinetOverrides,
    #[serde(default)]
    pub wallpaper: Option<WallpaperSpec>,
}

/// A decoded custom wallpaper ready for `app_cabinet` backdrop composition.
#[derive(Clone)]
pub struct WallpaperPic {
    pub pic: Pic,
    pub fit: WallpaperFit,
    pub dim: f32,
}

impl std::fmt::Debug for WallpaperPic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WallpaperPic")
            .field("w", &self.pic.w)
            .field("h", &self.pic.h)
            .field("fit", &self.fit)
            .field("dim", &self.dim)
            .finish()
    }
}

/// A fully validated, contrast-repaired custom theme loaded into memory.
#[derive(Clone)]
pub struct CustomTheme {
    pub slug: String,
    pub name: String,
    pub author: String,
    pub base: Colours,
    pub scheme: Scheme,
    pub wood_texture: Option<Arc<Pic>>,
    pub wallpaper: Option<Arc<WallpaperPic>>,
    pub adjustments: Vec<String>,
}

impl std::fmt::Debug for CustomTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomTheme")
            .field("slug", &self.slug)
            .field("name", &self.name)
            .field("base", &self.base)
            .field("has_wood", &self.wood_texture.is_some())
            .field("has_wallpaper", &self.wallpaper.is_some())
            .finish()
    }
}

/// Lightweight theme metadata for Settings and the Web Companion list (does not decode PNGs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeSummary {
    pub slug: String,
    pub name: String,
    pub author: String,
    pub base: Colours,
    pub has_wood: bool,
    pub has_wallpaper: bool,
    pub preview_void: u32,
    pub preview_label: u32,
    pub preview_amber: u32,
    pub preview_chalk: u32,
}

/// Valid canonical slug: 1 to 48 ASCII chars, starting with `[a-z0-9]`, followed by `[a-z0-9_-]`.
/// Rejects dots, slashes, backslashes, NUL, spaces, uppercase, and Unicode lookalikes.
pub fn valid_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 48 {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Parses an exact `#RRGGBB` hex string into a 24-bit RGB colour (`0xRRGGBB`).
pub fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Formats a 24-bit RGB colour as `#rrggbb`.
pub fn format_hex(c: u32) -> String {
    format!("#{:06x}", c & 0x00ff_ffff)
}

/// Parses an optional `base` built-in theme name (default Cocoa; accepts `"warm"` alias).
pub fn parse_base(base: Option<&str>) -> Result<Colours, String> {
    let Some(raw) = base.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Colours::Cocoa);
    };
    let lower = raw.to_ascii_lowercase();
    serde_json::from_str::<Colours>(&format!("\"{lower}\""))
        .map_err(|_| format!("Unknown base theme '{raw}'."))
}

/// Searches `<data>/themes` first, then `<roms>/pocket-ui/themes` inside each games root.
pub fn dirs_for(data_dir: &Path, bios_dir: &Path, games_roots: Option<&[PathBuf]>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !out.contains(&p) {
            out.push(p);
        }
    };
    push(data_dir.join(DIR));
    let roots: Vec<PathBuf> = match games_roots {
        Some(roots) => roots.iter().filter(|r| !r.as_os_str().is_empty()).cloned().collect(),
        None => bios_dir.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).into_iter().collect(),
    };
    for root in roots {
        push(root.join("pocket-ui").join(DIR));
    }
    out
}

/// Directories searched on the running device.
pub fn current_dirs(data_dir: &Path) -> Vec<PathBuf> {
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    {
        let roots = crate::hostsys::games_roots_now();
        dirs_for(data_dir, &crate::hostsys::bios_dir(), roots.as_deref())
    }
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    {
        vec![data_dir.join(DIR)]
    }
}

/// Creates `<data>/themes` so players see where custom themes live.
pub fn make_dir(data_dir: &Path) {
    let _ = std::fs::create_dir_all(data_dir.join(DIR));
}

// ---- WCAG-AA contrast guard -------------------------------------------------------------------------------------

/// Adjusts `fg` along the shortest path toward white or black so `contrast(adjusted, bg) >= min_ratio`
/// while preserving as much of the author's hue and saturation as possible.
pub fn repair_pair(fg: u32, bg: u32, min_ratio: f64) -> (u32, bool) {
    let fg = fg & 0x00ff_ffff;
    let bg = bg & 0x00ff_ffff;
    if contrast(fg, bg) >= min_ratio {
        return (fg, false);
    }
    let white_c = contrast(0x00ff_ffff, bg);
    let black_c = contrast(0x0000_0000, bg);
    let fg_lum = luminance(fg);
    let bg_lum = luminance(bg);
    // Prefer moving in the author's intended luminance direction if that pole can satisfy min_ratio.
    let target = if fg_lum >= bg_lum {
        if white_c >= min_ratio { 0x00ff_ffff } else { 0x0000_0000 }
    } else if black_c >= min_ratio {
        0x0000_0000
    } else {
        0x00ff_ffff
    };
    // Binary search minimum mix amount t in 1..=255 that reaches min_ratio.
    let (mut lo, mut hi) = (1u32, 255u32);
    let mut best = target;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand = mix(fg, target, mid);
        if contrast(cand, bg) >= min_ratio {
            best = cand;
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
    }
    (best, true)
}

/// Enforces WCAG-AA (>= 4.5:1) contrast on all readable text/surface pairs of `p` (`mode` is `"dark"` or `"light"`),
/// matching `palette.rs`'s authoritative text-pair contract (`chalk`, `dust`, `text`, `quiet`, `alert`, `amber`,
/// `star`, `spine`, `label`, `select`, `pill`, `chip`, `keycap`, `band`, `on_alert`, `split_bg`).
/// Returns human-readable adjustment notes for every colour that had to be repaired.
pub fn repair_palette(p: &mut Palette, mode: &str) -> Vec<String> {
    repair_palette_inner(p, mode, true)
}

fn repair_palette_inner(p: &mut Palette, mode: &str, check_star: bool) -> Vec<String> {
    fn fix(notes: &mut Vec<String>, mode: &str, field: &str, bg_name: &str, fg: &mut u32, bg: u32) {
        let before = *fg;
        let (after, changed) = repair_pair(before, bg, WCAG_AA_MIN);
        if changed {
            *fg = after;
            notes.push(format!(
                "{mode}.{field} on {bg_name}: {} -> {} ({:.1}:1)",
                format_hex(before),
                format_hex(after),
                contrast(after, bg)
            ));
        }
    }

    fn pull_bg_toward(target_fg_a: u32, target_fg_b: Option<u32>, bg: &mut u32, anchor: u32) -> Option<(u32, u32)> {
        let ok = |cand: u32| {
            contrast(target_fg_a, cand) >= WCAG_AA_MIN
                && target_fg_b.is_none_or(|b| contrast(b, cand) >= WCAG_AA_MIN)
        };
        if ok(*bg) {
            return None;
        }
        let before = *bg;
        let (mut lo, mut hi) = (1u32, 255u32);
        let mut best = anchor;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let cand = mix(before, anchor, mid);
            if ok(cand) {
                best = cand;
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
        *bg = best;
        Some((before, best))
    }

    let mut notes = Vec::new();

    // Primary text tokens on page background (`void`).
    fix(&mut notes, mode, "chalk", "void", &mut p.chalk, p.void);
    fix(&mut notes, mode, "text", "void", &mut p.text, p.void);
    fix(&mut notes, mode, "dust", "void", &mut p.dust, p.void);
    fix(&mut notes, mode, "quiet", "void", &mut p.quiet, p.void);
    fix(&mut notes, mode, "alert", "void", &mut p.alert, p.void);
    fix(&mut notes, mode, "amber", "void", &mut p.amber, p.void);
    if check_star {
        fix(&mut notes, mode, "star", "void", &mut p.star, p.void);
    }

    // Ensure `spine`, `keycap`, `band`, and `split_bg` stay readable under their page text tokens.
    if let Some((before, after)) = pull_bg_toward(p.chalk, Some(p.dust), &mut p.spine, p.void) {
        notes.push(format!(
            "{mode}.spine under chalk: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(p.chalk, after)
        ));
    }
    if let Some((before, after)) = pull_bg_toward(p.chalk, None, &mut p.keycap, p.void) {
        notes.push(format!(
            "{mode}.keycap on void: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(p.chalk, after)
        ));
    }
    if let Some((before, after)) = pull_bg_toward(p.text, None, &mut p.band, p.void) {
        notes.push(format!(
            "{mode}.band on void: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(p.text, after)
        ));
    }

    // Label paper & selection bar: `ink` and `label_dust` must read clearly on both `label` and `select`.
    fix(&mut notes, mode, "ink", "label", &mut p.ink, p.label);
    fix(&mut notes, mode, "label_dust", "label", &mut p.label_dust, p.label);
    if let Some((before, after)) = pull_bg_toward(p.ink, Some(p.label_dust), &mut p.select, p.label) {
        notes.push(format!(
            "{mode}.select under ink: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(p.ink, after)
        ));
    }

    // Pills: `soft` on `pill`, and `chip` readable against `pill`.
    fix(&mut notes, mode, "soft", "pill", &mut p.soft, p.pill);
    fix(&mut notes, mode, "chip", "pill", &mut p.chip, p.pill);

    // Alert banner and split view.
    fix(&mut notes, mode, "on_alert", "alert", &mut p.on_alert, p.alert);
    if let Some((before, after)) = pull_bg_toward(p.text, Some(p.dust), &mut p.split_bg, p.void) {
        notes.push(format!(
            "{mode}.split_bg on void: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(p.text, after)
        ));
    }
    fix(&mut notes, mode, "split_dim", "split_bg", &mut p.split_dim, p.split_bg);

    notes
}

/// Repairs both dark and light palettes plus the cabinet nameplate (`card_ink` on `card`).
pub fn repair_scheme(scheme: &mut Scheme) -> Vec<String> {
    repair_scheme_inner(scheme, true, true)
}

fn repair_scheme_inner(scheme: &mut Scheme, check_dark_star: bool, check_light_star: bool) -> Vec<String> {
    let mut notes = repair_palette_inner(&mut scheme.dark, "dark", check_dark_star);
    notes.extend(repair_palette_inner(&mut scheme.light, "light", check_light_star));
    let before = scheme.card_ink;
    let (after, changed) = repair_pair(before, scheme.card, WCAG_AA_MIN);
    if changed {
        scheme.card_ink = after;
        notes.push(format!(
            "cabinet.card_ink on card: {} -> {} ({:.1}:1)",
            format_hex(before),
            format_hex(after),
            contrast(after, scheme.card)
        ));
    }
    notes
}

// ---- JSON validation & partial-override merge -------------------------------------------------------------------

fn apply_hex(slot: &mut u32, val: &Option<String>, field: &str) -> Result<(), String> {
    if let Some(s) = val {
        *slot = parse_hex(s).ok_or_else(|| format!("Invalid hex colour for '{field}': expected #RRGGBB."))?;
    }
    Ok(())
}

fn apply_palette_overrides(p: &mut Palette, o: &PaletteOverrides, prefix: &str) -> Result<(), String> {
    apply_hex(&mut p.void, &o.void, &format!("{prefix}.void"))?;
    apply_hex(&mut p.spine, &o.spine, &format!("{prefix}.spine"))?;
    apply_hex(&mut p.label, &o.label, &format!("{prefix}.label"))?;
    apply_hex(&mut p.ink, &o.ink, &format!("{prefix}.ink"))?;
    apply_hex(&mut p.chalk, &o.chalk, &format!("{prefix}.chalk"))?;
    apply_hex(&mut p.dust, &o.dust, &format!("{prefix}.dust"))?;
    apply_hex(&mut p.keycap, &o.keycap, &format!("{prefix}.keycap"))?;
    apply_hex(&mut p.alert, &o.alert, &format!("{prefix}.alert"))?;
    apply_hex(&mut p.on_alert, &o.on_alert, &format!("{prefix}.on_alert"))?;
    apply_hex(&mut p.label_dust, &o.label_dust, &format!("{prefix}.label_dust"))?;
    apply_hex(&mut p.off, &o.off, &format!("{prefix}.off"))?;
    apply_hex(&mut p.text, &o.text, &format!("{prefix}.text"))?;
    apply_hex(&mut p.soft, &o.soft, &format!("{prefix}.soft"))?;
    apply_hex(&mut p.quiet, &o.quiet, &format!("{prefix}.quiet"))?;
    apply_hex(&mut p.pill, &o.pill, &format!("{prefix}.pill"))?;
    apply_hex(&mut p.chip, &o.chip, &format!("{prefix}.chip"))?;
    apply_hex(&mut p.band, &o.band, &format!("{prefix}.band"))?;
    apply_hex(&mut p.select, &o.select, &format!("{prefix}.select"))?;
    apply_hex(&mut p.amber, &o.amber, &format!("{prefix}.amber"))?;
    apply_hex(&mut p.star, &o.star, &format!("{prefix}.star"))?;
    apply_hex(&mut p.split_bg, &o.split_bg, &format!("{prefix}.split_bg"))?;
    apply_hex(&mut p.split_dim, &o.split_dim, &format!("{prefix}.split_dim"))?;
    apply_hex(&mut p.on_wash, &o.on_wash, &format!("{prefix}.on_wash"))?;
    Ok(())
}

/// Validated metadata and repaired `Scheme` parsed from raw `theme.json` bytes (without reading any PNGs).
#[derive(Clone, Debug)]
pub struct ParsedTheme {
    pub slug: String,
    pub name: String,
    pub author: String,
    pub base: Colours,
    pub scheme: Scheme,
    pub wants_wood: bool,
    pub wallpaper: Option<WallpaperSpec>,
    pub adjustments: Vec<String>,
}

/// Parses and strictly validates `theme.json` bytes, applies partial overrides onto `base`, and runs the WCAG-AA guard.
pub fn parse_theme_json(slug: &str, bytes: &[u8]) -> Result<ParsedTheme, String> {
    if !valid_slug(slug) {
        return Err("Theme name must use lowercase letters, numbers, hyphens or underscores (1 to 48 characters).".into());
    }
    if bytes.is_empty() || bytes.len() as u64 > MAX_JSON_BYTES {
        return Err("Theme JSON must be under 64 KB.".into());
    }
    let file: ThemeFile = serde_json::from_slice(bytes)
        .map_err(|e| format!("Invalid theme JSON: {e}"))?;
    if file.version != 1 {
        return Err(format!("Unsupported theme version {}.", file.version));
    }
    let name = clean_display_text(&file.name, 40);
    if name.is_empty() {
        return Err("Theme JSON needs a non-empty name.".into());
    }
    let author = clean_display_text(&file.author, 40);
    let base = parse_base(file.base.as_deref())?;

    // Strict filename whitelists for optional texture references: no paths, no traversal.
    let wants_wood = match file.cabinet.wood_texture.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => false,
        Some("wood.png") => true,
        Some(_) => return Err("cabinet.wood_texture must be \"wood.png\".".into()),
    };
    let wallpaper = match file.wallpaper {
        None => None,
        Some(wp) => {
            if wp.image.trim() != "wallpaper.png" {
                return Err("wallpaper.image must be \"wallpaper.png\".".into());
            }
            if !wp.dim.is_finite() || !(0.0..=MAX_WALLPAPER_DIM).contains(&wp.dim) {
                return Err("wallpaper.dim must be between 0.0 and 0.85.".into());
            }
            Some(WallpaperSpec { image: "wallpaper.png".into(), fit: wp.fit, dim: wp.dim })
        }
    };

    let mut scheme = *base.scheme();
    apply_palette_overrides(&mut scheme.dark, &file.dark, "dark")?;
    apply_palette_overrides(&mut scheme.light, &file.light, "light")?;
    scheme.dark.t = 0;
    scheme.light.t = 255;

    let mut wood_touched = false;
    if let Some(wd) = &file.cabinet.wood_dark {
        scheme.wood[0] = parse_hex(wd).ok_or_else(|| "Invalid hex colour for 'cabinet.wood_dark': expected #RRGGBB.".to_string())?;
        wood_touched = true;
    }
    if let Some(wl) = &file.cabinet.wood_light {
        scheme.wood[1] = parse_hex(wl).ok_or_else(|| "Invalid hex colour for 'cabinet.wood_light': expected #RRGGBB.".to_string())?;
        wood_touched = true;
    }
    if let Some(stain) = file.cabinet.stain {
        scheme.stain = stain;
    } else if wood_touched && scheme.stain == 0 {
        // Cocoa has stain = 0 by default; if the author specified wood colours without stain, apply a sensible stain.
        scheme.stain = 180;
    }
    apply_hex(&mut scheme.holder, &file.cabinet.holder, "cabinet.holder")?;
    apply_hex(&mut scheme.card, &file.cabinet.card, "cabinet.card")?;
    apply_hex(&mut scheme.card_ink, &file.cabinet.card_ink, "cabinet.card_ink")?;
    apply_hex(&mut scheme.lamp, &file.cabinet.lamp, "cabinet.lamp")?;

    let check_dark_star = file.dark.star.is_some() || file.dark.void.is_some();
    let check_light_star = file.light.star.is_some() || file.light.void.is_some();
    let adjustments = repair_scheme_inner(&mut scheme, check_dark_star, check_light_star);
    Ok(ParsedTheme {
        slug: slug.to_string(),
        name,
        author,
        base,
        scheme,
        wants_wood,
        wallpaper,
        adjustments,
    })
}

fn clean_display_text(s: &str, max_chars: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

// ---- Bounded, safe PNG validation & decoding --------------------------------------------------------------------

/// Checks PNG magic + IHDR width/height in the first 24 bytes without allocating.
pub fn png_header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

fn decode_opaque_png(
    bytes: &[u8],
    max_bytes: u64,
    max_w: u32,
    max_h: u32,
    max_pixels: u32,
    decoder_cap: usize,
) -> Result<Pic, String> {
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err("PNG file is too large.".into());
    }
    let (w, h) = png_header_size(bytes).ok_or_else(|| "File is not a valid PNG.".to_string())?;
    if w == 0 || h == 0 || w > max_w || h > max_h || w.saturating_mul(h) > max_pixels {
        return Err(format!("PNG dimensions {w}x{h} exceed the limit ({max_w}x{max_h})."));
    }
    let decoded = std::panic::catch_unwind(|| {
        let mut reader = crate::image::png_reader_with_limits(Cursor::new(bytes), decoder_cap)?;
        let info = reader.info();
        if info.width != w || info.height != h {
            return None;
        }
        let max_buf = (max_pixels as usize).saturating_mul(4);
        if reader.output_buffer_size() > max_buf {
            return None;
        }
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut buf).ok()?;
        let data = &buf[..frame.buffer_size()];
        let mut px = Vec::with_capacity((w * h) as usize);
        match frame.color_type {
            png::ColorType::Rgba => {
                for c in data.chunks_exact(4) {
                    px.push(0xff00_0000 | ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32);
                }
            }
            png::ColorType::Rgb => {
                for c in data.chunks_exact(3) {
                    px.push(0xff00_0000 | ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for c in data.chunks_exact(2) {
                    let g = c[0] as u32;
                    px.push(0xff00_0000 | (g << 16) | (g << 8) | g);
                }
            }
            png::ColorType::Grayscale => {
                for &g in data {
                    let g = g as u32;
                    px.push(0xff00_0000 | (g << 16) | (g << 8) | g);
                }
            }
            png::ColorType::Indexed => return None,
        }
        (px.len() == (w * h) as usize).then_some(Pic::of(w as i32, h as i32, px))
    })
    .ok()
    .flatten();
    decoded.ok_or_else(|| "Could not decode PNG image.".into())
}

/// Re-encodes a decoded `Pic` into clean RGB PNG bytes (stripping all metadata/text/iCCP chunks).
fn encode_clean_rgb_png(pic: &Pic) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(pic.px.len() * 3);
    for &p in &pic.px {
        rgb.push(((p >> 16) & 0xff) as u8);
        rgb.push(((p >> 8) & 0xff) as u8);
        rgb.push((p & 0xff) as u8);
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, pic.w as u32, pic.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|_| "Could not encode PNG.".to_string())?;
        writer.write_image_data(&rgb).map_err(|_| "Could not write PNG data.".to_string())?;
    }
    Ok(out)
}

/// Validates and re-encodes a custom wood PNG (`<= 512x512`, `<= 1 MiB`).
pub fn validate_wood_png(bytes: &[u8]) -> Result<(Pic, Vec<u8>), String> {
    let pic = decode_opaque_png(bytes, MAX_WOOD_BYTES, MAX_WOOD_SIDE, MAX_WOOD_SIDE, MAX_WOOD_PIXELS, WOOD_DECODER_BYTES)?;
    let clean = encode_clean_rgb_png(&pic)?;
    if clean.len() as u64 > MAX_WOOD_BYTES {
        return Err("Re-encoded wood PNG exceeds 1 MB.".into());
    }
    Ok((pic, clean))
}

/// Validates and re-encodes a custom wallpaper PNG (`<= 1920x1080`, `<= 4 MiB`).
pub fn validate_wallpaper_png(bytes: &[u8]) -> Result<(Pic, Vec<u8>), String> {
    let pic = decode_opaque_png(bytes, MAX_WALLPAPER_BYTES, MAX_WALLPAPER_W, MAX_WALLPAPER_H, MAX_WALLPAPER_PIXELS, WALLPAPER_DECODER_BYTES)?;
    let clean = encode_clean_rgb_png(&pic)?;
    if clean.len() as u64 > MAX_WALLPAPER_BYTES {
        return Err("Re-encoded wallpaper PNG exceeds 4 MB.".into());
    }
    Ok((pic, clean))
}

// ---- Symlink-free bounded file reading via DirFd ----------------------------------------------------------------

#[cfg(unix)]
fn read_bounded_in_dir(dir: &crate::fsutil::dirfd::DirFd, name: &str, max_bytes: u64) -> Option<Vec<u8>> {
    let (file, _) = dir.open_file_read(std::ffi::OsStr::new(name)).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut out = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    let n = file.take(max_bytes + 1).read_to_end(&mut out).ok()?;
    if n as u64 > max_bytes {
        return None;
    }
    Some(out)
}

#[cfg(unix)]
fn has_regular_file(dir: &crate::fsutil::dirfd::DirFd, name: &str, max_bytes: u64) -> bool {
    dir.stat_entry(std::ffi::OsStr::new(name))
        .is_ok_and(|st| (st.st_mode as libc::mode_t & libc::S_IFMT) == libc::S_IFREG && st.st_size >= 0 && (st.st_size as u64) <= max_bytes)
}

#[cfg(not(unix))]
fn read_bounded_path(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut out = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    let n = file.take(max_bytes + 1).read_to_end(&mut out).ok()?;
    (n as u64 <= max_bytes).then_some(out)
}

/// Discovers all valid custom themes across `dirs` (in priority order, deduplicated by slug, capped at `MAX_THEMES`).
/// Never follows symlinks and never decodes PNG files.
pub fn list_summaries(dirs: &[PathBuf]) -> Vec<ThemeSummary> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for root in dirs {
        #[cfg(unix)]
        {
            let Ok(root_fd) = crate::fsutil::dirfd::DirFd::open_root_no_follow(root) else { continue };
            let Ok(entries) = std::fs::read_dir(root) else { continue };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            names.sort();
            for name in names {
                if out.len() >= MAX_THEMES {
                    break;
                }
                if let Some(stem) = name.strip_suffix(".json") {
                    if !valid_slug(stem) || seen.contains(stem) {
                        continue;
                    }
                    let Some(bytes) = read_bounded_in_dir(&root_fd, &name, MAX_JSON_BYTES) else { continue };
                    let Ok(parsed) = parse_theme_json(stem, &bytes) else { continue };
                    seen.insert(stem.to_string());
                    out.push(summary_from_parsed(&parsed, false, false));
                } else if valid_slug(&name) && !seen.contains(&name) {
                    let Ok(sub_fd) = root_fd.open_subdir(std::ffi::OsStr::new(&name)) else { continue };
                    let Some(bytes) = read_bounded_in_dir(&sub_fd, "theme.json", MAX_JSON_BYTES) else { continue };
                    let Ok(parsed) = parse_theme_json(&name, &bytes) else { continue };
                    let has_wood = has_regular_file(&sub_fd, "wood.png", MAX_WOOD_BYTES);
                    let has_wallpaper = has_regular_file(&sub_fd, "wallpaper.png", MAX_WALLPAPER_BYTES);
                    seen.insert(name);
                    out.push(summary_from_parsed(&parsed, has_wood, has_wallpaper));
                }
            }
        }
        #[cfg(not(unix))]
        {
            let Ok(entries) = std::fs::read_dir(root) else { continue };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            names.sort();
            for name in names {
                if out.len() >= MAX_THEMES {
                    break;
                }
                if let Some(stem) = name.strip_suffix(".json") {
                    if !valid_slug(stem) || seen.contains(stem) {
                        continue;
                    }
                    let Some(bytes) = read_bounded_path(&root.join(&name), MAX_JSON_BYTES) else { continue };
                    let Ok(parsed) = parse_theme_json(stem, &bytes) else { continue };
                    seen.insert(stem.to_string());
                    out.push(summary_from_parsed(&parsed, false, false));
                } else if valid_slug(&name) && !seen.contains(&name) {
                    let sub = root.join(&name);
                    let Some(bytes) = read_bounded_path(&sub.join("theme.json"), MAX_JSON_BYTES) else { continue };
                    let Ok(parsed) = parse_theme_json(&name, &bytes) else { continue };
                    let has_wood = std::fs::symlink_metadata(sub.join("wood.png")).is_ok_and(|m| m.is_file() && m.len() <= MAX_WOOD_BYTES);
                    let has_wallpaper = std::fs::symlink_metadata(sub.join("wallpaper.png")).is_ok_and(|m| m.is_file() && m.len() <= MAX_WALLPAPER_BYTES);
                    seen.insert(name);
                    out.push(summary_from_parsed(&parsed, has_wood, has_wallpaper));
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()).then_with(|| a.slug.cmp(&b.slug)));
    out
}

fn summary_from_parsed(p: &ParsedTheme, has_wood: bool, has_wallpaper: bool) -> ThemeSummary {
    ThemeSummary {
        slug: p.slug.clone(),
        name: p.name.clone(),
        author: p.author.clone(),
        base: p.base,
        has_wood,
        has_wallpaper,
        preview_void: p.scheme.dark.void,
        preview_label: p.scheme.dark.label,
        preview_amber: p.scheme.dark.amber,
        preview_chalk: p.scheme.dark.chalk,
    }
}

/// Loads one custom theme by `slug` from the first matching directory in `dirs` (including optional `wood.png` and
/// `wallpaper.png`), refusing symlinks and enforcing all byte/dimension/WCAG limits.
pub fn load_theme(dirs: &[PathBuf], slug: &str) -> Option<Arc<CustomTheme>> {
    if !valid_slug(slug) {
        return None;
    }
    for root in dirs {
        #[cfg(unix)]
        {
            let Ok(root_fd) = crate::fsutil::dirfd::DirFd::open_root_no_follow(root) else { continue };
            // Prefer folder `<slug>/theme.json` (which can carry wood.png and wallpaper.png), else flat `<slug>.json`.
            if let Ok(sub_fd) = root_fd.open_subdir(std::ffi::OsStr::new(slug)) {
                if let Some(bytes) = read_bounded_in_dir(&sub_fd, "theme.json", MAX_JSON_BYTES) {
                    if let Ok(parsed) = parse_theme_json(slug, &bytes) {
                        let wood_texture = if parsed.wants_wood || has_regular_file(&sub_fd, "wood.png", MAX_WOOD_BYTES) {
                            read_bounded_in_dir(&sub_fd, "wood.png", MAX_WOOD_BYTES)
                                .and_then(|b| decode_opaque_png(&b, MAX_WOOD_BYTES, MAX_WOOD_SIDE, MAX_WOOD_SIDE, MAX_WOOD_PIXELS, WOOD_DECODER_BYTES).ok())
                                .map(Arc::new)
                        } else {
                            None
                        };
                        let wallpaper = parsed.wallpaper.as_ref().and_then(|wp| {
                            let bytes = read_bounded_in_dir(&sub_fd, "wallpaper.png", MAX_WALLPAPER_BYTES)?;
                            let pic = decode_opaque_png(&bytes, MAX_WALLPAPER_BYTES, MAX_WALLPAPER_W, MAX_WALLPAPER_H, MAX_WALLPAPER_PIXELS, WALLPAPER_DECODER_BYTES).ok()?;
                            Some(Arc::new(WallpaperPic { pic, fit: wp.fit, dim: wp.dim }))
                        }).or_else(|| {
                            // Also allow a dropped wallpaper.png even if the JSON omitted the wallpaper block.
                            if parsed.wallpaper.is_none() && has_regular_file(&sub_fd, "wallpaper.png", MAX_WALLPAPER_BYTES) {
                                let bytes = read_bounded_in_dir(&sub_fd, "wallpaper.png", MAX_WALLPAPER_BYTES)?;
                                let pic = decode_opaque_png(&bytes, MAX_WALLPAPER_BYTES, MAX_WALLPAPER_W, MAX_WALLPAPER_H, MAX_WALLPAPER_PIXELS, WALLPAPER_DECODER_BYTES).ok()?;
                                Some(Arc::new(WallpaperPic { pic, fit: WallpaperFit::Cover, dim: DEFAULT_WALLPAPER_DIM }))
                            } else {
                                None
                            }
                        });
                        return Some(Arc::new(CustomTheme {
                            slug: parsed.slug,
                            name: parsed.name,
                            author: parsed.author,
                            base: parsed.base,
                            scheme: parsed.scheme,
                            wood_texture,
                            wallpaper,
                            adjustments: parsed.adjustments,
                        }));
                    }
                }
            }
            let flat = format!("{slug}.json");
            if let Some(bytes) = read_bounded_in_dir(&root_fd, &flat, MAX_JSON_BYTES) {
                if let Ok(parsed) = parse_theme_json(slug, &bytes) {
                    return Some(Arc::new(CustomTheme {
                        slug: parsed.slug,
                        name: parsed.name,
                        author: parsed.author,
                        base: parsed.base,
                        scheme: parsed.scheme,
                        wood_texture: None,
                        wallpaper: None,
                        adjustments: parsed.adjustments,
                    }));
                }
            }
        }
        #[cfg(not(unix))]
        {
            let sub = root.join(slug);
            if let Some(bytes) = read_bounded_path(&sub.join("theme.json"), MAX_JSON_BYTES) {
                if let Ok(parsed) = parse_theme_json(slug, &bytes) {
                    let wood_texture = read_bounded_path(&sub.join("wood.png"), MAX_WOOD_BYTES)
                        .and_then(|b| decode_opaque_png(&b, MAX_WOOD_BYTES, MAX_WOOD_SIDE, MAX_WOOD_SIDE, MAX_WOOD_PIXELS, WOOD_DECODER_BYTES).ok())
                        .map(Arc::new);
                    let wallpaper = read_bounded_path(&sub.join("wallpaper.png"), MAX_WALLPAPER_BYTES).and_then(|b| {
                        let pic = decode_opaque_png(&b, MAX_WALLPAPER_BYTES, MAX_WALLPAPER_W, MAX_WALLPAPER_H, MAX_WALLPAPER_PIXELS, WALLPAPER_DECODER_BYTES).ok()?;
                        let (fit, dim) = parsed.wallpaper.as_ref().map_or((WallpaperFit::Cover, DEFAULT_WALLPAPER_DIM), |w| (w.fit, w.dim));
                        Some(Arc::new(WallpaperPic { pic, fit, dim }))
                    });
                    return Some(Arc::new(CustomTheme {
                        slug: parsed.slug,
                        name: parsed.name,
                        author: parsed.author,
                        base: parsed.base,
                        scheme: parsed.scheme,
                        wood_texture,
                        wallpaper,
                        adjustments: parsed.adjustments,
                    }));
                }
            }
            if let Some(bytes) = read_bounded_path(&root.join(format!("{slug}.json")), MAX_JSON_BYTES) {
                if let Ok(parsed) = parse_theme_json(slug, &bytes) {
                    return Some(Arc::new(CustomTheme {
                        slug: parsed.slug,
                        name: parsed.name,
                        author: parsed.author,
                        base: parsed.base,
                        scheme: parsed.scheme,
                        wood_texture: None,
                        wallpaper: None,
                        adjustments: parsed.adjustments,
                    }));
                }
            }
        }
    }
    None
}

/// Renders a custom wallpaper to `(w, h)` with cover/contain scaling, a dim veil toward `void` so text stays readable,
/// and an optional uniform transition below `uniform_from` (for the Shelf look's fast horizontal scroll tiles).
pub fn render_wallpaper(wp: &WallpaperPic, w: i32, h: i32, void: u32, uniform_from: Option<i32>) -> Pic {
    let mut out = Pic::new(w, h, 0xff00_0000 | (void & 0x00ff_ffff));
    let (sw, sh) = (wp.pic.w.max(1) as f32, wp.pic.h.max(1) as f32);
    let (dw, dh) = (w.max(1) as f32, h.max(1) as f32);
    let scale = match wp.fit {
        WallpaperFit::Cover => (dw / sw).max(dh / sh),
        WallpaperFit::Contain => (dw / sw).min(dh / sh),
    };
    let rw = (sw * scale).round().max(1.0);
    let rh = (sh * scale).round().max(1.0);
    let ox = (dw - rw) * 0.5;
    let oy = (dh - rh) * 0.5;
    let dim_t = (wp.dim.clamp(0.0, MAX_WALLPAPER_DIM) * 255.0).round() as u32;
    let void_rgb = void & 0x00ff_ffff;
    let fade_start = uniform_from.map(|u| (u - 36).max(0));

    for y in 0..h {
        let row = &mut out.px[(y * w) as usize..((y + 1) * w) as usize];
        if let Some(u) = uniform_from {
            if y >= u {
                row.fill(0xff00_0000 | void_rgb);
                continue;
            }
        }
        let fade_extra = match (fade_start, uniform_from) {
            (Some(s), Some(u)) if y > s && u > s => ((y - s) as f32 / (u - s) as f32).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let eff_dim = dim_t.max((dim_t as f32 + (255.0 - dim_t as f32) * fade_extra).round() as u32).min(255);
        let sy_f = (y as f32 + 0.5 - oy) / scale;
        if sy_f < 0.0 || sy_f >= sh {
            row.fill(0xff00_0000 | void_rgb);
            continue;
        }
        let sy = (sy_f.floor() as i32).clamp(0, wp.pic.h - 1);
        let src_row = &wp.pic.px[(sy * wp.pic.w) as usize..((sy + 1) * wp.pic.w) as usize];
        for x in 0..w {
            let sx_f = (x as f32 + 0.5 - ox) / scale;
            let px = if sx_f < 0.0 || sx_f >= sw {
                void_rgb
            } else {
                let sx = (sx_f.floor() as i32).clamp(0, wp.pic.w - 1);
                mix(src_row[sx as usize] & 0x00ff_ffff, void_rgb, eff_dim)
            };
            row[x as usize] = 0xff00_0000 | px;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn make_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut wr = enc.write_header().unwrap();
            let data: Vec<u8> = std::iter::repeat_n(rgb, (w * h) as usize).flatten().collect();
            wr.write_image_data(&data).unwrap();
        }
        out
    }

    #[test]
    fn slug_validation_blocks_traversal_and_lookalikes() {
        for good in ["midnight-cedar", "a", "retro_80s", "my-theme-01", "0-test"] {
            assert!(valid_slug(good), "expected valid: {good}");
        }
        for bad in [
            "",
            ".hidden",
            "..",
            "../evil",
            "a/b",
            "a\\b",
            "Upper",
            "has space",
            "a\0b",
            "evil\u{202e}gnp",
            "-leading-dash",
            "_leading_under",
            &"a".repeat(49),
        ] {
            assert!(!valid_slug(bad), "expected invalid: {bad:?}");
        }
    }

    #[test]
    fn partial_override_inherits_base_and_preserves_valid_colours() {
        let json = br##"{
            "version": 1,
            "name": "Midnight Cedar",
            "author": "Community",
            "base": "cocoa",
            "dark": {
                "void": "#120d0a",
                "amber": "#e8a444"
            },
            "cabinet": {
                "wood_dark": "#5c341f",
                "wood_light": "#c89b6e",
                "stain": 140
            }
        }"##;
        let parsed = parse_theme_json("midnight-cedar", json).expect("valid partial JSON");
        assert_eq!(parsed.name, "Midnight Cedar");
        assert_eq!(parsed.base, Colours::Cocoa);
        assert_eq!(parsed.scheme.dark.void, 0x120d0a);
        assert_eq!(parsed.scheme.dark.amber, 0xe8a444);
        // Unspecified fields inherited from Cocoa.
        assert_eq!(parsed.scheme.dark.label, Colours::Cocoa.scheme().dark.label);
        assert_eq!(parsed.scheme.light.void, Colours::Cocoa.scheme().light.void);
        assert_eq!(parsed.scheme.wood, [0x5c341f, 0xc89b6e]);
        assert_eq!(parsed.scheme.stain, 140);
    }

    #[test]
    fn wcag_aa_guard_repairs_unreadable_yellow_on_white_and_dark_on_dark() {
        // Worst-case unreadable themes: bright yellow on pure white (light) and near-black on pure black (dark).
        let json = br##"{
            "version": 1,
            "name": "Unreadable Stress",
            "base": "cocoa",
            "dark": {
                "void": "#000000",
                "spine": "#050505",
                "chalk": "#0a0a0a",
                "text": "#111111",
                "dust": "#151515",
                "quiet": "#121212",
                "amber": "#1a1400",
                "star": "#181400",
                "label": "#202020",
                "ink": "#252525",
                "label_dust": "#222222",
                "select": "#222222",
                "pill": "#181818",
                "soft": "#1b1b1b",
                "alert": "#330000",
                "on_alert": "#380000",
                "split_bg": "#080808",
                "split_dim": "#0e0e0e"
            },
            "light": {
                "void": "#ffffff",
                "spine": "#fefefe",
                "chalk": "#ffff00",
                "text": "#ffff44",
                "dust": "#ffee55",
                "quiet": "#ffff66",
                "amber": "#ffff00",
                "star": "#fffa22",
                "label": "#ffffff",
                "ink": "#ffff00",
                "label_dust": "#ffee66",
                "select": "#ffffcc",
                "pill": "#fafafa",
                "soft": "#ffff22",
                "alert": "#ffff00",
                "on_alert": "#ffffff",
                "split_bg": "#ffffff",
                "split_dim": "#ffff33"
            },
            "cabinet": {
                "card": "#ffffff",
                "card_ink": "#ffff00"
            }
        }"##;
        let parsed = parse_theme_json("unreadable", json).expect("repaired theme");
        assert!(!parsed.adjustments.is_empty(), "guard must record adjustments");
        for (mode, p) in [("dark", &parsed.scheme.dark), ("light", &parsed.scheme.light)] {
            for (pair, fg, bg) in [
                ("chalk/void", p.chalk, p.void),
                ("chalk/spine", p.chalk, p.spine),
                ("text/void", p.text, p.void),
                ("dust/void", p.dust, p.void),
                ("quiet/void", p.quiet, p.void),
                ("amber/void", p.amber, p.void),
                ("star/void", p.star, p.void),
                ("ink/label", p.ink, p.label),
                ("label_dust/label", p.label_dust, p.label),
                ("ink/select", p.ink, p.select),
                ("soft/pill", p.soft, p.pill),
                ("chip/pill", p.chip, p.pill),
                ("chalk/keycap", p.chalk, p.keycap),
                ("text/band", p.text, p.band),
                ("on_alert/alert", p.on_alert, p.alert),
                ("split_dim/split_bg", p.split_dim, p.split_bg),
            ] {
                let c = contrast(fg, bg);
                assert!(c >= WCAG_AA_MIN, "{mode} {pair}: {fg:06x} on {bg:06x} only {c:.2}:1 (< 4.5:1)");
            }
        }
        assert!(contrast(parsed.scheme.card_ink, parsed.scheme.card) >= WCAG_AA_MIN);
    }

    #[test]
    fn refuses_traversal_texture_paths_bad_hex_and_symlinks() {
        let bad_wood = br##"{"version":1,"name":"Bad","cabinet":{"wood_texture":"../secret.png"}}"##;
        assert!(parse_theme_json("bad-wood", bad_wood).is_err());

        let bad_wp = br##"{"version":1,"name":"Bad","wallpaper":{"image":"/etc/passwd","dim":0.5}}"##;
        assert!(parse_theme_json("bad-wp", bad_wp).is_err());

        let bad_dim = br##"{"version":1,"name":"Bad","wallpaper":{"image":"wallpaper.png","dim":0.99}}"##;
        assert!(parse_theme_json("bad-dim", bad_dim).is_err());

        let bad_hex = br##"{"version":1,"name":"Bad","dark":{"void":"not-a-color"}}"##;
        assert!(parse_theme_json("bad-hex", bad_hex).is_err());

        let dir = TestDir::new("custom-theme-symlink");
        let themes = dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let outside = dir.join("outside.json");
        std::fs::write(&outside, br##"{"version":1,"name":"Outside"}"##).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, themes.join("linked.json")).unwrap();
            assert!(list_summaries(&[themes.clone()]).is_empty(), "symlinked theme JSON must be ignored");
            assert!(load_theme(&[themes], "linked").is_none(), "symlinked theme JSON must not load");
        }
    }

    #[test]
    fn loads_folder_theme_with_wood_and_wallpaper_and_rejects_oversized_pngs() {
        let dir = TestDir::new("custom-theme-assets");
        let themes = dir.join("themes");
        let folder = themes.join("cedar");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("theme.json"),
            br##"{
                "version": 1,
                "name": "Cedar Loft",
                "author": "Tester",
                "base": "cocoa",
                "dark": { "void": "#140e0a", "amber": "#f0a830" },
                "cabinet": { "wood_texture": "wood.png" },
                "wallpaper": { "image": "wallpaper.png", "fit": "cover", "dim": 0.4 }
            }"##,
        )
        .unwrap();
        std::fs::write(folder.join("wood.png"), make_png(16, 16, [120, 75, 45])).unwrap();
        std::fs::write(folder.join("wallpaper.png"), make_png(64, 36, [40, 60, 90])).unwrap();

        let list = list_summaries(&[themes.clone()]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].slug, "cedar");
        assert!(list[0].has_wood && list[0].has_wallpaper);

        let loaded = load_theme(&[themes], "cedar").expect("loads full theme");
        assert!(loaded.wood_texture.is_some());
        assert!(loaded.wallpaper.is_some());

        // Oversized wood PNG (600x10 > 512) must fail validation.
        let big_wood = make_png(600, 10, [100, 50, 30]);
        assert!(validate_wood_png(&big_wood).is_err());
    }
}
