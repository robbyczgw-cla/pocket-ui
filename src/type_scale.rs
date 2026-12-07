//! Settings → Look → Text size: one scale for the whole type of pocket-ui's screens (docs/DESIGN.md, Type).
//!
//! The painters keep asking for the sizes of the design (Body 28, Title 37, ...); `Text` turns each into the size it
//! paints, measures, fits and wraps at ([`px`]), so every string grows by the same rule and every width a layout
//! measures is the width it gets. The layouts take their row heights and line steps from the same rule ([`row`],
//! [`line`]), so a list with larger type has taller rows and fewer of them on a page.
//!
//! **Normal** is the design, at the Brick's millimetres on every handheld whose panel size is known (`density_for`); on
//! an unknown screen [`px`] gives the size back unchanged (one thread-local read per string). **Large** sets every size
//! under 64 px a quarter larger, at most 10 px larger: Body
//! 28 is 35 (capitals about 1.5 mm high instead of 1.2 mm), a small note's 21 is 26, Title 37 is 46, 50 is 60. Sizes
//! of 64 px and more (the pulled-out title, the big letter of a jump, the battery figure) are large already and stay.
//!
//! Per thread, as `motion`'s level: the screens are painted on the UI thread, and tests running side by side each get
//! their own.

use std::cell::Cell;

pub use crate::settings::TextSize;

thread_local! {
    static SYSTEM: Cell<f32> = const { Cell::new(1.0) };
    static SIZE: Cell<TextSize> = const { Cell::new(TextSize::Normal) };
    /// Off while something drawn to a fixed physical size is painted (`unscaled`): a case's spine, a key cap.
    static FIXED: Cell<bool> = const { Cell::new(false) };
    /// The wide screen's pages of rows and text (`wide_page`, `panel`): 1 everywhere else.
    static PANEL: Cell<f32> = const { Cell::new(1.0) };
    /// Inside a drawing of a fixed size (`drawing`): no density (`in_brick_mm`).
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

/// Screens at least this wide are "wide" (the Retroid Pocket 5's, Flip 2's and Odin's 1920x1080, a 20:9 phone, a TV):
/// the Mini V2 (1240) and the Mini V1 (1280) never are. `app_column` boxes pages in by the same width.
pub const WIDE_FROM: i32 = 1600;

/// How much larger the pages of rows and text (Settings, the manual, the first start, quick settings, the pause menu's
/// pages) are painted on a screen `w` x `h` (docs/DESIGN.md "Type", wide screens): the design is made for the Mini V2's
/// 1240x1080, a page whose rows filled a third of a 1920x1080 screen in small type. On a wide screen the type, the rows
/// and the lines grow by the screen's height over 830 lines (1080 lines: 1.3, so a category of eight rows and its explanation still fit
/// without scrolling), at most 1.6; every other screen 1.
pub fn wide_page(w: i32, h: i32) -> f32 {
    page_factor(w, h, square_panel(w, h))
}

/// The canvas `w` x `h` is the square of a 720x720 panel (laid out at 1440x1440, `SQUARE_PAGE`): the RG Rotate's 3.5" or
/// the RG CubeXX's 3.95", the same resolution.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn square_panel(w: i32, h: i32) -> bool {
    w == h && (1400..=1480).contains(&w) && square_720(crate::device::current().model)
}

/// The Android player's library has no `device::current` (its `device` is device_model.rs): no model of ours names its
/// screen there, the design's sizes stay (Android's square is feat/android-square-page's).
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn square_panel(_w: i32, _h: i32) -> bool {
    false
}

/// The handhelds with a 720x720 panel: the RG Rotate (T618, 3.5") and the RG CubeXX (H700, 3.95"). Only sizes change there, not
/// the canvas: the CubeXX keeps its 1440x1440 painted natively at 2:1 (docs/H700-SCALED-LAYOUT.md "CubeXX").
pub fn square_720(model: Option<crate::device::Model>) -> bool {
    match model {
        Some(crate::device::Model::RgRotate) => true,
        Some(crate::device::Model::H700(b)) => b.key == "rgcubexx",
        _ => false,
    }
}

/// A key of an on-screen keyboard, `px` high in the design, on a canvas `w` x `h`: `SQUARE_PAGE` times taller on the
/// 720x720 square (`square_panel`: the Rotate's keys are tapped too, and the square has the room under them), `px`
/// everywhere else.
pub fn keyboard_key(px: i32, w: i32, h: i32) -> i32 {
    if square_panel(w, h) { (px as f32 * SQUARE_PAGE).round() as i32 } else { px }
}

/// The pages of the 720x720 panels (`wide_page`, `square_panel`: the Anbernic RG Rotate's 3.5", and the RG CubeXX's 3.95"
/// since 01.12.2026), laid out at 1440x1440, about 23 (Rotate) and 20 (CubeXX) design pixels
/// a millimetre, against the RG35XX Plus's 18 (3.5", 1280x960), the Brick's 15.75 (3.2", 1024x768) and the RG556's 15.8
/// (5.48", 1920x1080, whose pages are 1.3 larger still). In Large text a Settings row filled half the square and its type
/// stood at 1.7 mm (the Brick's Normal: 2.0 mm, the RG556's pages: 2.3 mm; on the Rotate: "everything
/// too small"). 1.3, as the RG556's: Body 28 in Large is 40 px there (2.0 mm, the Brick's Normal), a Settings row 91 and
/// eight of them still fit with the explanation; the page is 1108 design pixels wide, more letters a line than the
/// Brick's 1024 in Large.
pub const SQUARE_PAGE: f32 = 1.3;

/// `wide_page` on a screen `w` x `h`, `square`: the 720x720 panel's canvas (`square_panel`, `SQUARE_PAGE`; an HDMI
/// picture or any other size keeps the usual rule).
pub fn page_factor(w: i32, h: i32, square: bool) -> f32 {
    if square {
        SQUARE_PAGE
    } else if w < WIDE_FROM {
        1.0
    } else {
        (h as f32 / 830.0).clamp(1.0, 1.6)
    }
}

/// Paints with every size `factor` times larger until the value is dropped (`wide_page`), Large a little
/// larger still (`wide_px`). A factor of 1 changes nothing.
pub fn panel(factor: f32) -> Panel {
    Panel(PANEL.with(|p| p.replace(if factor.is_finite() { factor.clamp(1.0, 2.0) } else { 1.0 })))
}

/// The factor `panel` set (1 outside of one).
pub fn panel_factor() -> f32 {
    PANEL.with(|p| p.get())
}

/// A width `w` of the design grown by a wide page's factor (`panel`; `w` itself everywhere else): a column of labels or
/// a cell that holds type, where the text size's own growth was already allowed for.
pub fn on_wide(w: i32) -> i32 {
    if paneled() { (w as f32 * panel_factor()).round() as i32 } else { w }
}

pub struct Panel(f32);

/// A drawing of a fixed size (Add games' tiles and ways, the Tour's preview frame): its type keeps the design's size and
/// the text size's growth, without a wide page's factor (`panel(1.0)`) and without the screen's density (`in_brick_mm`):
/// the tiles are as large on every screen, and at the square's density their names ran into their folders.
pub fn drawing() -> Drawing {
    Drawing(panel(1.0), DRAWING.with(|g| g.replace(true)))
}

pub struct Drawing(#[allow(dead_code)] Panel, bool);

/// `paint` with the type a screen without a density would get (`in_brick_mm` off): how small a line that steps down may
/// get on a dense screen before it is cut, the size it had there before the millimetres.
pub fn undense<R>(paint: impl FnOnce() -> R) -> R {
    let old = DRAWING.with(|g| g.replace(true));
    let r = paint();
    DRAWING.with(|g| g.set(old));
    r
}

impl Drop for Drawing {
    fn drop(&mut self) {
        DRAWING.with(|g| g.set(self.1));
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        PANEL.with(|p| p.set(self.0));
    }
}

#[inline]
fn paneled() -> bool {
    PANEL.with(|p| p.get()) != 1.0 && !FIXED.with(|f| f.get())
}

/// The size in use from the next frame on (Settings, the start; `App::set_text_size`).
pub fn set(size: TextSize) {
    SIZE.with(|s| s.set(size));
}

/// Android's font preference, independent of the in-app choice. Other hosts leave it at 1.
/// Custom-drawn text has no framework sp conversion: use the larger preference.
pub fn set_system_scale(scale: f32) {
    SYSTEM.with(|s| s.set(if scale.is_finite() { scale.clamp(0.85, 2.0) } else { 1.0 }));
}

pub fn get() -> TextSize {
    SIZE.with(|s| s.get())
}

/// Whether type is painted larger than the design right now (Large, a density, the Brick, a system font scale).
pub fn scaled() -> bool {
    paneled() || (get() != TextSize::Normal || SYSTEM.with(|s| s.get()) != 1.0 || on_brick() || density().is_some()) && !FIXED.with(|f| f.get())
}

/// The TrimUI Brick's screen is 3.2" at 1024x768 (about 15.75 px a millimetre), so the design's sizes are smaller there
/// than what is comfortable at arm's length: Body 28 is 1.8 mm high (em), a small note's 21 only 1.3 mm. The Brick's
/// "Normal" therefore starts a little larger ([`brick_base`]); Large keeps its sizes where those are larger, so on
/// the Brick Large is Large. Every other build and
/// device is the design as before (the `brick` feature is not in the default build). The Smart Pro's panel is a third coarser (`Board::larger_small_type`): it keeps the design's sizes.
#[cfg(feature = "brick")]
#[inline]
fn on_brick() -> bool {
    crate::brick_profile::board().is_some_and(|b| b.larger_small_type())
}

#[cfg(not(feature = "brick"))]
#[inline]
fn on_brick() -> bool {
    false
}

/// The Brick's Normal for a design size `px`: the small notes' 18 to 21 px are four pixels larger (the
/// small note's 21 is 25, 1.6 mm high), 22 to 28 three (Body 28 is 31, 1.97 mm; facts and counters at 24 are 27); the
/// Settings family's 30 (hint pill, explanations) is 32; its rows' 36, the titles (37 and up) and the pause menu's 46 are
/// comfortable already and stay. A TV's Normal too (`tv_mode`): from three metres a 1080p TV's 18 px note was under
/// Android TV's own smallest size (12 sp, 24 px); the Brick's floor is the one every page was already fitted to.
pub(crate) fn brick_base(px: u32) -> u32 {
    match px {
        18..=21 => px + 4,
        22..=28 => px + 3,
        // So a heading at 30 stays above the body at 28's 31 (the order of the sizes is kept).
        29..=31 => (px + 2).min(32),
        _ => px,
    }
}

#[cfg(feature = "brick")]
#[inline]
fn brick_floor(px: u32) -> u32 {
    if on_brick() { brick_base(px) } else { px }
}

#[cfg(not(feature = "brick"))]
#[inline]
fn brick_floor(px: u32) -> u32 {
    px
}

/// The Brick's panel, 1280 diagonal pixels over 3.2" (about 15.75 px a millimetre): the screen whose sizes in millimetres
/// are the reference for every other handheld (`density_for`, docs/DESIGN.md "Text size").
pub const BRICK_PX_PER_MM: f32 = 1280.0 / (3.2 * 25.4);

/// The most a screen's type grows to reach the Brick's millimetres (`density_for`): 1.3 on a canvas of 1080 lines and more
/// (the 720x720 square's 1440x1440 needs 1.29), 1.15 on the 960 lines of the small 4:3 and 3:2 panels, about the RG35XX
/// Plus's own 1.143, the size their pages are fitted at: the RG28XX's 2.83" at 640x480 would need 1.41 and the RG34XX's
/// 720x480 1.27, and at 1.3 and 1.2 the first start's look step lost its last line in German there.
pub const DENSITY_MAX: f32 = 1.3;
pub const DENSITY_MAX_960: f32 = 1.15;

/// `DENSITY_MAX` or `DENSITY_MAX_960` for a canvas `logical`.
pub fn density_max(logical: (u32, u32)) -> f32 {
    if logical.0.min(logical.1) < 1080 { DENSITY_MAX_960 } else { DENSITY_MAX }
}

/// How much denser in millimetres the canvas `logical`, shown on `panel`, is than the Brick's panel, for a handheld whose
/// own screen is `screen` with a diagonal of `inches`: canvas pixels a millimetre over the Brick's, at most `DENSITY_MAX`.
/// None (type keeps today's rules) where the diagonal isn't known or `panel` isn't the handheld's own screen (an HDMI picture,
/// a TV, a window of another size).
pub fn density_for(inches: Option<f32>, screen: (u32, u32), logical: (u32, u32), panel: (u32, u32)) -> Option<f32> {
    let inches = inches.filter(|i| i.is_finite() && *i > 0.5)?;
    let turned = (screen.1, screen.0);
    // The handheld's own panel; or, for a handheld laid out on twice its panel (`scaled_layout::logical_size_for`: the H700
    // and RK3566 panels), that 2:1 canvas painted at its size (`POCKETUI_SNAPSHOT_NATIVE`'s 1440x1440 picture of the CubeXX's
    // 720x720, which the tests measure), with the panel's millimetres. A 3840x2160 TV on a 1920x1080 handheld never is.
    let two_to_one = crate::scaled_layout::logical_size_for(screen, false) == (screen.0 * 2, screen.1 * 2);
    let doubled = two_to_one && logical == panel && (panel == (screen.0 * 2, screen.1 * 2) || panel == (turned.0 * 2, turned.1 * 2));
    let own = if doubled { (panel.0 / 2, panel.1 / 2) } else { panel };
    if own.0 == 0 || own.1 == 0 || (own != screen && own != turned) {
        return None;
    }
    let px_per_mm = (own.0 as f32).hypot(own.1 as f32) / (inches * 25.4) * logical.0 as f32 / own.0 as f32;
    Some((px_per_mm / BRICK_PX_PER_MM).min(density_max(logical)))
}

/// `density_for` the handheld pocket-ui runs on (`device::current`), set with the canvas each frame
/// (`scaled_layout::set_step`).
/// While the picture is on a TV (HDMI through USB-C, `display_out`) or in TV mode, a 1920x1080 output can have the
/// built-in panel's size: its type keeps the design's rules, not the handheld's millimetres.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn set_screen(logical: (u32, u32), panel: (u32, u32)) {
    let model = crate::device::current().model;
    let own = !EXTERNAL.load(std::sync::atomic::Ordering::Relaxed) && !crate::tv_mode::on();
    set_density(model.filter(|_| own).and_then(|m| density_for(m.panel_inches(), m.screen(), logical, panel)));
}

static EXTERNAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The picture went to an external output (`true`) or came back to the handheld's panel (`App::display_changed`); the
/// next frame's `set_screen` sizes the type for it.
pub fn set_external_output(on: bool) {
    EXTERNAL.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The Android player's library knows no handheld (`device_model.rs`): its type keeps the design.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn set_screen(_logical: (u32, u32), _panel: (u32, u32)) {}

#[cfg(not(test))]
static DENSITY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(test)]
thread_local! {
    static DENSITY: std::sync::atomic::AtomicU32 = const { std::sync::atomic::AtomicU32::new(0) };
}

/// Paint type for a screen `density` times as dense as the Brick's from now on (`density_for`; None: today's rules).
pub fn set_density(density: Option<f32>) {
    let bits = density.filter(|d| d.is_finite() && *d > 0.0).map_or(0, f32::to_bits);
    #[cfg(not(test))]
    DENSITY.store(bits, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    DENSITY.with(|d| d.store(bits, std::sync::atomic::Ordering::Relaxed));
}

/// The density `set_density` set.
#[inline]
pub fn density() -> Option<f32> {
    #[cfg(not(test))]
    let bits = DENSITY.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let bits = DENSITY.with(|d| d.load(std::sync::atomic::Ordering::Relaxed));
    (bits != 0).then(|| f32::from_bits(bits))
}

/// The size the Brick paints `px` at in the text size in use (Normal `brick_base`, Large its growth or `brick_base`, whichever
/// is larger), in this screen's pixels (`density`): the same millimetres as on the Brick. 0 where no density is known and for
/// 64 px and more (large already, as in Large); never past 64. Also 0 on a page whose factor (`panel`) is at least the
/// density: the 720x720 square's pages are 1.3 times the design already (`SQUARE_PAGE`, its density is 1.29), and adding
/// half of the density's growth on top ran the Add games page's tiles into each other in German Large.
#[inline]
fn in_brick_mm(px: u32) -> u32 {
    match density().filter(|d| !(paneled() && panel_factor() >= *d) && !DRAWING.with(|g| g.get())) {
        Some(d) if px < 64 => ((grown_in(get(), px).max(brick_base(px)) as f32 * d).round() as u32).min(64),
        _ => 0,
    }
}

/// The size `Text` paints a design size `px` at.
#[inline]
pub fn px(px: u32) -> u32 {
    let sized = sized_px(px);
    if paneled() {
        wide_px(px, sized)
    } else {
        sized
    }
}

/// A wide page's size for the design's `px` that the text size makes `sized` (`panel`): the design's size times the
/// factor, and half of what Large adds on top (36 px: 47 in Normal, 51 in Large). The whole of it
/// times the factor (58 in Large) ran the pages' fixed steps into each other (the pause menu's notes, the Status labels).
#[inline]
fn wide_px(px: u32, sized: u32) -> u32 {
    (px as f32 * panel_factor()).round() as u32 + sized.saturating_sub(px) / 2
}

/// `px` without a wide page's factor (`panel`).
#[inline]
fn sized_px(px: u32) -> u32 {
    let tv = crate::tv_mode::on();
    if (get() != TextSize::Normal || SYSTEM.with(|s| s.get()) != 1.0 || on_brick() || tv || density().is_some()) && !FIXED.with(|f| f.get()) {
        // On the Brick no size is smaller than its Normal, and Large stays as it was. A TV has the
        // same floor (`brick_base`). Every other handheld paints at least the Brick's millimetres (`in_brick_mm`).
        let floor = if tv { brick_base(px).max(brick_floor(px)) } else { brick_floor(px) };
        grown_in(get(), px).max(floor).max(in_brick_mm(px)).max(SYSTEM.with(|s| (px as f32 * s.get()).round() as u32))
    } else {
        px
    }
}

/// `px` in `size`: Large a quarter more, at most 10 px more; never past 64 px,
/// and nothing from 64 px up. Normal is the design.
pub fn grown_in(size: TextSize, px: u32) -> u32 {
    if px >= 64 {
        return px;
    }
    match size {
        TextSize::Normal => px,
        TextSize::Large => ((px * 5 + 2) / 4).min(px + 10).min(64),
    }
}

/// A row of a list that was `h` pixels high around type of `font` px: taller by the type's growth and a fifth of it
/// again for the air around it (Settings' 66 px rows at 36 px are 76 in Large). `h` itself in Normal.
#[inline]
pub fn row(h: i32, font: u32) -> i32 {
    let air = (sized_px(font) as i32 - font as i32) * 6 / 5;
    if paneled() {
        // A wide page (`wide_px`): the row times the factor, and half of what the text size adds.
        (h as f32 * panel_factor()).round() as i32 + air / 2
    } else {
        h + air
    }
}

/// The step from one line of `font` px to the next, `gap` pixels between them in the design: the line grows with
/// its type and the gap stays (`NU_SMALL + 12` is 42 in Normal, 50 in Large).
#[inline]
pub fn line(font: u32, gap: i32) -> i32 {
    px(font) as i32 + if paneled() { (gap as f32 * panel_factor()).round() as i32 } else { gap }
}

/// A width `w` that was made to hold text of `font` px (a column of labels, a picker), grown as the type is.
#[inline]
pub fn wide(w: i32, font: u32) -> i32 {
    if scaled() {
        w * px(font) as i32 / font as i32
    } else {
        w
    }
}

/// How many pixels `font` grows by now (0 in Normal).
#[inline]
pub fn grow(font: u32) -> i32 {
    px(font) as i32 - font as i32
}

/// Where a line of `font` px sits in a row: the distance from the row's middle to the baseline (the painters'
/// `font * 7 / 20`, for the size that is painted).
#[inline]
pub fn mid(font: u32) -> i32 {
    px(font) as i32 * 7 / 20
}

/// A baseline `design` pixels below a row's middle in the design, for type of `font` px: lower by the part of the
/// type's growth that is above its baseline, so the larger type stays centred in its (taller) row.
#[inline]
pub fn base(design: i32, font: u32) -> i32 {
    design + grow(font) * 7 / 20
}

/// Which hints of a hint bar stay: `widths` are each hint's whole width (key, label and the spaces), `rank` its priority
/// (0 goes last). Whole hints go, the lowest priority first (the later one on a tie), until at most `max` are left
/// and they fit in `room` pixels. A hint keeps its word: a key alone says nothing, so a hint is shown whole or not at
/// all. The first hint stays even if it alone is too wide.
pub fn hints_that_fit(widths: &[i32], rank: &[usize], room: i32, max: usize) -> Vec<bool> {
    let mut keep = vec![true; widths.len()];
    loop {
        let (count, total) = keep.iter().zip(widths).filter(|(k, _)| **k).fold((0usize, 0i32), |(n, t), (_, w)| (n + 1, t + w));
        if count <= 1 || (count <= max && total <= room) {
            return keep;
        }
        let worst = (0..keep.len()).filter(|i| keep[*i]).max_by_key(|i| (rank[*i], *i)).unwrap_or(0);
        keep[worst] = false;
    }
}

/// Runs `paint` with the design's sizes whatever the setting: for type that belongs to a drawing of a fixed size (a
/// case's spine on the Cabinet's shelf, which is as thick as the case; a feature card's picture of a screen).
pub fn unscaled<R>(paint: impl FnOnce() -> R) -> R {
    let _fixed = fixed();
    paint()
}

/// The design's sizes until the value is dropped (`unscaled` for a whole function).
pub fn fixed() -> Fixed {
    Fixed(FIXED.with(|f| f.replace(true)))
}

pub struct Fixed(bool);

impl Drop for Fixed {
    fn drop(&mut self) {
        FIXED.with(|f| f.set(self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_paints_the_design_and_large_grows_the_reading_sizes_only() {
        set(TextSize::Normal);
        for size in [20, 21, 24, 28, 30, 36, 37, 46, 50, 67, 96, 200] {
            assert_eq!(px(size), size, "Normal is the design");
        }
        assert_eq!((row(66, 36), line(30, 12), mid(36)), (66, 42, 12));
        set(TextSize::Large);
        let pairs: Vec<(u32, u32)> = [21, 24, 28, 30, 36, 37, 46, 50, 63, 64, 67, 96, 200].iter().map(|s| (*s, px(*s))).collect();
        assert_eq!(pairs, [(21, 26), (24, 30), (28, 35), (30, 38), (36, 45), (37, 46), (46, 56), (50, 60), (63, 64), (64, 64), (67, 67), (96, 96), (200, 200)]);
        assert_eq!((row(66, 36), line(30, 12)), (76, 50));
        assert_eq!(unscaled(|| px(24)), 24);
        for s in 10..200 {
            assert!(grown_in(TextSize::Normal, s) <= grown_in(TextSize::Large, s), "{s}: the steps stay in order");
        }
        // The order of the sizes is kept: a heading never comes out smaller than the text under it.
        for s in 10..200 {
            assert!(px(s + 1) >= px(s), "{s}");
        }
        set(TextSize::Large);
        for s in 10..200 {
            assert!(px(s + 1) >= px(s), "{s}");
        }
        assert_eq!(unscaled(|| px(24)), 24, "a case's spine stays as thick as the case");
        assert_eq!(px(24), 30);
        set(TextSize::Normal);
    }

    #[test]
    fn a_wide_screen_s_pages_grow_type_rows_and_lines_together_and_large_stays_larger() {
        assert_eq!(wide_page(1240, 1080), 1.0, "the Mini V2");
        assert_eq!(wide_page(1024, 768), 1.0);
        assert_eq!(wide_page(1280, 720), 1.0, "the Smart Pro (painted at 1707x960)");
        assert!((wide_page(1920, 1080) - 1.3).abs() < 0.01 && wide_page(2400, 1080) == wide_page(1920, 1080));
        assert_eq!(wide_page(3840, 2160), 1.6, "at most");
        assert_eq!(page_factor(1440, 1440, true), SQUARE_PAGE, "the 720x720 panel, laid out at 1440x1440");
        assert_eq!(page_factor(1440, 1440, false), 1.0, "a square of another handheld keeps the design");
        assert!(!square_panel(1920, 1080) && !square_panel(1280, 960), "other canvases are never the 720x720 square");
        // The Android player's library has no device table (`device_model.rs`, no `from_override`).
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        {
            let h700 = |key: &str| crate::device::from_override(key).model;
            assert!(square_720(Some(crate::device::Model::RgRotate)) && square_720(h700("rgcubexx")), "the Rotate and the CubeXX");
            assert!(!square_720(h700("rg35xx-plus")) && !square_720(h700("rg28xx")) && !square_720(None), "the other H700s");
        }
        assert_eq!((keyboard_key(82, 1920, 1080), keyboard_key(62, 1280, 960)), (82, 62));
        set(TextSize::Normal);
        {
            let _wide = panel(wide_page(1920, 1080));
            assert_eq!((px(36), row(66, 36), line(30, 12), px(30)), (47, 86, 55, 39));
            assert_eq!(unscaled(|| px(24)), 24, "a case's spine stays as thick as the case");
            set(TextSize::Large);
            assert!(px(36) > 47 && row(66, 36) > 86, "Large is larger still: {} {}", px(36), row(66, 36));
            for s in 10..200 {
                assert!(px(s + 1) >= px(s), "{s}");
            }
            set(TextSize::Normal);
        }
        assert_eq!((px(36), row(66, 36)), (36, 66), "back to the design outside");
        let _one = panel(1.0);
        assert!(!scaled());
    }

    /// The Brick's panel is 3.2" at 1024x768: about 15.75 px a millimetre. Read at arm's length the hint bar's type wants
    /// 1.6 mm, text that is read (Body, a fact, an explanation) about 2.0 mm (the font's em), and nothing gets smaller.
    #[cfg(feature = "brick")]
    #[test]
    fn the_bricks_normal_is_readable_at_arms_length_and_never_smaller_than_the_design() {
        const PX_PER_MM: f32 = 15.75;
        let mm = |px: u32| px as f32 / PX_PER_MM;
        assert!(mm(brick_base(21)) >= 1.58, "hint bar: {} px", brick_base(21));
        assert!(mm(brick_base(28)) >= 1.95, "Body: {} px", brick_base(28));
        assert!(mm(brick_base(24)) >= 1.6, "facts and counters: {} px", brick_base(24));
        for design in [36, 37, 46, 50, 67] {
            assert_eq!(brick_base(design), design, "{design}: comfortable already");
        }
        for s in 1..200 {
            assert!(brick_base(s) >= s && brick_base(s + 1) >= brick_base(s), "{s}: sizes keep their order");
        }
    }

    /// Every handheld of ours, with its own screen (`device::Model::screen`) and the canvas it is laid out on.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    fn every_model() -> Vec<crate::device::Model> {
        use crate::device::Model;
        let mut all = vec![Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::PocketClassic, Model::Flip2, Model::Pocket6, Model::Nova, Model::Odin2, Model::Odin2Mini, Model::Odin2Portal, Model::RgDsPlus, Model::RgRotate, Model::Rg556];
        all.extend(crate::device::H700_BOARDS.iter().map(Model::H700));
        all.extend(crate::device::RK3566_BOARDS.iter().map(Model::Rk3566));
        all.extend(crate::device::RK3326_BOARDS.iter().map(Model::Rk3326));
        #[cfg(feature = "brick")]
        all.extend(crate::brick_profile::Board::ALL.into_iter().map(Model::Brick));
        all
    }

    /// "equalize the fonts". The 1080-line screens and the 720x720 square painted the design's pixels
    /// (Body 28 at 1.4-1.7 mm on the Mini V2, 1.1-1.4 on the square) while the Brick paints 2.0 mm and the Smart Pro 2.4. Every
    /// handheld whose panel size is known now paints every reading size in Normal and Large at the Brick's millimetres
    /// (within rounding), or larger where the design already is (the Smart Pro's coarser panel). A new model without a
    /// diagonal fails here.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    #[test]
    fn every_handheld_paints_type_at_the_bricks_millimetres() {
        // Handhelds whose panel size isn't known for sure: they keep the design's sizes.
        const UNKNOWN: [&str; 4] = ["rg-sp", "miniloong", "rgb10x", "eeclone"];
        let brick_mm = |size: TextSize, px: u32| grown_in(size, px).max(brick_base(px)) as f32 / BRICK_PX_PER_MM;
        for m in every_model() {
            let Some(inches) = m.panel_inches() else {
                assert!(UNKNOWN.contains(&m.key()), "{}: no panel diagonal (`Model::panel_inches`), its type can't be sized in mm", m.key());
                continue;
            };
            assert!(!UNKNOWN.contains(&m.key()), "{}: has a diagonal now, take it off the unknown list", m.key());
            let screen = m.screen();
            let logical = crate::scaled_layout::logical_size_for(screen, false);
            let density = density_for(Some(inches), screen, logical, screen);
            set_density(density);
            let px_per_mm = (screen.0 as f32).hypot(screen.1 as f32) / (inches * 25.4) * logical.0 as f32 / screen.0 as f32;
            for size in TextSize::ALL {
                set(size);
                for design in [21, 24, 28, 30, 36, 37, 46, 50] {
                    let painted = px(design);
                    let (mm, want) = (painted as f32 / px_per_mm, brick_mm(size, design));
                    let at = format!("{} ({}x{}, {inches}\"), {size:?} {design} px: {painted} px = {mm:.2} mm, the Brick {want:.2} mm", m.key(), screen.0, screen.1);
                    assert!(painted >= grown_in(size, design), "{at}: never smaller than the design");
                    if grown_in(size, design) as f32 / px_per_mm > want {
                        assert_eq!(painted, grown_in(size, design).max(brick_floor(design)), "{at}: larger than the Brick already, the design stays");
                        continue;
                    }
                    // 64 px is as large as a reading size gets (as in Large); the RG28XX's and RG34XX's growth stops at
                    // `density_max` (1.15 of 1.41 and 1.27: at most about a fifth under the Brick, with rounding).
                    if painted < 64 {
                        let least = if density == Some(density_max(logical)) { 0.78 } else { 0.97 };
                        assert!(mm >= want * least, "{at}: smaller than on the Brick");
                    }
                    assert!((painted as f32 - 1.0) / px_per_mm <= want * 1.02, "{at}: more than rounding larger than the Brick");
                }
            }
        }
        set(TextSize::Normal);
        set_density(None);
    }

    #[test]
    fn the_bricks_own_screen_keeps_its_sizes_and_an_unknown_or_other_screen_the_design() {
        set(TextSize::Normal);
        let brick = density_for(Some(3.2), (1024, 768), (1024, 768), (1024, 768));
        assert!(brick.is_some_and(|d| (d - 1.0).abs() < 0.001), "{brick:?}");
        set_density(brick);
        assert_eq!([21, 24, 28, 30, 36, 37, 46, 67].map(px), [25, 27, 31, 32, 36, 37, 46, 67], "the Brick's Normal (`brick_base`)");
        set(TextSize::Large);
        assert_eq!([21, 28, 36].map(px), [26, 35, 45], "the Brick's Large is Large");
        set(TextSize::Normal);
        // The RG35XX Plus: 640x480 at 3.5", a canvas of 1280x960 (18 px a mm).
        set_density(density_for(Some(3.5), (640, 480), (1280, 960), (640, 480)));
        assert_eq!([21, 28, 36, 37].map(px), [29, 35, 41, 42]);
        assert_eq!((row(66, 36), unscaled(|| px(28))), (66 + 5 * 6 / 5, 28), "rows grow with their type; drawings of a fixed size keep it");
        for s in 10..200 {
            assert!(px(s + 1) >= px(s), "{s}: sizes keep their order");
        }
        assert!(scaled());
        // Not the handheld's own screen (an HDMI picture), no diagonal, the Smart Pro's coarser panel: the design.
        assert_eq!(density_for(Some(3.5), (640, 480), (1920, 1080), (1920, 1080)), None);
        assert_eq!(density_for(Some(3.95), (720, 720), (1440, 1440), (1440, 1440)), density_for(Some(3.95), (720, 720), (1440, 1440), (720, 720)), "the square's 2:1 canvas painted at its own size");
        assert_eq!(density_for(Some(5.5), (1920, 1080), (3840, 2160), (3840, 2160)), None, "a 4K TV on a 1920x1080 handheld");
        assert_eq!(density_for(None, (640, 480), (1280, 960), (640, 480)), None);
        set_density(density_for(Some(4.96), (1280, 720), (1280, 720), (1280, 720)));
        assert_eq!([24, 28, 36].map(px), [24, 28, 36], "the Smart Pro (2.4 mm) keeps the design");
        set_density(None);
        assert_eq!([21, 28, 36].map(px), [21, 28, 36]);
        assert!(!scaled());
    }

    #[test]
    fn whole_hints_go_by_rank_when_the_bar_is_too_wide_or_has_too_many() {
        let (w, rank) = ([100, 120, 90, 80], [0, 1, 2, 3]);
        assert_eq!(hints_that_fit(&w, &rank, 390, 4), [true; 4], "all of them fit");
        assert_eq!(hints_that_fit(&w, &rank, 389, 4), [true, true, true, false], "the lowest rank goes, whole");
        assert_eq!(hints_that_fit(&w, &rank, 220, 4), [true, true, false, false]);
        assert_eq!(hints_that_fit(&w, &rank, 390, 3), [true, true, true, false], "never more than max");
        assert_eq!(hints_that_fit(&w, &[0, 3, 1, 2], 390, 3), [true, false, true, true], "by rank, not by place");
        assert_eq!(hints_that_fit(&w, &rank, 10, 4), [true, false, false, false], "the first stays");
        assert_eq!(hints_that_fit(&[], &[], 0, 4), Vec::<bool>::new());
    }
}
