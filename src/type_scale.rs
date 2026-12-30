//! Settings → Look → Text size: one scale for the whole type of pocket-ui's screens (docs/DESIGN.md, Type).
//!
//! The painters keep asking for the sizes of the design (Body 28, Title 37, ...); `Text` turns each into the size it
//! paints, measures, fits and wraps at ([`px`]), so every string grows by the same rule and every width a layout
//! measures is the width it gets. The layouts take their row heights and line steps from the same rule ([`row`],
//! [`line`]), so a list with larger type has taller rows and fewer of them on a page.
//!
//! **Normal** is the design, at the Brick's millimetres on every handheld whose panel size is known (`density_for`); on
//! an unknown screen [`px`] gives the size back unchanged (one thread-local read per string). **Large** sets every size
//! under 64 px 15 % larger than Normal paints it on the same screen ([`LARGE`]): on a screen without a density Body 28
//! is 32, a small note's 21 is 24, Title 37 is 43, 50 is 58; on the Brick (Normal's Body 31) Body is 36. Sizes of 64 px
//! and more (the pulled-out title, the big letter of a jump, the battery figure) are large already and stay.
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
    /// Sizes without Departure Mono's half step on 2:1 panels (`without_half_step`).
    static NO_HALF_STEP: Cell<bool> = const { Cell::new(false) };
    /// Per-thread density override for off-thread companion rendering (`with_ppi`), avoiding races on `DENSITY`.
    static DENSITY_OVERRIDE: Cell<Option<Option<f32>>> = const { Cell::new(None) };
}

/// Everything above, for a thread that paints for this one (`shelf_bake::PaintEnv`). A new `thread_local!` up there
/// belongs in here too: both functions name every field.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Env {
    system: f32,
    size: TextSize,
    fixed: bool,
    panel: f32,
    drawing: bool,
    no_half_step: bool,
    density: Option<f32>,
}

/// What this thread paints type with now.
pub fn env() -> Env {
    Env {
        system: SYSTEM.with(Cell::get),
        size: SIZE.with(Cell::get),
        fixed: FIXED.with(Cell::get),
        panel: PANEL.with(Cell::get),
        drawing: DRAWING.with(Cell::get),
        no_half_step: NO_HALF_STEP.with(Cell::get),
        density: density(),
    }
}

/// Runs `paint` with another thread's [`env`] on this one.
pub fn with_env<R>(env: Env, paint: impl FnOnce() -> R) -> R {
    type Raw = (f32, TextSize, bool, f32, bool, bool, Option<Option<f32>>);
    fn swap((system, size, fixed, panel, drawing, no_half_step, density): Raw) -> Raw {
        (
            SYSTEM.with(|c| c.replace(system)),
            SIZE.with(|c| c.replace(size)),
            FIXED.with(|c| c.replace(fixed)),
            PANEL.with(|c| c.replace(panel)),
            DRAWING.with(|c| c.replace(drawing)),
            NO_HALF_STEP.with(|c| c.replace(no_half_step)),
            DENSITY_OVERRIDE.with(|c| c.replace(density)),
        )
    }
    struct Guard(Raw);
    impl Drop for Guard {
        fn drop(&mut self) {
            swap(self.0);
        }
    }
    let Env { system, size, fixed, panel, drawing, no_half_step, density } = env;
    let _guard = Guard(swap((system, size, fixed, panel, drawing, no_half_step, Some(density))));
    paint()
}

/// `measure` with the sizes as they are but for Departure Mono's half step on 2:1 panels (`retro_screen_grid_floor`):
/// for a frame whose size is the one of its panel and text size in every style, as the hint bar's (`kit::hint_h`).
/// The half step changes how the letters inside are painted, not the frame around them.
pub fn without_half_step<R>(measure: impl FnOnce() -> R) -> R {
    let was = NO_HALF_STEP.with(|n| n.replace(true));
    let out = measure();
    NO_HALF_STEP.with(|n| n.set(was));
    out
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

/// The handhelds with a 720x720 panel: the RG Rotate (T618, 3.5"), the RG CubeXX (H700, 3.95") and the dArkOS port's
/// square boards (`darkos::BOARDS`: the Powkiddy RGB30, the square R36 models, an unknown square board). Only sizes change
/// there, not the canvas: 1440x1440 painted natively at 2:1 (docs/H700-SCALED-LAYOUT.md "CubeXX").
pub fn square_720(model: Option<crate::device::Model>) -> bool {
    match model {
        Some(crate::device::Model::RgRotate) => true,
        Some(crate::device::Model::H700(b)) => b.key == "rgcubexx" || b.key.starts_with("darkos-") && b.screen == (720, 720),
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

/// The system font scale set on this thread (`set_system_scale`).
pub fn system_scale() -> f32 {
    SYSTEM.with(|s| s.get())
}

pub fn get() -> TextSize {
    SIZE.with(|s| s.get())
}

/// Whether Large text size is active and not suppressed by `unscaled` (`FIXED`).
#[inline]
pub fn is_large_scaled() -> bool {
    get() == TextSize::Large && !FIXED.with(|f| f.get())
}

/// Whether Retro's 2:1 small-panel screen-grid floor (`retro_screen_grid_floor`) is active on this canvas.
#[inline]
fn retro_screen_grid_active() -> bool {
    !FIXED.with(|f| f.get())
        && crate::scaled_layout::step() >= 2
        && crate::font_style::get() == crate::font_style::FontStyle::Retro
}

/// Whether type is painted larger than the design right now (Large, a density, the Brick, a system font scale,
/// couch mode, or Retro's 2:1 small-panel screen-grid floor).
pub fn scaled() -> bool {
    paneled()
        || (get() != TextSize::Normal
            || SYSTEM.with(|s| s.get()) != 1.0
            || on_brick()
            || couch_mode()
            || density().is_some()
            || retro_screen_grid_active())
            && !FIXED.with(|f| f.get())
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
    let own = !EXTERNAL.load(std::sync::atomic::Ordering::Relaxed) && !crate::tv_mode::on();
    if !own {
        set_density(None);
    } else if let Some(ppi) = android_ppi() {
        // Android's handheld view: the display's own pixels a millimetre, whatever the handheld (`set_android_display`).
        set_density(density_from_ppi(ppi, logical, panel));
    } else {
        let model = crate::device::current().model;
        set_density(model.and_then(|m| density_for(m.panel_inches(), m.screen(), logical, panel)));
    }
}

/// How much denser in millimetres the canvas `logical`, shown on `panel` screen pixels of a display with `ppi` pixels an
/// inch, is than the Brick's panel (`density_for` from Android's own reading, `set_android_display`): the window's pixels are
/// the panel's, whatever part of it the window covers. At most `density_max`, as on Linux.
pub fn density_from_ppi(ppi: f32, logical: (u32, u32), panel: (u32, u32)) -> Option<f32> {
    if !ppi.is_finite() || ppi <= 0.0 || panel.0 == 0 || panel.1 == 0 || logical.0 == 0 {
        return None;
    }
    let px_per_mm = ppi / 25.4 * logical.0 as f32 / panel.0 as f32;
    Some((px_per_mm / BRICK_PX_PER_MM).min(density_max(logical)))
}

/// The pixels an inch of the display Android's handheld view is on, from what Android says about it
/// (`PocketBase.displayDensity`: `DisplayMetrics.xdpi`, `ydpi`, `densityDpi` and the display's whole size in pixels).
/// `xdpi`/`ydpi` are the panel's measured density and win where they agree (within a tenth), are not the framework's
/// placeholder pair 160/160 on another density class, stay within 0.6 to 1.67 times the density class (a user's Display size
/// setting moves the class by about a third, never that far) and make a handheld, phone or tablet of 2.5" to 14"; else the
/// density class the maker chose for its UI (`densityDpi`, made so a 160th of an inch is about one dp) stands in, under the
/// same diagonal check. None where neither reads as a real display: the design's sizes stay.
pub fn android_ppi_from(xdpi: f32, ydpi: f32, density_dpi: f32, real: (u32, u32)) -> Option<f32> {
    let diagonal = (real.0 as f32).hypot(real.1 as f32);
    let plausible = |ppi: f32| ppi.is_finite() && (100.0..=800.0).contains(&ppi) && real.0 > 0 && real.1 > 0 && (2.5..=14.0).contains(&(diagonal / ppi));
    let measured = (xdpi + ydpi) / 2.0;
    let class = density_dpi.is_finite() && density_dpi > 0.0;
    let placeholder = xdpi == 160.0 && ydpi == 160.0 && class && density_dpi != 160.0;
    let near_class = !class || (0.6..=1.67).contains(&(measured / density_dpi));
    if xdpi.is_finite() && ydpi.is_finite() && (xdpi - ydpi).abs() <= 0.1 * xdpi.max(ydpi) && !placeholder && near_class && plausible(measured) {
        return Some(measured);
    }
    plausible(density_dpi).then_some(density_dpi)
}

/// What Android said about the display (`PocketBase.displayDensity`), parsed: "xdpi,ydpi,densityDpi,width,height" and, from
/// the Activity, ",physicalWidth,physicalHeight,presentation" (the panel's own mode and Display.FLAG_PRESENTATION).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AndroidDisplay {
    pub xdpi: f32,
    pub ydpi: f32,
    pub density_dpi: f32,
    /// The display's whole size in drawable pixels, as it is turned now.
    pub size: (u32, u32),
    /// The panel's own pixels (its largest mode), where Android said them: another size than `size` is a lowered or emulated
    /// resolution, or a display partition.
    pub physical: Option<(u32, u32)>,
    /// An external display (HDMI, a cast): Android marks those for presentations. Never the built-in screen (Java leaves the
    /// default display out); a second built-in screen with the mark (allowed since Android 16) keeps the design.
    pub presentation: bool,
}

impl AndroidDisplay {
    pub fn parse(line: &str) -> Option<AndroidDisplay> {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        let number = |i: usize| parts.get(i).and_then(|p| p.parse::<f32>().ok()).unwrap_or(f32::NAN);
        let pixels = |i: usize| parts.get(i).and_then(|p| p.parse::<u32>().ok()).filter(|v| (1..=16384).contains(v));
        if parts.len() < 5 {
            return None;
        }
        Some(AndroidDisplay {
            xdpi: number(0),
            ydpi: number(1),
            density_dpi: number(2),
            size: (pixels(3)?, pixels(4)?),
            physical: pixels(5).zip(pixels(6)),
            presentation: parts.get(7).is_some_and(|p| *p == "1"),
        })
    }

    /// The pixels an inch for the drawable pixels (`android_ppi_from`). The measured `xdpi`/`ydpi` belong to the panel's own
    /// pixels: where Android draws at another resolution (`physical`, a lowered resolution setting) only the density class,
    /// made for the drawable pixels, stands in. None on an external display (`presentation`): a TV's or monitor's type keeps
    /// the design, as an HDMI picture of pocket-ui OS.
    pub fn ppi(&self) -> Option<f32> {
        if self.presentation {
            return None;
        }
        // Both edges, the panel's natural way round or turned.
        let edges = |(w, h): (u32, u32)| (w.max(h) as f32, w.min(h) as f32);
        let off = |a: f32, b: f32| (a - b).abs() > b * 0.02;
        let (long, short) = edges(self.size);
        if self.physical.map(edges).is_some_and(|(pl, ps)| off(pl, long) || off(ps, short)) {
            return android_ppi_from(f32::NAN, f32::NAN, self.density_dpi, self.size);
        }
        android_ppi_from(self.xdpi, self.ydpi, self.density_dpi, self.size)
    }
}

/// What Android said about the display (`PocketBase.displayDensity`, `AndroidDisplay::parse`), or on Linux the tests' and
/// snapshots' `POCKETUI_ANDROID_DISPLAY` in Android's profile: from now on type is sized in that display's millimetres
/// (`set_screen`). A line that doesn't read (an older Activity, a placeholder) leaves the design's sizes.
pub fn set_android_display(line: &str) -> Option<f32> {
    let ppi = AndroidDisplay::parse(line).and_then(|d| d.ppi());
    let bits = ppi.map_or(0, f32::to_bits);
    #[cfg(not(test))]
    ANDROID_PPI.store(bits, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    ANDROID_PPI.with(|d| d.store(bits, std::sync::atomic::Ordering::Relaxed));
    ppi
}

/// `set_android_display` with the line `read` gives (the Activity's `displayDensity`), one reader at a time: the start and a
/// configuration change can read it on two threads, and the later read is the one kept. An empty line (the Activity not
/// ready) changes nothing. True when the pixels an inch changed (the caller asks for a frame).
pub fn refresh_android_display(read: impl FnOnce() -> String) -> bool {
    static ORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ORDER.lock().unwrap_or_else(|e| e.into_inner());
    let line = read();
    if line.trim().is_empty() {
        return false;
    }
    let before = android_ppi();
    set_android_display(&line) != before
}

/// The display's whole size in pixels in `set_android_display`'s line, landscape or portrait as Android has it turned now.
pub fn android_display_size(line: &str) -> Option<(u32, u32)> {
    AndroidDisplay::parse(line).map(|d| d.size)
}

/// The display's pixels an inch `set_android_display` read (None: not Android's handheld view, or nothing that reads).
pub fn android_ppi() -> Option<f32> {
    #[cfg(not(test))]
    let bits = ANDROID_PPI.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let bits = ANDROID_PPI.with(|d| d.load(std::sync::atomic::Ordering::Relaxed));
    (bits != 0).then(|| f32::from_bits(bits))
}

/// The variable that gives a Linux run in Android's profile (`device::android_profile`) a display as Android describes it
/// (`set_android_display`): "xdpi,ydpi,densityDpi,width,height", e.g. the RG556's "401.9,401.9,480,1920,1080".
pub const ANDROID_DISPLAY_ENV: &str = "POCKETUI_ANDROID_DISPLAY";

#[cfg(not(test))]
static ANDROID_PPI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(test)]
thread_local! {
    static ANDROID_PPI: std::sync::atomic::AtomicU32 = const { std::sync::atomic::AtomicU32::new(0) };
}

/// The pixels an inch of the second display the console deck is painted for (Android's lower panel of a dual-screen
/// handheld, `second_display::Panel::ppi`); None: the deck's type follows the shelf's screen, as on the RG DS Plus.
pub fn set_second_ppi(ppi: Option<f32>) {
    let bits = ppi.filter(|p| p.is_finite() && *p > 0.0).map_or(0, f32::to_bits);
    #[cfg(not(test))]
    SECOND_PPI.store(bits, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    SECOND_PPI.with(|d| d.store(bits, std::sync::atomic::Ordering::Relaxed));
}

/// What `set_second_ppi` set.
pub fn second_ppi() -> Option<f32> {
    #[cfg(not(test))]
    let bits = SECOND_PPI.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let bits = SECOND_PPI.with(|d| d.load(std::sync::atomic::Ordering::Relaxed));
    (bits != 0).then(|| f32::from_bits(bits))
}

/// `paint` with the type sized in the second display's millimetres (`second_ppi`) for a canvas `logical` shown on `panel`
/// pixels of it, the shelf's own density back afterwards. Without a second display's ppi `paint` runs as it is. True as
/// the second value when the second display's millimetres were used.
pub fn on_second_display<R>(logical: (u32, u32), panel: (u32, u32), paint: impl FnOnce() -> R) -> (R, bool) {
    let Some(ppi) = second_ppi() else { return (paint(), false) };
    let before = density();
    set_density(density_from_ppi(ppi, logical, panel));
    let out = paint();
    set_density(before);
    (out, true)
}

/// The variable that gives a deck snapshot the lower panel's density as Android reports it: "xdpi,ydpi,densityDpi", e.g.
/// the Retroid Pocket Duo's 4.5" 1280x960 "355.6,355.6,360".
pub const SECOND_DISPLAY_ENV: &str = "POCKETUI_ANDROID_SECOND_DISPLAY";

#[cfg(not(test))]
static SECOND_PPI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(test)]
thread_local! {
    static SECOND_PPI: std::sync::atomic::AtomicU32 = const { std::sync::atomic::AtomicU32::new(0) };
}

static EXTERNAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The picture went to an external output (`true`) or came back to the handheld's panel (`App::display_changed`); the
/// next frame's `set_screen` sizes the type for it.
pub fn set_external_output(on: bool) {
    EXTERNAL.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The picture is on an external output (a TV) now (`set_external_output`).
pub fn external_output() -> bool {
    EXTERNAL.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(not(test))]
static COUCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    static COUCH: std::sync::atomic::AtomicBool = const { std::sync::atomic::AtomicBool::new(false) };
}

/// Auto-Dock couch text mode: enables the 3-metre minimum small-type floor (`brick_base`, same as Android TV)
/// on docked TVs (both 720p and 1080p) at crisp 1:1 native scale without activating remote-only TV mode.
pub fn set_couch_mode(on: bool) {
    #[cfg(not(test))]
    COUCH.store(on, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    COUCH.with(|c| c.store(on, std::sync::atomic::Ordering::Relaxed));
}

/// Whether Auto-Dock couch text mode is active (`set_couch_mode`).
pub fn couch_mode() -> bool {
    #[cfg(not(test))]
    return COUCH.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    COUCH.with(|c| c.load(std::sync::atomic::Ordering::Relaxed))
}

/// The Android player's library has no Linux model table (`device_model.rs`), so it sizes type from Android's own
/// display density (`set_android_display`, `PocketBase.displayDensityOf`), as the handheld view does.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn set_screen(logical: (u32, u32), panel: (u32, u32)) {
    set_density(android_ppi().and_then(|ppi| density_from_ppi(ppi, logical, panel)));
}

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

/// Runs `paint` with `density()` overridden for a display at `ppi` on the current thread only, without
/// touching the process-global `DENSITY` or `SECOND_PPI` atomics used by the main UI/GL thread.
pub fn with_ppi<R>(ppi: Option<f32>, logical: (u32, u32), panel: (u32, u32), paint: impl FnOnce() -> R) -> R {
    struct Guard(Option<Option<f32>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            DENSITY_OVERRIDE.with(|o| o.set(self.0));
        }
    }
    let density = ppi.and_then(|p| density_from_ppi(p, logical, panel));
    let _guard = Guard(DENSITY_OVERRIDE.with(|o| o.replace(Some(density))));
    paint()
}

/// The density `set_density` set (or the current thread's `with_ppi` override).
#[inline]
pub fn density() -> Option<f32> {
    if let Some(overridden) = DENSITY_OVERRIDE.with(|o| o.get()) {
        return overridden;
    }
    #[cfg(not(test))]
    let bits = DENSITY.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let bits = DENSITY.with(|d| d.load(std::sync::atomic::Ordering::Relaxed));
    (bits != 0).then(|| f32::from_bits(bits))
}

/// The size the Brick paints `px` at in `size` (Normal `brick_base`, Large `brick_large`), in this screen's pixels
/// (`density`): the same millimetres as on the Brick. 0 where no density is known and for
/// 64 px and more (large already, as in Large); never past 64. Also 0 on a page whose factor (`panel`) is at least the
/// density: the 720x720 square's pages are 1.3 times the design already (`SQUARE_PAGE`, its density is 1.29), and adding
/// half of the density's growth on top ran the Add games page's tiles into each other in German Large.
#[inline]
fn in_brick_mm(px: u32, size: TextSize) -> u32 {
    match density().filter(|d| !(paneled() && panel_factor() >= *d) && !DRAWING.with(|g| g.get())) {
        Some(d) if px < 64 => {
            let on_brick = if size == TextSize::Large { brick_large(px) } else { brick_base(px) };
            ((on_brick as f32 * d).round() as u32).min(64)
        }
        _ => 0,
    }
}

/// The Brick's Large for a design size `px`: 15 % over its Normal (`brick_base`), never more than the Large before that
/// rule (a quarter over the design or its Normal, whichever is larger).
fn brick_large(px: u32) -> u32 {
    grown_in(TextSize::Large, brick_base(px)).min(quarter_more(px).max(brick_base(px)))
}

/// The Large before it became 15 % over Normal: a quarter over the design, at most 10 px more, never past 64.
fn quarter_more(px: u32) -> u32 {
    if px >= 64 { px } else { ((px * 5 + 2) / 4).min(px + 10).min(64) }
}

/// On 2:1 small panels (`step >= 2`, e.g. 640x480), Retro pixel fonts snap to their pixel grid (`text::on_screen_grid`
/// for Departure Mono, `on_grid` for Pixelify Sans), so a size just under a step paints a whole step smaller. The
/// smallest scaled size that reaches the step a design size should have: raising it here keeps `Text`, `line()`, `row()`
/// and `wide()` in sync.
/// - Large (`design >= 28`): two screen pixels per font pixel (16 px Departure capitals, 14 px Pixelify).
/// - Normal in Pixelify (`design >= 36`: Settings rows, list views, Search, Game Card headings): two screen pixels; below
///   that it is one and a half (10.5 px capitals), which `on_grid` reaches from about 26 on its own.
/// - Normal in Departure Mono (`design >= 24`: rows, headings, descriptions, the hint bar, Home's lines, and a footer
///   explanation a step smaller, `title_block::smaller(kit::SMALL)` = 25): one and a half (12 px capitals). One screen pixel (8 px) was too small to read on a 4" 640x480 panel, and two made every row and
///   heading as large as Large's (the RG40XX V, a tester's photos of 0.11.1).
#[inline]
fn retro_screen_grid_floor(design: u32) -> u32 {
    // Vietnamese keeps its fitted sizes: no floor.
    if !retro_screen_grid_active() || crate::i18n::current() == crate::i18n::Lang::Vi {
        return 0;
    }
    let step = crate::scaled_layout::step();
    let Some(body) = crate::font_style::FontStyle::Retro.fitted().and_then(|f| f.body.as_ref()) else {
        return 0;
    };
    if body.grid <= 0.0 || body.scale <= 0.0 {
        return 0;
    }
    let large = get() == TextSize::Large;
    // Screen pixels per font pixel this design size reaches at least.
    let screens = match (large, body.screen_grid) {
        (true, _) if design >= 28 => 2.0,
        (false, false) if design >= 36 => 2.0,
        (_, true) if design >= 24 && !NO_HALF_STEP.with(|n| n.get()) => crate::text::HALF_STEP,
        _ => return 0,
    };
    // The canvas pixels per font pixel (`px * scale * grid`) from which the face paints that step: Departure
    // (`screen_grid`) takes two screen pixels past one and a half (`text::on_screen_grid`), its half step and
    // Pixelify every step from half a canvas pixel under it (`on_grid`'s rounding).
    let threshold = if body.screen_grid && screens >= 2.0 { 1.5 * step as f32 } else { screens * step as f32 - 0.5 };
    (threshold / (body.scale * body.grid)).floor() as u32 + 1
}

/// The size `Text` paints a design size `px` at.
#[inline]
pub fn px(px: u32) -> u32 {
    if paneled() {
        // A wide or square page: the factor and half of what the text size adds. Its Large keeps the size it had before
        // Large became 15 % over Normal (`old_large_sized`): the factor enlarges these pages already, their Large was
        // never more than about a tenth over Normal, and their fixed steps are fitted at it.
        let large = get() == TextSize::Large && !FIXED.with(|f| f.get());
        wide_px(px, if large { old_large_sized(px) } else { in_normal_sized(px) }).max(retro_screen_grid_floor(px))
    } else {
        sized_px(px)
    }
}

/// Large as it was before it became 15 % over Normal, for the design's `px` on this screen: a quarter over the design,
/// at most 10 px and never past 64, or the screen's floors where those are larger. A wide or square page's Large
/// (`wide_px` adds half of it) and the most Large grows to anywhere (`sized_px`): every layout was fitted at it.
fn old_large_sized(px: u32) -> u32 {
    if px >= 64 {
        // Large already; Android's font preference can still be larger (as in Normal, `sized_px`).
        return px.max(SYSTEM.with(|s| (px as f32 * s.get()).round() as u32));
    }
    let grown = quarter_more(px);
    let floor = if crate::tv_mode::on() || couch_mode() { brick_base(px).max(brick_floor(px)) } else { brick_floor(px) };
    let brick_mm = match density().filter(|d| !(paneled() && panel_factor() >= *d) && !DRAWING.with(|g| g.get())) {
        Some(d) => ((grown.max(brick_base(px)) as f32 * d).round() as u32).min(64),
        None => 0,
    };
    grown.max(floor).max(brick_mm).max(SYSTEM.with(|s| (px as f32 * s.get()).round() as u32))
}

/// `sized_px` in Normal, whatever the text size in use.
#[inline]
pub(crate) fn in_normal_sized(px: u32) -> u32 {
    SIZE.with(|s| {
        let size = s.replace(TextSize::Normal);
        let normal = sized_px(px);
        s.set(size);
        normal
    })
}

/// A wide page's size for the design's `px` that the text size makes `sized` (`panel`): the design's size times the
/// factor, and half of what the text size adds on top (36 px: 47 in Normal, 51 in Large). The whole of it times the
/// factor (58 in Large) ran the pages' fixed steps into each other (the pause menu's notes, the Status labels).
#[inline]
fn wide_px(px: u32, sized: u32) -> u32 {
    (px as f32 * panel_factor()).round() as u32 + sized.saturating_sub(px) / 2
}

/// `px` without a wide page's factor (`panel`).
#[inline]
fn sized_px(px: u32) -> u32 {
    let tv = crate::tv_mode::on() || couch_mode();
    // Inside `paneled()` (e.g. 720x720 `SQUARE_PAGE`), `px()` applies `retro_screen_grid_floor` after `wide_px`
    // so pages already above the 2x threshold do not double-grow.
    let retro_floor = if paneled() { 0 } else { retro_screen_grid_floor(px) };
    if (get() != TextSize::Normal || SYSTEM.with(|s| s.get()) != 1.0 || on_brick() || tv || density().is_some() || retro_floor > 0) && !FIXED.with(|f| f.get()) {
        // Normal on this screen: on the Brick no size is smaller than its Normal (`brick_base`), a TV has the same floor,
        // every other handheld paints at least the Brick's millimetres (`in_brick_mm`). Large grows from that (`LARGE`),
        // so it is as much larger on every screen.
        let floor = if tv { brick_base(px).max(brick_floor(px)) } else { brick_floor(px) };
        // A screen coarser than the Brick keeps the design in Normal; its Large still reaches the Brick's Large in
        // millimetres. Large never grows past the Large before this rule (`old_large_sized`): the small notes, which a
        // floor had raised in Normal already, keep their size, and every layout fitted at that Large still fits.
        // Android's font preference and the in-app size don't add up: the larger of the two (`set_system_scale`; a
        // system font of 1.25 and more picks Large, android/src/play_cards.rs).
        let system = SYSTEM.with(|s| (px as f32 * s.get()).round() as u32);
        let normal = px.max(floor).max(in_brick_mm(px, TextSize::Normal));
        if get() == TextSize::Large {
            grown_in(TextSize::Large, normal)
                .max(in_brick_mm(px, TextSize::Large))
                .max(system)
                .min(old_large_sized(px))
                .max(normal)
                .max(retro_floor)
        } else {
            normal.max(system).max(retro_floor)
        }
    } else {
        px
    }
}

/// How much larger Large is than Normal on the same screen, at most as large as Large was before (`old_large_sized`). A
/// quarter over the design read as huge for lists and titles on a 4" 640x480 panel; 15 % over that screen's Normal is
/// comfortably bigger.
pub const LARGE: f32 = LARGE_TWENTIETHS as f32 / 20.0;
const LARGE_TWENTIETHS: u32 = 23;

/// `px`, a size as Normal paints it on this screen, in `size`: Large `LARGE` times it, rounded; never past 64 px, and
/// nothing from 64 px up (large already).
pub fn grown_in(size: TextSize, px: u32) -> u32 {
    if px >= 64 {
        return px;
    }
    match size {
        TextSize::Normal => px,
        // `LARGE` in whole twentieths, rounded half up (30 is 35: in f32 it was 34.4999).
        TextSize::Large => ((px * LARGE_TWENTIETHS + 10) / 20).clamp(px, 64),
    }
}

/// A row of a list that was `h` pixels high around type of `font` px: taller by the type's growth and a fifth of it
/// again for the air around it (Settings' 66 px rows at 36 px are 76 in Large). `h` itself in Normal.
#[inline]
pub fn row(h: i32, font: u32) -> i32 {
    // A wide or square page's Large is the Large before (`px`): its rows too (the square's Settings row 91 in Large).
    let sized = if paneled() && get() == TextSize::Large && !FIXED.with(|f| f.get()) { old_large_sized(font) } else { sized_px(font) };
    let air = (sized as i32 - font as i32) * 6 / 5;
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

/// The size of a pixel-art symbol drawn `design` px high beside type of `font` px (Settings' category symbols, 16 px art
/// at twice its pixels), on whole multiples of `art` so the art stays crisp: in Normal the multiple nearest to `design`
/// grown as Normal's type is on this screen (its density, a wide page; half way rounds down, so the RG35XX Plus, the
/// Brick and the 4" panels keep the design's 32), in Large one step of the art more (32 is 48), never smaller than
/// `design`. The symbols stood at 32 px beside Large type of 45 to 60 px: on a 4" 640x480 panel 2 mm, half the height
/// of the title beside them.
pub fn symbol(design: i32, font: u32, art: i32) -> i32 {
    let art = art.max(1);
    let grown = design * in_normal(font) as i32 / font.max(1) as i32;
    let steps = ((2 * grown + art - 1) / (2 * art)).max(1);
    let large = get() == TextSize::Large && !FIXED.with(|f| f.get());
    ((steps + i32::from(large)) * art).max(design)
}

/// The size `px` paints `font` at in Normal text on this screen (its density, the Brick's floors, a wide page).
fn in_normal(font: u32) -> u32 {
    SIZE.with(|s| {
        let size = s.replace(TextSize::Normal);
        let normal = px(font);
        s.set(size);
        normal
    })
}

/// How many pixels Large adds to `font` over this screen's Normal (0 in Normal): for a part whose size in Normal is
/// tuned per screen already (Settings' L1 and R1 keys on the Brick and the RG35XX Plus) and that grows with Large only.
pub fn large_grow(font: u32) -> i32 {
    px(font) as i32 - in_normal(font) as i32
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
        assert_eq!(pairs, [(21, 24), (24, 28), (28, 32), (30, 35), (36, 41), (37, 43), (46, 53), (50, 58), (63, 64), (64, 64), (67, 67), (96, 96), (200, 200)]);
        assert_eq!((row(66, 36), line(30, 12)), (72, 47));
        for s in 10..200 {
            assert!(grown_in(TextSize::Normal, s) <= grown_in(TextSize::Large, s), "{s}: the steps stay in order");
        }
        // The order of the sizes is kept: a heading never comes out smaller than the text under it.
        for mode in [TextSize::Normal, TextSize::Large] {
            set(mode);
            for s in 10..200 {
                assert!(px(s + 1) >= px(s), "{mode:?} at {s}");
            }
        }
        assert_eq!(unscaled(|| px(24)), 24, "a case's spine stays as thick as the case");
        assert_eq!(px(24), 28);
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

    /// `px` in Normal, whatever the text size in use.
    fn px_normal(design: u32) -> u32 {
        let size = get();
        set(TextSize::Normal);
        let normal = px(design);
        set(size);
        normal
    }

    /// Every handheld of ours, with its own screen (`device::Model::screen`) and the canvas it is laid out on.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    fn every_model() -> Vec<crate::device::Model> {
        use crate::device::Model;
        let mut all = vec![Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::PocketClassic, Model::Flip2, Model::Pocket6, Model::Nova, Model::Odin2, Model::Odin2Mini, Model::Odin2Portal, Model::RgDsPlus, Model::RgRotate, Model::Rg556, Model::RgVitaPro];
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
        let brick_mm = |size: TextSize, px: u32| if size == TextSize::Large { brick_large(px) } else { brick_base(px) } as f32 / BRICK_PX_PER_MM;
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
                        // Larger than the Brick already: the design's size (in Large 15 % over this screen's Normal), never
                        // more than its Large before (`old_large_sized`).
                        let before = if size == TextSize::Large { quarter_more(design) } else { design };
                        assert!(painted <= before.max(brick_floor(design)).max(px_normal(design)), "{at}: larger than the Brick already, no larger than before");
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
        assert_eq!([21, 28, 36].map(px), [26, 35, 41], "the Brick's Large: 15 % over its Normal, never past the Large before (a note 26)");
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

    /// Settings' category symbols (16 px art at 32) beside type of 28 px: the design's size in Normal, half the art
    /// larger in Large, and on a dense screen as its type grows; never between whole
    /// multiples of the art, never smaller than the design.
    #[test]
    fn symbols_beside_type_grow_with_it_on_whole_steps_of_their_art() {
        set_density(None);
        set(TextSize::Normal);
        assert_eq!(symbol(32, 28, 16), 32, "Normal on a screen without a density: the design");
        set(TextSize::Large);
        assert_eq!(symbol(32, 28, 16), 48, "Large: a step of its art larger");
        // The RG40XX V (4", 640x480 on 1280x960): the Brick's millimetres without growth.
        set_density(density_for(Some(4.0), (640, 480), (1280, 960), (640, 480)));
        set(TextSize::Normal);
        assert_eq!(symbol(32, 28, 16), 32);
        set(TextSize::Large);
        assert_eq!(symbol(32, 28, 16), 48, "Large on the RG40XX V");
        // The RG35XX Plus (3.5", 640x480 on 1280x960): its Normal type is a quarter over the design in pixels, the half
        // way between two steps of the art: its symbols stay as they were.
        set_density(density_for(Some(3.5), (640, 480), (1280, 960), (640, 480)));
        set(TextSize::Normal);
        assert_eq!(symbol(32, 28, 16), 32, "Normal on the RG35XX Plus");
        set(TextSize::Large);
        assert_eq!(symbol(32, 28, 16), 48, "Large on the RG35XX Plus");
        assert_eq!(unscaled(|| symbol(32, 28, 16)), 32, "a drawing of a fixed size keeps the design's");
        for size in TextSize::ALL {
            set(size);
            for (design, font) in [(32, 28), (24, 30), (40, 36), (16, 21)] {
                let s = symbol(design, font, 16);
                assert!(s >= design, "{size:?}: {design} beside {font} px gave {s}, smaller than the design");
                assert!(s % 16 == 0 || s == design, "{size:?}: {design} beside {font} px gave {s}, between steps of the art");
            }
        }
        set(TextSize::Normal);
        set_density(None);
        assert_eq!(symbol(24, 30, 16), 24, "a design between steps of the art keeps its size in Normal");
    }

    /// Android handhelds (and what else runs the handheld view) as Android describes their displays (`PocketBase.displayDensity`):
    /// name, the panel's pixels an inch from its maker's diagonal, a density class, the size in pixels as the view is turned.
    /// The density classes are the likely ones (none measured yet); the measured `xdpi` decides on all of them.
    const ANDROID_DISPLAYS: [(&str, f32, f32, (u32, u32)); 13] = [
        ("Anbernic RG556 (5.48\" AMOLED)", 402.0, 480.0, (1920, 1080)),
        ("Anbernic RG Rotate (3.5\")", 290.9, 320.0, (720, 720)),
        ("Retroid Pocket 5 (5.5\")", 400.5, 480.0, (1920, 1080)),
        ("Retroid Pocket Flip 2 (5.5\")", 400.5, 480.0, (1920, 1080)),
        ("Retroid Pocket Mini V2 (3.92\")", 419.5, 400.0, (1240, 1080)),
        ("Retroid Pocket Classic (3.92\")", 419.5, 400.0, (1080, 1240)),
        ("AYN Odin 2 Portal (7\")", 314.7, 320.0, (1920, 1080)),
        ("AYN Odin 2 Mini (5\")", 440.6, 400.0, (1920, 1080)),
        ("AYN Thor, upper screen (6\")", 367.2, 400.0, (1920, 1080)),
        ("AYN Thor, lower screen (3.92\")", 419.5, 400.0, (1240, 1080)),
        ("phone 6.3\" 2400x1080", 417.8, 420.0, (2400, 1080)),
        ("phone 6.8\" 3120x1440", 505.0, 560.0, (3120, 1440)),
        ("tablet 10.1\" 1920x1200", 224.2, 240.0, (1920, 1200)),
    ];

    #[test]
    fn android_s_display_reading_takes_the_measured_density_and_leaves_placeholders_out() {
        assert_eq!(android_ppi_from(402.0, 401.0, 480.0, (1920, 1080)), Some(401.5), "xdpi and ydpi, the RG556's");
        assert_eq!(android_ppi_from(160.0, 160.0, 480.0, (1920, 1080)), Some(480.0), "a placeholder of 160: the density class");
        assert_eq!(android_ppi_from(0.0, 0.0, 320.0, (720, 720)), Some(320.0), "nothing measured");
        assert_eq!(android_ppi_from(402.0, 201.0, 480.0, (1920, 1080)), Some(480.0), "the axes disagree");
        assert_eq!(android_ppi_from(f32::NAN, 400.0, 400.0, (1240, 1080)), Some(400.0));
        assert_eq!(android_ppi_from(1000.0, 1000.0, 0.0, (1920, 1080)), None, "a 2.2\" 1920x1080 isn't a display, nor a class of 0");
        assert_eq!(android_ppi_from(40.0, 40.0, 40.0, (1920, 1080)), None, "a 55\" TV: the design");
        assert_eq!(android_ppi_from(160.0, 160.0, 320.0, (720, 720)), Some(320.0), "the placeholder pair on the RG Rotate's square");
        assert_eq!(android_ppi_from(160.0, 160.0, 160.0, (1280, 800)), Some(160.0), "a real 160 ppi tablet");
        assert_eq!(android_ppi_from(402.0, 402.0, 360.0, (1920, 1080)), Some(402.0), "a user's smaller Display size keeps the measured density");
        assert_eq!(android_ppi_from(402.0, 402.0, 600.0, (1920, 1080)), Some(402.0), "and a larger one");
        assert_eq!(android_ppi_from(166.0, 166.0, 160.0, (1920, 1080)), Some(166.0), "a 13.3\" monitor: its own, coarser than the Brick (the design)");
        let display = |line: &str| AndroidDisplay::parse(line).and_then(|d| d.ppi());
        assert_eq!(display("402,402,480,1920,1080,1920,1080,0"), Some(402.0), "the Activity's whole line");
        assert_eq!(display("402,402,480,1080,1920,1920,1080,0"), Some(402.0), "turned: the mode is the panel's natural way round");
        assert_eq!(display("505,505,420,2340,1080,3120,1440,0"), Some(420.0), "a lowered resolution: the class, made for the drawn pixels");
        assert_eq!(display("402,402,480,1920,1080,1920,1080,1"), None, "an external display (presentation): the design");
        assert_eq!(display("402,402,480,1920,900,1920,1080,0"), Some(480.0), "a partition of the panel: the class");
        assert_eq!(display("402,402,480,1920,1080,1080,1920,0"), Some(402.0), "the mode the other way round");
        assert_eq!(AndroidDisplay::parse("402,402,480,inf,1080"), None);
        assert_eq!(AndroidDisplay::parse("402,402,480,1920.5,1080"), None, "whole pixels only");
        assert_eq!(AndroidDisplay::parse("402,402,480,99999,1080"), None);
        assert_eq!(set_android_display("401.9,401.9,480,1920,1080"), Some(401.9));
        assert_eq!(android_ppi(), Some(401.9));
        assert_eq!(android_display_size("401.9,401.9,480,1920,1080"), Some((1920, 1080)));
        assert!(refresh_android_display(|| "290.9,290.9,320,720,720".into()), "another display: a frame is asked for");
        assert!(!refresh_android_display(|| "290.9,290.9,320,720,720".into()), "the same one: nothing to do");
        assert!(!refresh_android_display(String::new), "the Activity not ready: the reading stays");
        assert_eq!(android_ppi(), Some(290.9));
        for broken in ["", "401.9,401.9,480", "a,b,c,d,e", "401.9,401.9,480,0,0"] {
            assert_eq!(set_android_display(broken), None, "{broken:?}");
            assert_eq!(android_ppi(), None, "{broken:?}: the design's sizes");
        }
        assert_eq!(android_display_size("1,1,1,0,1080"), None);
    }

    /// pocket-ui for Android's handheld view (05.12.2026: the design's sizes on every Android handheld) paints type at the
    /// Brick's millimetres from the display's own density, as pocket-ui OS does from its model table: every reading size in
    /// Normal and Large within rounding of the Brick, or the design where that is larger already (the Odin 2 Portal's 7"), the
    /// RG Rotate's square at the 1.3 cap as on Linux. Phones and tablets in the handheld view follow the same rule.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    #[test]
    fn android_s_handheld_view_paints_type_at_the_bricks_millimetres_from_the_display_s_density() {
        let brick_mm = |size: TextSize, px: u32| if size == TextSize::Large { brick_large(px) } else { brick_base(px) } as f32 / BRICK_PX_PER_MM;
        for (name, ppi, class, panel) in ANDROID_DISPLAYS {
            assert_eq!(set_android_display(&format!("{ppi},{ppi},{class},{},{}", panel.0, panel.1)), Some(ppi), "{name}");
            let logical = crate::scaled_layout::logical_size_for(panel, true);
            set_screen(logical, panel);
            let density = density();
            assert_eq!(density, density_from_ppi(ppi, logical, panel), "{name}: the display's density, no model of ours");
            let px_per_mm = ppi / 25.4 * logical.0 as f32 / panel.0 as f32;
            for size in TextSize::ALL {
                set(size);
                for design in [21, 24, 28, 30, 36, 37, 46, 50] {
                    let painted = px(design);
                    let (mm, want) = (painted as f32 / px_per_mm, brick_mm(size, design));
                    let at = format!("{name} ({}x{} on {}x{}), {size:?} {design} px: {painted} px = {mm:.2} mm, the Brick {want:.2} mm", panel.0, panel.1, logical.0, logical.1);
                    assert!(painted >= grown_in(size, design), "{at}: never smaller than the design");
                    // What the text size makes of this screen's own Normal: Large is 15 % over it, at most the Large before.
                    let own = if size == TextSize::Large {
                        let normal = in_normal(design);
                        grown_in(TextSize::Large, normal).min(old_large_sized(design)).max(normal)
                    } else {
                        grown_in(size, design)
                    };
                    if own as f32 / px_per_mm > want {
                        assert_eq!(painted, own, "{at}: larger than the Brick already, the size's own stays");
                        continue;
                    }
                    if painted < 64 {
                        let least = if density == Some(density_max(logical)) { 0.85 } else { 0.97 };
                        assert!(mm >= want * least, "{at}: smaller than on the Brick");
                    }
                    assert!(painted <= own || (painted as f32 - 1.0) / px_per_mm <= want * 1.02, "{at}: more than rounding larger than the Brick");
                }
            }
        }
        set(TextSize::Normal);
        // The numbers the manual and docs/DESIGN.md name: Body 28 in Normal.
        let body = |line: &str| {
            set_android_display(line);
            let panel = android_display_size(line).unwrap();
            set_screen(crate::scaled_layout::logical_size_for(panel, true), panel);
            px(28)
        };
        assert_eq!(body("290.9,290.9,320,720,720"), 40, "the RG Rotate: 1.3, as pocket-ui OS paints it");
        assert_eq!(body("402,402,480,1920,1080"), 31, "the RG556: the Brick's own Normal");
        assert_eq!(body("419.5,419.5,400,1240,1080"), 33, "the Mini V2, as pocket-ui OS paints it");
        assert_eq!(body("314.7,314.7,320,1920,1080"), 28, "the Odin 2 Portal: larger than the Brick already");
        // Nothing that reads: the design, as before.
        assert_eq!(body("0,0,0,1920,1080"), 28);
        set_density(None);
        set_android_display("");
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

    #[test]
    fn retro_normal_lifts_rows_and_headings_to_2x_on_640x480_while_staying_more_compact_than_large() {
        use crate::font_style::{self, FontStyle, RetroLetters};
        // 4" 640x480 (RG40XX V, density 1.0) and generic 640x480 (density None), both step = 2. Departure Mono's Normal
        // lifts rows, headings and notes from 24 to its half step (one and a half screen pixels, 34 px), never to
        // Large's two (41 px); Pixelify's Normal lifts rows and headings to two (39 px).
        let rg40 = density_for(Some(4.0), (640, 480), (1280, 960), (640, 480));
        for (letters, floor_2x, rows_to, notes_to) in [(RetroLetters::Departure, 41u32, 34u32, 34u32), (RetroLetters::Pixelify, 39u32, 39u32, 0u32)] {
            let _style = font_style::for_this_thread(FontStyle::Retro, letters);
            for dens in [rg40, None] {
                crate::scaled_layout::set_step((1280, 960), (640, 480));
                set_density(dens);
                set(TextSize::Normal);
                assert!(px(36) >= rows_to, "{letters:?} dens={dens:?}: Normal row 36 was {}, expected >= {rows_to}", px(36));
                assert!(px(37) >= rows_to, "{letters:?} dens={dens:?}: Normal heading 37 was {}, expected >= {rows_to}", px(37));
                assert!([24, 25, 26, 28, 30].iter().all(|d| px(*d) >= notes_to), "{letters:?} dens={dens:?}: Normal notes {:?}, expected >= {notes_to}", [24, 25, 26, 28, 30].map(px));
                assert!(px(28) < floor_2x, "{letters:?} dens={dens:?}: Normal body 28 ({}) must stay below 2x floor {floor_2x}", px(28));
                assert!(px(30) < floor_2x, "{letters:?} dens={dens:?}: Normal blurb 30 ({}) must stay below 2x floor {floor_2x}", px(30));
                if letters == RetroLetters::Departure {
                    assert!(px(36) < floor_2x && px(37) < floor_2x, "{letters:?} dens={dens:?}: Normal rows {} and headings {} under Large's step {floor_2x}", px(36), px(37));
                }
                assert!(row(66, 36) >= 66 + (rows_to as i32 - 36) * 6 / 5, "{letters:?}: row height follows 36 floor");
                assert_eq!(unscaled(|| px(36)), 36, "{letters:?}: unscaled stays fixed");
                assert!(scaled(), "{letters:?}: scaled() reflects active 2x floor");

                let normals: Vec<u32> = (10..200).map(px).collect();
                for w in normals.windows(2) {
                    assert!(w[1] >= w[0], "{letters:?} Normal monotonic: {} -> {}", w[0], w[1]);
                }

                set(TextSize::Large);
                assert!(px(28) >= floor_2x, "{letters:?} dens={dens:?}: Large body 28 was {}, expected >= {floor_2x}", px(28));
                assert!(px(30) >= floor_2x, "{letters:?} dens={dens:?}: Large blurb 30 was {}, expected >= {floor_2x}", px(30));
                let larges: Vec<u32> = (10..200).map(px).collect();
                for (i, (&n, &l)) in normals.iter().zip(&larges).enumerate() {
                    assert!(l >= n, "{letters:?} s={}: Large {l} < Normal {n}", i + 10);
                }
                for w in larges.windows(2) {
                    assert!(w[1] >= w[0], "{letters:?} Large monotonic: {} -> {}", w[0], w[1]);
                }
            }
            // Native high-res panels (step = 1) must stay unchanged vs Barlow.
            for (panel, inches) in [((1024, 768), Some(3.2)), ((1280, 720), Some(4.96)), ((1920, 1080), Some(5.48)), ((2560, 1600), None)] {
                crate::scaled_layout::set_step(panel, panel);
                set_density(density_for(inches, panel, panel, panel));
                for size in TextSize::ALL {
                    set(size);
                    let retro_vals = [21, 28, 30, 36, 37, 46, 50].map(px);
                    let barlow_vals = {
                        let _b = font_style::for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
                        [21, 28, 30, 36, 37, 46, 50].map(px)
                    };
                    assert_eq!(retro_vals, barlow_vals, "{letters:?} {panel:?} {size:?}: native step=1 must match Barlow");
                }
            }
        }
        // Barlow at 640x480 must remain untouched.
        {
            let _barlow = font_style::for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
            crate::scaled_layout::set_step((1280, 960), (640, 480));
            set_density(rg40);
            set(TextSize::Normal);
            assert_eq!([28, 30, 36, 37].map(px), [31, 32, 36, 37]);
        }
        set(TextSize::Normal);
        set_density(None);
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    /// Vietnamese in Retro (written in Departure Mono, whichever letters Settings says) gets no 2x floor on the 2:1 small
    /// panels: every size is the one Barlow gets there, Normal and Large, on 640x480 and on the 720x720 square. English
    /// on the same panels does get it.
    #[test]
    fn vietnamese_in_retro_gets_no_2x_floor_on_640x480_or_720x720() {
        use crate::font_style::{self, FontStyle, RetroLetters};
        let panels = [
            ((1280, 960), (640, 480), density_for(Some(4.0), (640, 480), (1280, 960), (640, 480))),
            ((1280, 960), (640, 480), None),
            ((1440, 1440), (720, 720), density_for(Some(3.92), (720, 720), (1440, 1440), (720, 720))),
        ];
        let designs: Vec<u32> = (10..80).collect();
        for (canvas, screen, dens) in panels {
            crate::scaled_layout::set_step(canvas, screen);
            set_density(dens);
            for size in TextSize::ALL {
                set(size);
                let barlow: Vec<u32> = {
                    let _b = font_style::for_this_thread(FontStyle::Barlow, RetroLetters::Departure);
                    designs.iter().map(|d| px(*d)).collect()
                };
                for letters in [RetroLetters::Departure, RetroLetters::Pixelify] {
                    let _style = font_style::for_this_thread(FontStyle::Retro, letters);
                    let vi: Vec<u32> = {
                        let _vi = crate::i18n::for_this_thread(crate::i18n::Lang::Vi);
                        designs.iter().map(|d| px(*d)).collect()
                    };
                    assert_eq!(vi, barlow, "{screen:?} {size:?} {letters:?}: Vietnamese in Retro as in Barlow");
                    if letters == RetroLetters::Departure && screen == (640, 480) && size == TextSize::Normal {
                        let en = {
                            let _en = crate::i18n::for_this_thread(crate::i18n::Lang::En);
                            px(28)
                        };
                        assert!(en > barlow[18], "{screen:?} {size:?}: English note 28 gets the floor ({en} vs {})", barlow[18]);
                    }
                }
            }
        }
        set(TextSize::Normal);
        set_density(None);
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }
}
