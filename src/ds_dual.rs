//! A DS game in Android's own player on a handheld with two displays (docs/ANDROID-DUAL-SCREEN.md, "DS games"): the
//! core draws its two screens one above the other with no gap, the display the player runs on shows one half of that
//! frame and the other display the other half. Plain functions, so the host tests check every panel without a device.
//!
//! - **Options:** while the split is on, the core is told to stack the screens with no gap (`Override`). Only the
//!   running core hears it; the player's saved options stay as they were and come back when the second display goes.
//! - **Picture:** each display shows its half as large as it fits, centred, black around it (`fit`). The whole frame is
//!   drawn twice as tall as the half's rectangle, so every Look (scanlines, LCD grid) stays locked to the game's pixels,
//!   and a scissor keeps the other half off the display (`stacked_viewport`).
//! - **Touch:** both DS cores read the libretro pointer across the whole presented frame. A finger on the display that
//!   shows the DS's lower screen goes to the centre of the DS pixel under it, in the lower half of the pointer's range
//!   (`pointer`). The upper DS screen has no touch on a real DS: fingers there press nothing.

/// A rectangle in a surface's pixels: top-left origin, y down (or y up where a function says "GL").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// The same rectangle with y counted up from the bottom of a surface `surface_h` tall (GL's viewport and scissor).
    pub fn gl(self, surface_h: i32) -> Rect {
        Rect { y: surface_h - self.y - self.h, ..self }
    }
}

/// One of the DS's two screens: the upper half of the stacked frame or the lower half (the touch screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Top,
    Bottom,
}

impl Half {
    pub fn other(self) -> Half {
        match self {
            Half::Top => Half::Bottom,
            Half::Bottom => Half::Top,
        }
    }
}

/// Which DS screen each display shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    /// The display the player runs on (Android's main display).
    pub main: Half,
}

impl Split {
    /// The second display `below` the main one (AYN Thor, Retroid Pocket Duo) shows the DS's lower screen; one above it
    /// (Retroid's add-on, with the handheld's own touch panel below) the upper one. `swapped`: the layout button turned
    /// them round.
    pub fn new(below: bool, swapped: bool) -> Split {
        let main = if below { Half::Top } else { Half::Bottom };
        Split { main: if swapped { main.other() } else { main } }
    }

    /// What the second display shows.
    pub fn second(self) -> Half {
        self.main.other()
    }
}

/// Systems whose dual screens can split across two displays on a dual-screen handheld (DS and 3DS, with touch screen).
pub fn is_dual_system(system: &str) -> bool {
    matches!(system, "nds" | "3ds")
}

/// Whether our player splits a game of `system` running on `core` across two displays: Nintendo DS cores, Nintendo 3DS
/// (Azahar), and GBA DS (`gba_ds`) on Game Boy Advance.
pub fn supports(system: &str, core: &str) -> bool {
    is_dual_system(system) || (system == "gba" && core == crate::armgba::GBA_DS_CORE)
}

/// Whether the pause menu should offer the `Swap screens` pad action for (`system`, `core_id`) right now:
/// only when the core supports dual-screen split, the second display is actively split (`split_active`), and (once
/// a frame size is known) the frame is actually stacked for that core (so `gba_ds` on a single-screen 240x160 GBA
/// frame and regular GBA cores `mgba`/`armgba` never show Swap screens).
pub fn split_swap_available(system: &str, core_id: &str, split_active: bool, frame: Option<(u32, u32)>) -> bool {
    if !supports(system, core_id) || !split_active {
        return false;
    }
    match frame {
        Some(size) => stacked_for(core_id, size),
        None => is_dual_system(system),
    }
}

/// Physical buttons currently mapped to RetroPad `target_id` (for honest 3DS `L3` swap hints).
fn mapped_buttons(mapping: &crate::controls::Mapping, target_id: u8, label: impl Fn(u8) -> &'static str) -> Vec<&'static str> {
    mapping
        .target
        .iter()
        .enumerate()
        .filter(|(_, t)| **t == Some(target_id))
        .map(|(i, _)| label(i as u8))
        .collect()
}

/// Honest help line for swapping screens while a dual-screen split is active (`nds`, `3ds`, or `gba` with `gba_ds`).
/// Never promises a hold-for-next-layout action or R3 while split (R3 is stripped by [`SplitButtons`]).
pub fn split_swap_help(system: &str, mapping: &crate::controls::Mapping, label: impl Fn(u8) -> &'static str) -> String {
    match system {
        "nds" => crate::ds_pad::layout_help_for(mapping, label, true),
        "3ds" => {
            let l3 = mapped_buttons(mapping, 14, label);
            if l3.is_empty() {
                "Use Swap screens in the pause menu to swap the two displays.".into()
            } else {
                format!("Press {} to swap the two displays, or use Swap screens in the pause menu.", l3.join(" + "))
            }
        }
        "gba" => "Use Swap screens in the pause menu to swap the two displays.".into(),
        _ => String::new(),
    }
}

/// Short note under the pause preview window while `Swap screens` is selected in the pause menu.
pub fn split_swap_pause_note(system: &str, mapping: &crate::controls::Mapping, label: impl Fn(u8) -> &'static str) -> String {
    match system {
        "nds" => {
            let bound = mapped_buttons(mapping, crate::ds_pad::LAYOUT, label);
            if bound.is_empty() {
                "Swap top and bottom displays.".into()
            } else {
                format!("Swap top and bottom displays. Also tap {} in play.", bound.join(" + "))
            }
        }
        "3ds" => {
            let bound = mapped_buttons(mapping, 14, label);
            if bound.is_empty() {
                "Swap top and bottom displays.".into()
            } else {
                format!("Swap top and bottom displays. Also press {} in play.", bound.join(" + "))
            }
        }
        _ => "Swap top and bottom displays.".into(),
    }
}

/// Normalised UV crop rectangle inside a stacked frame (`u`: left→right 0..1, `v`: top→bottom 0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvRect {
    pub u0: f32,
    pub u1: f32,
    pub v0: f32,
    pub v1: f32,
}

/// Stacked frame geometry of a dual-screen handheld core:
/// - `Nds`: 2:3 stacked frame (`256x384 * scale`), both halves full width (4:3).
/// - `N3ds`: 5:6 stacked frame (`400x480 * scale`, Azahar `citra_layout_option = "default"`),
///   top screen `400x240` (5:3, `u ∈ [0.0, 1.0]`), bottom screen `320x240` (4:3, horizontally
///   centred at `u ∈ [0.1, 0.9]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DualProfile {
    Nds,
    N3ds,
}

impl DualProfile {
    /// Dual-screen profile for a system id (`"nds"` or `"3ds"`), if any.
    pub fn for_system(system: &str) -> Option<DualProfile> {
        match system {
            "nds" => Some(DualProfile::Nds),
            "3ds" => Some(DualProfile::N3ds),
            _ => None,
        }
    }

    /// UV sub-rectangle of `half` inside the core's stacked frame.
    pub const fn uv(self, half: Half) -> UvRect {
        match (self, half) {
            (DualProfile::Nds, Half::Top) => UvRect { u0: 0.0, u1: 1.0, v0: 0.0, v1: 0.5 },
            (DualProfile::Nds, Half::Bottom) => UvRect { u0: 0.0, u1: 1.0, v0: 0.5, v1: 1.0 },
            (DualProfile::N3ds, Half::Top) => UvRect { u0: 0.0, u1: 1.0, v0: 0.0, v1: 0.5 },
            (DualProfile::N3ds, Half::Bottom) => UvRect { u0: 0.1, u1: 0.9, v0: 0.5, v1: 1.0 },
        }
    }

    /// Native touch-screen dimensions in console pixels.
    pub const fn touch_screen(self) -> (u32, u32) {
        match self {
            DualProfile::Nds => DS_SCREEN,
            DualProfile::N3ds => N3DS_BOTTOM_SCREEN,
        }
    }
}

/// Detects the dual-screen stacked frame profile:
/// - 2:3 (`256x384 * scale`) for Nintendo DS,
/// - 5:6 (`400x480 * scale`) for Nintendo 3DS.
/// Any other shape (side by side, single screen, gap) is not split (`None`).
pub fn profile(frame: (u32, u32)) -> Option<DualProfile> {
    let (w, h) = frame;
    if w == 0 || h == 0 || h % 2 != 0 {
        return None;
    }
    if w as u64 * 3 == h as u64 * 2 {
        Some(DualProfile::Nds)
    } else if w as u64 * 6 == h as u64 * 5 {
        Some(DualProfile::N3ds)
    } else {
        None
    }
}

/// Detects the dual-screen stacked frame profile for `core_id`:
/// - `gba_ds`: two 3:2 halves stacked (480x640, or a multiple -> exact 3:4, equal-width halves); a plain 240x160 or
///   480x320 single-screen GBA frame is not split.
/// - Other cores: 2:3 (`256x384 * scale`, `DualProfile::Nds`) or 5:6 (`400x480 * scale`, `DualProfile::N3ds`).
pub fn profile_for(core_id: &str, frame: (u32, u32)) -> Option<DualProfile> {
    let (w, h) = frame;
    if w == 0 || h == 0 || h % 2 != 0 {
        return None;
    }
    if core_id == crate::armgba::GBA_DS_CORE {
        (w as u64 * 4 == h as u64 * 3).then_some(DualProfile::Nds)
    } else {
        profile(frame)
    }
}

/// The frame is the core's two screens stacked with no gap (2:3 for DS, 5:6 for 3DS).
/// A frame of another shape (side by side, one screen, a gap) is not split.
pub fn stacked(frame: (u32, u32)) -> bool {
    profile(frame).is_some()
}

/// Whether `frame` is `core_id`'s two screens stacked with no gap (`profile_for`).
pub fn stacked_for(core_id: &str, frame: (u32, u32)) -> bool {
    profile_for(core_id, frame).is_some()
}

/// One screen's active pixels in a stacked frame: full width for DS, GBA DS, and the 3DS top screen
/// (`400x240`, 5:3), and horizontally cropped (`80%` width, `320x240`, 4:3) for the 3DS bottom screen.
pub fn screen_size(frame: (u32, u32), half: Half) -> (u32, u32) {
    match (profile(frame), half) {
        (Some(DualProfile::N3ds), Half::Bottom) => (frame.0 * 4 / 5, frame.1 / 2),
        _ => (frame.0, frame.1 / 2),
    }
}

/// One DS screen's pixels in a stacked frame (for equal-width top/bottom halves).
pub fn half_size(frame: (u32, u32)) -> (u32, u32) {
    (frame.0, frame.1 / 2)
}

/// The native picture size, aspect ratio and effective crop placed on the main display for `frame`:
/// - While a dual-screen split is active (`crop` is `Some`) and `frame` matches `core_id`'s stacked dual-screen shape
///   (`stacked_for`), returns the single screen's size (`half_size`) and its single-screen aspect ratio (`4:3` for DS,
///   `3:2` for GBA DS).
/// - Otherwise returns the whole `frame` and `av_aspect` with `None`.
/// Shared by live gameplay (`Player::paint`), `Options › Picture` (preview + 1:1 loupe), and `Options › Zoom`
/// (`Player::screen_picture`) so every view places the exact same single screen when split.
pub fn main_screen_geometry(
    core_id: &str,
    frame: (u32, u32),
    av_aspect: f64,
    crop: Option<Half>,
) -> ((u32, u32), f64, Option<Half>) {
    match crop.filter(|_| stacked_for(core_id, frame)) {
        Some(half) => {
            let (hw, hh) = screen_size(frame, half);
            ((hw, hh), hw as f64 / hh.max(1) as f64, Some(half))
        }
        None => (frame, av_aspect, None),
    }
}

/// The largest rectangle of the screen's shape that fits `surface`, centred: the black stays around it (a 4:3 panel is
/// filled, the AYN Thor's 1240x1080 keeps bands above and below, a 16:9 panel at the sides).
pub fn fit(surface: (i32, i32), screen: (u32, u32)) -> Rect {
    let (sw, sh) = (surface.0.max(0), surface.1.max(0));
    if screen.0 == 0 || screen.1 == 0 || sw == 0 || sh == 0 {
        return Rect::new(0, 0, 0, 0);
    }
    let scale = (sw as f64 / screen.0 as f64).min(sh as f64 / screen.1 as f64);
    let w = ((screen.0 as f64 * scale).round() as i32).min(sw);
    let h = ((screen.1 as f64 * scale).round() as i32).min(sh);
    Rect::new((sw - w) / 2, (sh - h) / 2, w, h)
}

/// Where to draw the whole stacked frame (GL, y up) so that `half` of `profile` lands exactly on `rect` (GL, y up):
/// for DS (and the 3DS upper screen) the frame is twice as tall and equal width; for the 3DS lower screen (`u ∈ [0.1, 0.9]`),
/// the viewport also expands horizontally (`1.25×` width, shifted left by `0.1 × viewport_w`) so the black pillarboxes fall
/// outside the scissor (`rect`), leaving a pure 4:3 picture locked to the game's pixels.
pub fn stacked_viewport_for(profile: DualProfile, rect: Rect, half: Half) -> Rect {
    let uv = profile.uv(half);
    let vw = (rect.w as f64 / f64::from(uv.u1 - uv.u0)).round() as i32;
    let vx = rect.x - (vw as f64 * f64::from(uv.u0)).round() as i32;
    match half {
        // The upper half on the rectangle: the lower half hangs below it.
        Half::Top => Rect::new(vx, rect.y - rect.h, vw, rect.h * 2),
        // The lower half on the rectangle: the upper half stands above it.
        Half::Bottom => Rect::new(vx, rect.y, vw, rect.h * 2),
    }
}

/// Where to draw a stacked 2:3 DS frame (GL, y up) so that `half` of it lands exactly on `rect` (GL, y up).
pub fn stacked_viewport(rect: Rect, half: Half) -> Rect {
    stacked_viewport_for(DualProfile::Nds, rect, half)
}

/// The DS's screen, as both cores count its touch positions.
pub const DS_SCREEN: (u32, u32) = (256, 192);
/// The Nintendo 3DS top screen's native resolution (5:3).
pub const N3DS_TOP_SCREEN: (u32, u32) = (400, 240);
/// The Nintendo 3DS bottom touch screen's native resolution (4:3).
pub const N3DS_BOTTOM_SCREEN: (u32, u32) = (320, 240);

/// Like [`pointer`], for any [`DualProfile`] (DS `x ∈ [0..1], y ∈ [0.5..1]`; 3DS `x ∈ [0.1..0.9], y ∈ [0.5..1]`).
pub fn pointer_for(profile: DualProfile, half: Half, rect: Rect, at: (f32, f32), held: bool) -> Option<(i16, i16)> {
    if half == Half::Top || rect.w <= 0 || rect.h <= 0 {
        return None;
    }
    let fx = (at.0 - rect.x as f32) / rect.w as f32;
    let fy = (at.1 - rect.y as f32) / rect.h as f32;
    let inside = (0.0..1.0).contains(&fx) && (0.0..1.0).contains(&fy);
    if !inside && !held {
        return None;
    }
    let (sw, sh) = profile.touch_screen();
    let (sw, sh) = (sw as f32, sh as f32);
    // The console pixel under the finger, then its centre.
    let tx = ((fx * sw).floor().clamp(0.0, sw - 1.0) + 0.5) / sw;
    let ty = ((fy * sh).floor().clamp(0.0, sh - 1.0) + 0.5) / sh;
    // Remap onto the lower screen's active UV region inside the stacked frame.
    let uv = profile.uv(Half::Bottom);
    let frame_x = uv.u0 + (uv.u1 - uv.u0) * tx;
    let frame_y = uv.v0 + (uv.v1 - uv.v0) * ty;
    let to_range = |f: f32| (f * 65534.0 - 32767.0).round().clamp(-32767.0, 32767.0) as i16;
    Some((to_range(frame_x), to_range(frame_y)))
}

/// A finger at `at` (the surface's pixels) on a display that shows `half` in `rect` (the same pixels): where the core's
/// pointer goes, -32767..32767 across the stacked frame (`libretro::Core::set_pointer`). None: no stylus.
///
/// - Only the DS's lower screen takes the stylus: a finger on the upper one is None.
/// - The pointer lands on the centre of the DS pixel under the finger, so a core that rounds and one that truncates
///   both read that pixel, and the edges of the lower screen never fall onto the upper one.
/// - A finger that comes down on the black around the picture is None. One that is already the stylus (`held`) and
///   slides off the picture stays on its nearest edge: the stylus neither jumps nor lifts.
pub fn pointer(half: Half, rect: Rect, at: (f32, f32), held: bool) -> Option<(i16, i16)> {
    pointer_for(DualProfile::Nds, half, rect, at, held)
}

/// The halves a frame of a split DS game shows: the display wish (`split`, the second display Java found) only while the
/// core's frame is stacked (`frame`) and the second display's surface can be drawn into now (`second_ready`: Java's
/// surface is there, EGL made a surface for it and its last frame was drawn). Else None: the main display shows the
/// whole frame, both DS screens, until the second surface is back, so a lost or refused second surface never takes a
/// DS screen with it.
pub fn shown_split(split: Option<Split>, frame: Option<(u32, u32)>, second_ready: bool) -> Option<Split> {
    split.filter(|_| second_ready && frame.is_some_and(stacked))
}

/// [`shown_split`] using `core_id`'s stacked frame shape (`stacked_for`): 2:3 for DS cores, 3:4 for `gba_ds`.
pub fn shown_split_for(core_id: &str, split: Option<Split>, frame: Option<(u32, u32)>, second_ready: bool) -> Option<Split> {
    split.filter(|_| second_ready && frame.is_some_and(|f| stacked_for(core_id, f)))
}

/// The player's stylus holder marks a finger on the second display with this bit (the main display's fingers are
/// Android's ids as they are).
pub const LOWER_FINGER: i32 = 1 << 24;

/// A finger's phase as `PlayerSecond.java` sends it.
pub mod phase {
    pub const DOWN: i32 = 0;
    pub const MOVE: i32 = 1;
    pub const UP: i32 = 2;
    /// Android cancelled the gesture, or the second surface went: whatever the second display held lets go.
    pub const CANCEL: i32 = 3;
}

/// What a finger on the second display (Android's `id`, at `at` in its surface's pixels, `phase`) does to the DS
/// stylus, the stylus held by `holder` (a finger id, `LOWER_FINGER` set for the second display's): the new holder, and
/// the stylus's event when it changes (Some(None): it lifts; Some(Some(p)): it is at `p`, `pointer`). `shown`: the half
/// the second display shows and where, for the surface this finger is on; None when that surface is not the one drawn
/// now (lost, refused by EGL, an old one's late event) or the frame isn't split.
///
/// - Paused, cancelled, or the surface not shown: a stylus the second display held lets go at once (also for an UP
///   that comes after its surface went); the main display's stylus is left alone.
/// - A finger coming down on the DS's lower screen takes the stylus when nothing holds it; it moves it while it holds
///   it, along the picture's nearest edge when it slides off; its UP lifts it.
pub fn lower_touch_for(
    profile: DualProfile,
    holder: Option<i32>,
    id: i32,
    at: (f32, f32),
    phase: i32,
    paused: bool,
    shown: Option<(Half, Rect)>,
) -> (Option<i32>, Option<Option<(i16, i16)>>) {
    let ours = holder.is_some_and(|f| f & LOWER_FINGER != 0);
    let Some((half, rect)) = shown.filter(|_| phase != phase::CANCEL && !paused) else {
        return if ours { (None, Some(None)) } else { (holder, None) };
    };
    let finger = id | LOWER_FINGER;
    let holder = if phase == phase::DOWN && holder.is_none() && pointer_for(profile, half, rect, at, false).is_some() { Some(finger) } else { holder };
    if holder != Some(finger) {
        return (holder, None);
    }
    if phase == phase::UP {
        return (None, Some(None));
    }
    (holder, Some(pointer_for(profile, half, rect, at, true)))
}

pub fn lower_touch(holder: Option<i32>, id: i32, at: (f32, f32), phase: i32, paused: bool, shown: Option<(Half, Rect)>) -> (Option<i32>, Option<Option<(i16, i16)>>) {
    lower_touch_for(DualProfile::Nds, holder, id, at, phase, paused, shown)
}

/// RetroPad button bitmasks intercepted during an active dual-screen split.
pub const BUTTON_L3: u16 = 1 << 14;
pub const BUTTON_R3: u16 = 1 << 15;

/// Filters RetroPad buttons while a dual-screen split is active so the core never flips or cycles
/// its own internal layout out from under the frontend's crop and touch mapping:
/// - `DualProfile::Nds`: masks `R3` (held layout cycle in melonDS DS / DSperate).
/// - `DualProfile::N3ds` (Azahar): masks `L3` (Azahar's internal screen-swap button) so the core's
///   stacked `Top`/`Bottom` layout and `[0.1..0.9]` bottom crop stay synchronized, and converts a
///   fresh `L3` press into a frontend screen swap (`swap_screens()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplitButtons {
    l3_held: bool,
    l3_blocked: bool,
}

impl SplitButtons {
    /// Marks a currently held `L3` as blocked until released (e.g. while HOME shortcuts are held).
    pub fn suppress(&mut self, buttons: u16) {
        let l3 = buttons & BUTTON_L3 != 0;
        self.l3_held = l3;
        if l3 {
            self.l3_blocked = true;
        }
    }

    /// Returns `(buttons_for_core, swap_displays)` for `profile` and current `split` state.
    pub fn apply(&mut self, profile: DualProfile, split: bool, buttons: u16) -> (u16, bool) {
        let l3 = buttons & BUTTON_L3 != 0;
        if !l3 {
            self.l3_blocked = false;
        }
        if !split {
            self.l3_held = l3;
            return (buttons, false);
        }
        match profile {
            DualProfile::Nds => {
                self.l3_held = l3;
                // Held, the layout button would cycle the core to the next layout: none while split.
                (buttons & !BUTTON_R3, false)
            }
            DualProfile::N3ds => {
                let swap = l3 && !self.l3_held && !self.l3_blocked;
                self.l3_held = l3;
                // Never pass L3 to Azahar during split: Azahar swaps its own internal top/bottom
                // screens on L3, breaking the frontend's [0.1..0.9] bottom crop and touch mapping.
                (buttons & !BUTTON_L3, swap)
            }
        }
    }
}

/// The options a dual-screen core (DS, 3DS or GBA DS) gets while the split is on: its two screens one above the other,
/// no gap, no other layout to cycle to. Empty for any other core.
pub fn forced(core_id: &str) -> &'static [(&'static str, &'static str)] {
    match core_id {
        "dsperate" => &[("dsperate_screen_layout", "top-bottom")],
        "melondsds" => &[
            ("melonds_number_of_screen_layouts", "1"),
            ("melonds_screen_layout1", "top-bottom"),
            ("melonds_screen_gap", "0"),
        ],
        crate::armgba::GBA_DS_CORE => &[
            ("gbads_screens", "game_top"),
            ("gbads_views", "disabled"),
        ],
        "azahar" => &[
            ("citra_layout_option", "default"),
            ("citra_swap_screen", "Top"),
        ],
        _ => &[],
    }
}

/// The forced options in front of the options a core starts with (the saved ones and the player's own), for a game
/// that starts while the split is on. The saved file is not touched.
pub fn place(core_id: &str, options: &mut Vec<(&str, &str)>) {
    let forced = forced(core_id);
    options.retain(|(k, _)| !forced.iter().any(|(f, _)| f == k));
    for (i, (k, v)) in forced.iter().enumerate() {
        options.insert(i, (k, v));
    }
}

/// Keeps the running core's layout options in step with the split: forced while it is on, the player's own values back
/// once it ends. Only the running core is told; the player's saved options are never written from here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Override {
    on: bool,
}

impl Override {
    /// The game started with the forced options in place (`place`).
    pub fn started(split: bool) -> Override {
        Override { on: split }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    /// What to set on the core now. `current`: the core's value of an option now. `own`: the player's value without the
    /// split (the saved one, else the option's default).
    ///
    /// - Split on: every forced option the core doesn't have, so a state that brought its own layout, or a change on the
    ///   Options page, is turned back at once.
    /// - Split just ended (the second display went, or Lower screen was switched off): the player's own values.
    pub fn step(
        &mut self,
        core_id: &str,
        split: bool,
        current: impl Fn(&str) -> Option<String>,
        own: impl Fn(&str) -> Option<String>,
    ) -> Vec<(String, String)> {
        let forced = forced(core_id);
        if split {
            self.on = true;
            return forced
                .iter()
                .filter(|(k, v)| current(k).as_deref() != Some(*v))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
        }
        if !std::mem::take(&mut self.on) {
            return Vec::new();
        }
        forced
            .iter()
            .filter_map(|(k, _)| {
                let own = own(k)?;
                (current(k).as_deref() != Some(own.as_str())).then(|| (k.to_string(), own))
            })
            .collect()
    }
}

/// Which second displays a DS, 3DS or GBA DS game may split onto, from the settings the game's start hands over
/// (`android_handheld::launch_settings`): a built-in panel always, an external display (Retroid's add-on) only once
/// Settings → Screen & sound → Lower screen is switched on for it (`second_display::wanted`). Lower screen Off on a
/// built-in panel hides the console deck below the shelf only; the game's own second screen stays.
pub fn lower_screen_settings(settings: &serde_json::Value) -> (bool, bool) {
    let flag = |k: &str| settings.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    (true, flag("second_screen_external"))
}

/// The display the DS's other screen goes on, and whether it is below the main one: a second panel the handheld has
/// below or above its main one (`second_display::pick`), while Lower screen is on for it. A TV or monitor at no known
/// place never splits a DS game: the handheld keeps both screens.
pub fn second_display(
    panels: &[crate::second_display::Panel],
    device: &crate::second_display::Device,
    built_in_on: bool,
    external_on: bool,
) -> Option<(i32, bool)> {
    second_display_for(panels, device, crate::second_display::DEFAULT, built_in_on, external_on)
}

/// Like [`second_display`], excluding the player Activity's own display (`own_display_id`) so a DS split Presentation
/// can never cover the player itself.
pub fn second_display_for(
    panels: &[crate::second_display::Panel],
    device: &crate::second_display::Device,
    own_display_id: i32,
    built_in_on: bool,
    external_on: bool,
) -> Option<(i32, bool)> {
    use crate::second_display::Place;
    let pair = crate::second_display::pick_for(panels, device, own_display_id)?;
    if !crate::second_display::wanted(&pair, built_in_on, external_on) {
        return None;
    }
    match pair.place {
        Place::Below => Some((pair.other.id, true)),
        Place::Above => Some((pair.other.id, false)),
        Place::Beside => None,
    }
}

/// One half of a stacked frame as its own picture (the paused menu's background on one display); None for a frame
/// that isn't stacked. For a 3DS lower half (`5:6`), crops out the left and right pillarboxes (`x ∈ [0.1, 0.9]`).
pub fn half_image(image: &crate::image::Image, half: Half) -> Option<crate::image::Image> {
    half_image_for("", image, half)
}

/// [`half_image`] using `core_id`'s stacked frame shape (`profile_for`).
pub fn half_image_for(core_id: &str, image: &crate::image::Image, half: Half) -> Option<crate::image::Image> {
    let kind = profile_for(core_id, (image.w, image.h))?;
    if image.px.len() < (image.w * image.h) as usize {
        return None;
    }
    let (w, h) = screen_size((image.w, image.h), half);
    let y0 = match half {
        Half::Top => 0,
        Half::Bottom => image.h / 2,
    };
    let x0 = match (kind, half) {
        (DualProfile::N3ds, Half::Bottom) => image.w / 10,
        _ => 0,
    };
    if x0 == 0 && w == image.w {
        let start = (y0 * image.w) as usize;
        return Some(crate::image::Image { w, h, px: image.px[start..start + (w * h) as usize].to_vec() });
    }
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in y0..y0 + h {
        let row = (y * image.w + x0) as usize;
        px.extend_from_slice(&image.px[row..row + w as usize]);
    }
    Some(crate::image::Image { w, h, px })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// DSperate's touch conversion (scripts/dsperate/libretro.patch, `stylus`): integer, truncating, over the layout's
    /// size in DS pixels; the lower screen's rectangle in it. None: outside the lower screen.
    fn dsperate_touch(p: (i16, i16)) -> Option<(i32, i32)> {
        let (lw, lh) = (256, 384);
        let x = ((p.0 as i32 + 32767) * lw / 65534).clamp(0, lw - 1);
        let y = ((p.1 as i32 + 32767) * lh / 65534).clamp(0, lh - 1);
        (y >= 192).then_some((x, y - 192))
    }

    /// melonDS DS's: the pointer normalised to 0..1 in floating point, across the frame at the core's render scale, then
    /// into the lower screen's rectangle (top-bottom, gap 0) and back to DS pixels.
    fn melonds_touch(p: (i16, i16), scale: u32) -> Option<(i32, i32)> {
        let (fw, fh) = (256.0 * scale as f32, 384.0 * scale as f32);
        let x = (p.0 as f32 + 32767.0) / 65534.0 * fw;
        let y = (p.1 as f32 + 32767.0) / 65534.0 * fh;
        let (bx, by) = (x / scale as f32, y / scale as f32 - 192.0);
        ((0.0..256.0).contains(&bx) && (0.0..192.0).contains(&by)).then_some((bx.floor() as i32, by.floor() as i32))
    }

    const TOP_DISPLAY: (i32, i32) = (1920, 1080);

    /// The second display's surface goes (sleep, the Presentation recreated) or EGL refuses it: the split stays wished
    /// (the display is still there), but the main display shows the whole stacked frame, both DS screens, until the
    /// surface can be drawn into again; then the halves again. A frame not stacked yet is whole as before.
    #[test]
    fn a_lost_or_refused_second_surface_never_takes_a_ds_screen_with_it() {
        let split = Some(Split::new(true, false));
        let frame = Some((256, 384));
        assert_eq!(shown_split(split, frame, true), split, "both displays there: each its half");
        assert_eq!(shown_split(split, frame, false), None, "the second surface not drawable: both screens above");
        assert_eq!(shown_split(split, Some((512, 192)), true), None, "side by side, not stacked yet: whole");
        assert_eq!(shown_split(split, None, true), None);
        assert_eq!(shown_split(None, frame, true), None, "no second display: one screen");
    }

    /// The stylus on the second display (Duo: below, its lower screen): down on the picture takes it, moves follow, UP
    /// lifts it. When its surface goes or is not the one drawn (`shown` None) while the finger is still down, the stylus
    /// lets go at once, and an UP that arrives afterwards finds it lifted, never pressed on. The main display's stylus is
    /// never released by the second display.
    #[test]
    fn the_second_display_s_stylus_lets_go_when_its_surface_goes() {
        let shown = Some((Half::Bottom, fit((1280, 960), (256, 192))));
        let (holder, ev) = lower_touch(None, 0, (640.0, 480.0), phase::DOWN, false, shown);
        assert_eq!(holder, Some(LOWER_FINGER));
        assert!(matches!(ev, Some(Some(_))), "down on the picture presses");
        let (holder, ev) = lower_touch(holder, 0, (650.0, 490.0), phase::MOVE, false, shown);
        assert!(matches!((holder, ev), (Some(LOWER_FINGER), Some(Some(_)))));
        // The surface goes with the finger held (sleep with the stylus down): it lets go, also via a late UP.
        let (lost, ev) = lower_touch(holder, 0, (650.0, 490.0), phase::MOVE, false, None);
        assert_eq!((lost, ev), (None, Some(None)), "surface gone: the stylus lifts");
        let (late, ev) = lower_touch(holder, 0, (650.0, 490.0), phase::UP, false, None);
        assert_eq!((late, ev), (None, Some(None)), "an UP after the surface went still lifts it");
        assert_eq!(lower_touch(lost, 0, (650.0, 490.0), phase::UP, false, None), (None, None), "nothing held, nothing to do");
        // The cancel PlayerSecond sends when the surface goes, and the pause.
        assert_eq!(lower_touch(holder, -1, (0.0, 0.0), phase::CANCEL, false, shown), (None, Some(None)));
        assert_eq!(lower_touch(holder, 0, (650.0, 490.0), phase::MOVE, true, shown), (None, Some(None)));
        // The main display's stylus (no LOWER_FINGER) is left alone by all of it.
        assert_eq!(lower_touch(Some(3), -1, (0.0, 0.0), phase::CANCEL, false, None), (Some(3), None));
        assert_eq!(lower_touch(Some(3), 0, (640.0, 480.0), phase::DOWN, false, shown), (Some(3), None));
        // The upper DS screen on the second display (swapped) takes no stylus; neither does the black around the picture.
        assert_eq!(lower_touch(None, 0, (640.0, 480.0), phase::DOWN, false, Some((Half::Top, fit((1280, 960), (256, 192))))), (None, None));
        let thor = Some((Half::Bottom, fit((1240, 1080), (256, 192))));
        assert_eq!(lower_touch(None, 0, (620.0, 20.0), phase::DOWN, false, thor), (None, None));
        // Its UP lifts it.
        assert_eq!(lower_touch(Some(LOWER_FINGER | 5), 5, (1.0, 1.0), phase::UP, false, shown), (None, Some(None)));
    }

    #[test]
    fn each_display_shows_its_half_as_large_as_fits_centred_with_black_around() {
        let screen = half_size((256, 384));
        assert_eq!(screen, (256, 192));
        // Retroid Pocket Duo's lower panel: exactly five DS screens, filled.
        assert_eq!(fit((1280, 960), screen), Rect::new(0, 0, 1280, 960));
        // AYN Thor's 1240x1080: full width, bands above and below.
        assert_eq!(fit((1240, 1080), screen), Rect::new(0, 75, 1240, 930));
        // A 960x720 panel (the RG DS's shape): filled.
        assert_eq!(fit((960, 720), screen), Rect::new(0, 0, 960, 720));
        // The 16:9 upper panel: full height, bands at the sides.
        assert_eq!(fit(TOP_DISPLAY, screen), Rect::new(240, 0, 1440, 1080));
        // A core rendering at 2x has the same shape: the same rectangle.
        assert_eq!(fit((1240, 1080), half_size((512, 768))), Rect::new(0, 75, 1240, 930));
        // Nothing to show: nothing drawn.
        assert_eq!(fit((1280, 960), (0, 0)), Rect::new(0, 0, 0, 0));
    }

    #[test]
    fn the_whole_frame_is_drawn_so_that_only_the_shown_half_meets_its_rectangle() {
        // The upper display (GL, y up): the 1440x1080 rectangle, the frame reaching 1080 below the surface.
        let top = fit(TOP_DISPLAY, (256, 192)).gl(TOP_DISPLAY.1);
        assert_eq!(top, Rect::new(240, 0, 1440, 1080));
        let v = stacked_viewport(top, Half::Top);
        assert_eq!(v, Rect::new(240, -1080, 1440, 2160));
        // The frame's upper half (its top 50 %) covers the rectangle exactly.
        assert_eq!((v.y + v.h / 2, v.y + v.h), (top.y, top.y + top.h));
        // The Thor's lower display: rectangle 75 px up from the bottom, the frame's upper half above the surface.
        let low = fit((1240, 1080), (256, 192)).gl(1080);
        assert_eq!(low, Rect::new(0, 75, 1240, 930));
        let v = stacked_viewport(low, Half::Bottom);
        assert_eq!(v, Rect::new(0, 75, 1240, 1860));
        assert_eq!((v.y, v.y + v.h / 2), (low.y, low.y + low.h));
    }

    #[test]
    fn a_finger_on_the_lower_display_lands_on_the_ds_pixel_under_it_in_both_cores() {
        for (surface, rect) in [((1280, 960), fit((1280, 960), DS_SCREEN)), ((1240, 1080), fit((1240, 1080), DS_SCREEN)), ((960, 720), fit((960, 720), DS_SCREEN))] {
            let r = rect;
            let at = |fx: f32, fy: f32| (r.x as f32 + fx * r.w as f32, r.y as f32 + fy * r.h as f32);
            // Centre, the four corners (a hair inside), the middle of each edge.
            let cases = [
                ((0.5, 0.5), (128, 96)),
                ((0.0, 0.0), (0, 0)),
                ((0.9999, 0.0), (255, 0)),
                ((0.0, 0.9999), (0, 191)),
                ((0.9999, 0.9999), (255, 191)),
                ((0.5, 0.0), (128, 0)),
                ((0.5, 0.9999), (128, 191)),
                ((0.0, 0.5), (0, 96)),
                ((0.9999, 0.5), (255, 96)),
            ];
            for ((fx, fy), want) in cases {
                let p = pointer(Half::Bottom, r, at(fx, fy), false).unwrap_or_else(|| panic!("{surface:?} {fx},{fy}: no stylus"));
                assert_eq!(dsperate_touch(p), Some(want), "DSperate {surface:?} at {fx},{fy}: pointer {p:?}");
                for scale in [1, 2, 4] {
                    assert_eq!(melonds_touch(p, scale), Some(want), "melonDS DS {scale}x {surface:?} at {fx},{fy}: pointer {p:?}");
                }
                // The lower half of the pointer's range only.
                assert!(p.1 > 0, "{p:?}");
            }
        }
    }

    #[test]
    fn every_ds_pixel_of_the_lower_screen_is_reachable_and_read_alike() {
        // The Duo's panel: five display pixels per DS pixel. Each DS pixel's display pixels all reach it.
        let r = fit((1280, 960), DS_SCREEN);
        for y in (0..960).step_by(5) {
            for x in (0..1280).step_by(5) {
                let p = pointer(Half::Bottom, r, (x as f32 + 2.5, y as f32 + 2.5), false).unwrap();
                let want = Some((x / 5, y / 5));
                assert_eq!(dsperate_touch(p), want);
                assert_eq!(melonds_touch(p, 1), want);
            }
        }
    }

    #[test]
    fn the_black_around_the_picture_presses_nothing_and_a_held_stylus_stays_on_the_edge() {
        // The Thor's lower panel: bands of 75 px above and below the DS screen.
        let r = fit((1240, 1080), DS_SCREEN);
        assert_eq!(pointer(Half::Bottom, r, (620.0, 20.0), false), None, "the band above");
        assert_eq!(pointer(Half::Bottom, r, (620.0, 1070.0), false), None, "the band below");
        // A stroke that slides into the band keeps the stylus on the edge pixel, in the same column.
        let inside = pointer(Half::Bottom, r, (620.0, 1000.0), true).unwrap();
        let above = pointer(Half::Bottom, r, (620.0, 20.0), true).unwrap();
        let below = pointer(Half::Bottom, r, (620.0, 1070.0), true).unwrap();
        assert_eq!(dsperate_touch(above), Some((128, 0)));
        assert_eq!(dsperate_touch(below), Some((128, 191)));
        assert_eq!(dsperate_touch(inside).map(|p| p.0), Some(128));
        // Off the sides of the panel (a finger beyond the surface, as Android reports at its edge).
        assert_eq!(dsperate_touch(pointer(Half::Bottom, r, (-40.0, 500.0), true).unwrap()).map(|p| p.0), Some(0));
        assert_eq!(dsperate_touch(pointer(Half::Bottom, r, (1300.0, 500.0), true).unwrap()).map(|p| p.0), Some(255));
    }

    #[test]
    fn the_upper_ds_screen_never_takes_the_stylus() {
        let r = fit(TOP_DISPLAY, DS_SCREEN);
        assert_eq!(pointer(Half::Top, r, (960.0, 540.0), false), None);
        assert_eq!(pointer(Half::Top, r, (960.0, 540.0), true), None);
    }

    #[test]
    fn a_display_below_shows_the_lower_screen_and_the_layout_button_swaps_them() {
        assert_eq!((Split::new(true, false).main, Split::new(true, false).second()), (Half::Top, Half::Bottom));
        assert_eq!((Split::new(true, true).main, Split::new(true, true).second()), (Half::Bottom, Half::Top));
        // Retroid's add-on above the handheld: the handheld's own touch panel keeps the DS's touch screen.
        assert_eq!((Split::new(false, false).main, Split::new(false, false).second()), (Half::Bottom, Half::Top));
    }

    #[test]
    fn only_a_gapless_stacked_frame_is_split() {
        assert!(stacked((256, 384)));
        assert!(stacked((512, 768)));
        assert!(!stacked((512, 192)), "side by side");
        assert!(!stacked((256, 192)), "one screen");
        assert!(!stacked((256, 400)), "a gap between the screens");
        assert!(!stacked((0, 0)));
    }

    /// The running core's options and the player's saved ones, as the player keeps them.
    struct Core {
        now: BTreeMap<String, String>,
        saved: BTreeMap<String, String>,
        defaults: BTreeMap<String, String>,
    }

    impl Core {
        fn melonds(saved: &[(&str, &str)]) -> Core {
            let defaults: BTreeMap<String, String> = [
                ("melonds_number_of_screen_layouts", "4"),
                ("melonds_screen_layout1", "top-bottom"),
                ("melonds_screen_gap", "0"),
            ]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
            let saved: BTreeMap<String, String> = saved.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            let mut now = defaults.clone();
            now.extend(saved.clone());
            Core { now, saved, defaults }
        }

        fn step(&mut self, o: &mut Override, core: &str, split: bool) -> usize {
            let (now, saved, defaults) = (self.now.clone(), self.saved.clone(), self.defaults.clone());
            let set = o.step(core, split, |k| now.get(k).cloned(), |k| saved.get(k).or(defaults.get(k)).cloned());
            for (k, v) in &set {
                self.now.insert(k.clone(), v.clone());
            }
            set.len()
        }
    }

    #[test]
    fn the_split_stacks_the_screens_without_a_gap_and_gives_the_players_layout_back_when_the_display_goes() {
        // The player's own choice on one screen: side by side, a gap of 2.
        let mut core = Core::melonds(&[("melonds_screen_layout1", "left-right"), ("melonds_screen_gap", "2")]);
        let saved = core.saved.clone();
        let mut o = Override::default();
        core.step(&mut o, "melondsds", true);
        assert_eq!(core.now["melonds_screen_layout1"], "top-bottom");
        assert_eq!(core.now["melonds_screen_gap"], "0");
        assert_eq!(core.now["melonds_number_of_screen_layouts"], "1", "the layout button can't cycle away from it");
        // Nothing changed meanwhile: nothing more is set.
        assert_eq!(core.step(&mut o, "melondsds", true), 0);
        // The Options page put a gap back: turned back at the next frame.
        core.now.insert("melonds_screen_gap".into(), "3".into());
        assert_eq!(core.step(&mut o, "melondsds", true), 1);
        assert_eq!(core.now["melonds_screen_gap"], "0");
        // The display goes: the player's own layout again, and the saved choices never changed.
        core.step(&mut o, "melondsds", false);
        assert_eq!(core.now["melonds_screen_layout1"], "left-right");
        assert_eq!(core.now["melonds_screen_gap"], "2");
        assert_eq!(core.now["melonds_number_of_screen_layouts"], "4", "the default where nothing was saved");
        assert_eq!(core.saved, saved);
        // One screen from then on: nothing more is set.
        assert_eq!(core.step(&mut o, "melondsds", false), 0);
    }

    #[test]
    fn a_state_with_its_own_layout_is_turned_back_while_split() {
        // DSperate writes its layout into its option when a state brings one (`select_layout`).
        let mut now: BTreeMap<String, String> = [("dsperate_screen_layout".to_string(), "top-bottom".to_string())].into();
        let mut o = Override::started(true);
        now.insert("dsperate_screen_layout".into(), "left-right".into());
        let set = o.step("dsperate", true, |k| now.get(k).cloned(), |_| None);
        assert_eq!(set, vec![("dsperate_screen_layout".to_string(), "top-bottom".to_string())]);
        // One screen only: nothing is ever forced.
        let mut one = Override::default();
        assert!(one.step("dsperate", false, |k| now.get(k).cloned(), |_| None).is_empty());
        assert!(!one.on());
    }

    #[test]
    fn a_game_started_split_gets_the_forced_layout_over_the_saved_one() {
        let saved = [("melonds_screen_layout1", "left-right"), ("melonds_screen_gap", "2"), ("melonds_render_mode", "opengl")];
        let mut options: Vec<(&str, &str)> = saved.to_vec();
        place("melondsds", &mut options);
        let get = |k: &str| options.iter().find(|(o, _)| *o == k).map(|(_, v)| *v);
        assert_eq!(get("melonds_screen_layout1"), Some("top-bottom"));
        assert_eq!(get("melonds_screen_gap"), Some("0"));
        assert_eq!(get("melonds_render_mode"), Some("opengl"), "the other options stay");
        assert_eq!(options.iter().filter(|(k, _)| *k == "melonds_screen_layout1").count(), 1);
        // Another core: nothing.
        let mut other: Vec<(&str, &str)> = vec![("mgba_x", "1")];
        place("mgba", &mut other);
        assert_eq!(other, vec![("mgba_x", "1")]);
    }

    /// A display table line as `PlayerSecond.java` sends it (`second_display::parse`).
    fn table(lines: &[(i32, &str, u32, u32, u32, i32)]) -> Vec<crate::second_display::Panel> {
        let t: String = lines.iter().map(|(id, name, w, h, flags, kind)| format!("{id}\t{name}\t{w}\t{h}\t{flags}\t{kind}\t2\n")).collect();
        crate::second_display::parse(&t)
    }

    fn device(make: &str, model: &str) -> crate::second_display::Device {
        crate::second_display::Device { manufacturer: make.into(), model: model.into(), force: String::new() }
    }

    #[test]
    fn a_ds_game_splits_onto_a_built_in_lower_panel_also_with_the_deck_switched_off() {
        let on = lower_screen_settings(&serde_json::json!({}));
        assert_eq!(on, (true, false), "unset: the built-in panel on, an external one off");
        // Retroid Pocket Duo: 1920x1080 above, 1280x960 below (offered for presentations).
        let duo = table(&[(0, "Built-in Screen", 1920, 1080, 0, 1), (4, "Built-in Screen", 1280, 960, 8, 1)]);
        assert_eq!(second_display(&duo, &device("Retroid", "Retroid Pocket Duo"), on.0, on.1), Some((4, true)));
        // AYN Thor, even where Android hides the panel's type.
        let thor = table(&[(0, "Built-in Screen", 1920, 1080, 0, -1), (2, "Second Screen", 1240, 1080, 8, -1)]);
        assert_eq!(second_display(&thor, &device("AYN", "Thor"), on.0, on.1), Some((2, true)));
        // Settings → Screen & sound → Lower screen Off hides the console deck only: the DS game keeps both screens.
        let off = lower_screen_settings(&serde_json::json!({"second_screen_off": true}));
        assert_eq!(second_display(&duo, &device("Retroid", "Retroid Pocket Duo"), off.0, off.1), Some((4, true)));
        assert_eq!(second_display(&thor, &device("AYN", "Thor"), off.0, off.1), Some((2, true)));
        // One display (the Mini V2 on its own): one screen.
        let one = table(&[(0, "Built-in Screen", 1240, 1080, 0, 1)]);
        assert_eq!(second_display(&one, &device("Retroid", "Retroid Pocket Mini V2"), on.0, on.1), None);
        // Real Retroid Pocket Duo display ids (0: 1080x1920, 2: 1280x960 FLAG_PRESENTATION):
        // split onto display 2 when the player is on display 0, never onto display 2 when the player itself is on display 2.
        let real_duo = table(&[(0, "Built-in Screen", 1080, 1920, 0, -1), (2, "Built-in Screen", 1280, 960, 8, -1)]);
        assert_eq!(second_display_for(&real_duo, &device("Retroid", "Retroid Pocket Duo"), 0, on.0, on.1), Some((2, true)));
        assert_eq!(second_display_for(&real_duo, &device("Retroid", "Retroid Pocket Duo"), 2, on.0, on.1), None);
    }

    #[test]
    fn the_add_on_above_splits_only_when_switched_on_and_a_tv_never_does() {
        let mini = device("Retroid", "Retroid Pocket Mini V2");
        let add_on = table(&[(0, "Built-in Screen", 1240, 1080, 0, 1), (1, "HDMI Screen", 1920, 1080, 8, 2)]);
        assert_eq!(second_display(&add_on, &mini, true, false), None, "external: off unless switched on");
        let on = lower_screen_settings(&serde_json::json!({"second_screen_external": true}));
        assert_eq!(second_display(&add_on, &mini, on.0, on.1), Some((1, false)), "above: the handheld keeps the touch screen");
        // A TV on a phone: at no known place, never split.
        let tv = table(&[(0, "Built-in Screen", 1080, 2400, 0, 1), (3, "HDMI Screen", 3840, 2160, 8, 2)]);
        assert_eq!(second_display(&tv, &device("Google", "Pixel 8"), true, true), None);
    }

    #[test]
    fn the_paused_background_is_the_half_each_display_shows() {
        let mut px = vec![0x111111; 256 * 192];
        px.extend(vec![0x222222; 256 * 192]);
        let frame = crate::image::Image { w: 256, h: 384, px };
        let top = half_image(&frame, Half::Top).unwrap();
        let bottom = half_image(&frame, Half::Bottom).unwrap();
        assert_eq!((top.w, top.h, bottom.w, bottom.h), (256, 192, 256, 192));
        assert!(top.px.iter().all(|&p| p == 0x111111));
        assert!(bottom.px.iter().all(|&p| p == 0x222222));
        assert!(half_image(&crate::image::Image { w: 512, h: 192, px: vec![0; 512 * 192] }, Half::Top).is_none());
    }

    #[test]
    fn gba_ds_splits_stacked_480x640_frames_and_keeps_single_screen_240x160_unsplit() {
        // Only DS cores and gba+gba_ds split across two displays; regular GBA cores stay single-screen.
        assert!(supports("gba", "gba_ds"));
        assert!(supports("nds", "dsperate"));
        assert!(supports("nds", "melondsds"));
        assert!(!supports("gba", "mgba"));
        assert!(!supports("gba", "armgba"));
        assert!(!supports("gb", "gba_ds"));
        assert!(!supports("snes", "bsnes"));

        // gba_ds stacked frame shape: 480x640 (3:4, two 480x320 halves) and integer multiples, never 240x160 or 480x320.
        assert!(stacked_for("gba_ds", (480, 640)));
        assert!(stacked_for("gba_ds", (240, 320)));
        assert!(stacked_for("gba_ds", (960, 1280)));
        assert!(!stacked_for("gba_ds", (240, 160)), "single-screen GBA frame must stay single-screen");
        assert!(!stacked_for("gba_ds", (480, 320)), "2x single-screen GBA frame must stay single-screen");
        assert!(!stacked_for("gba_ds", (480, 660)), "stacked frame with gap is not split");
        assert!(!stacked_for("gba_ds", (256, 384)), "NDS 2:3 shape is not a GBA DS frame");
        assert!(!stacked_for("melondsds", (480, 640)), "GBA DS 3:4 shape is not an NDS frame");

        // shown_split_for splits on stacked 480x640 when second display is ready, falls back cleanly on 240x160 or lost surface.
        let split = Some(Split::new(true, false));
        assert_eq!(shown_split_for("gba_ds", split, Some((480, 640)), true), split);
        assert_eq!(shown_split_for("gba_ds", split, Some((240, 160)), true), None);
        assert_eq!(shown_split_for("gba_ds", split, Some((480, 640)), false), None);

        // Retroid Pocket Duo panels: upper 1920x1080 and lower 1280x960 fit each 480x320 (3:2) half cleanly centred.
        let half = half_size((480, 640));
        assert_eq!(half, (480, 320));
        assert_eq!(fit((1280, 960), half), Rect::new(0, 53, 1280, 853));
        assert_eq!(fit((1920, 1080), half), Rect::new(150, 0, 1620, 1080));

        // Paused background halves extract exact top (game) and bottom (map/HUD) pixels, and return None on 240x160.
        let mut px = vec![0x00112233; 480 * 320];
        px.extend(vec![0x00445566; 480 * 320]);
        let stacked_img = crate::image::Image { w: 480, h: 640, px };
        let top = half_image_for("gba_ds", &stacked_img, Half::Top).unwrap();
        let bottom = half_image_for("gba_ds", &stacked_img, Half::Bottom).unwrap();
        assert_eq!((top.w, top.h, bottom.w, bottom.h), (480, 320, 480, 320));
        assert!(top.px.iter().all(|&p| p == 0x00112233));
        assert!(bottom.px.iter().all(|&p| p == 0x00445566));
        let single_img = crate::image::Image { w: 240, h: 160, px: vec![0; 240 * 160] };
        assert!(half_image_for("gba_ds", &single_img, Half::Top).is_none());

        // Forced options keep game_top and packed output while split, and restore user's choice when unsplit.
        assert_eq!(forced("gba_ds"), &[("gbads_screens", "game_top"), ("gbads_views", "disabled")]);
        let mut start_opts = vec![("gbads_screens", "game_bottom"), ("gbads_views", "enabled"), ("gbads_solar_level", "8")];
        place("gba_ds", &mut start_opts);
        let get = |k: &str| start_opts.iter().find(|(o, _)| *o == k).map(|(_, v)| *v);
        assert_eq!(get("gbads_screens"), Some("game_top"));
        assert_eq!(get("gbads_views"), Some("disabled"));
        assert_eq!(get("gbads_solar_level"), Some("8"));

        let mut now: BTreeMap<String, String> = [
            ("gbads_screens".to_string(), "game_bottom".to_string()),
            ("gbads_views".to_string(), "enabled".to_string()),
        ]
        .into();
        let saved = now.clone();
        let mut ov = Override::default();
        let applied = ov.step("gba_ds", true, |k| now.get(k).cloned(), |k| saved.get(k).cloned());
        assert_eq!(applied, vec![("gbads_screens".into(), "game_top".into()), ("gbads_views".into(), "disabled".into())]);
        for (k, v) in applied {
            now.insert(k, v);
        }
        let restored = ov.step("gba_ds", false, |k| now.get(k).cloned(), |k| saved.get(k).cloned());
        assert_eq!(restored, vec![("gbads_screens".into(), "game_bottom".into()), ("gbads_views".into(), "enabled".into())]);
    }

    #[test]
    fn main_screen_geometry_uses_single_screen_aspect_while_split_for_ds_and_gba_ds() {
        // DS stacked 256x384 (2:3): split uses single-screen 256x192 (4:3); unsplit keeps stacked 256x384 (2:3).
        for core in ["melondsds", "dsperate"] {
            let (sz, aspect, crop) = main_screen_geometry(core, (256, 384), 256.0 / 384.0, Some(Half::Top));
            assert_eq!((sz, crop), ((256, 192), Some(Half::Top)), "{core}");
            assert!((aspect - 4.0 / 3.0).abs() < 1e-6, "{core}: expected 4:3, got {aspect}");
            let (sz, aspect, crop) = main_screen_geometry(core, (512, 768), 256.0 / 384.0, Some(Half::Bottom));
            assert_eq!((sz, crop), ((512, 384), Some(Half::Bottom)), "{core} 2x swapped");
            assert!((aspect - 4.0 / 3.0).abs() < 1e-6);
            let (sz, aspect, crop) = main_screen_geometry(core, (256, 384), 256.0 / 384.0, None);
            assert_eq!((sz, crop), ((256, 384), None), "{core} unsplit");
            assert!((aspect - 2.0 / 3.0).abs() < 1e-6);
            // Non-stacked (side-by-side) frame is never cropped even if split is requested.
            let (sz, aspect, crop) = main_screen_geometry(core, (512, 192), 512.0 / 192.0, Some(Half::Top));
            assert_eq!((sz, crop), ((512, 192), None), "{core} side-by-side");
            assert!((aspect - 8.0 / 3.0).abs() < 1e-6);
        }
        // GBA DS stacked 480x640 / 240x320 (3:4): split uses single-screen 3:2; unsplit keeps 3:4; 240x160 stays uncropped.
        let (sz, aspect, crop) = main_screen_geometry("gba_ds", (480, 640), 0.75, Some(Half::Top));
        assert_eq!((sz, crop), ((480, 320), Some(Half::Top)));
        assert!((aspect - 1.5).abs() < 1e-6, "GBA DS split must be 3:2, got {aspect}");
        let (sz, aspect, crop) = main_screen_geometry("gba_ds", (240, 320), 0.75, Some(Half::Bottom));
        assert_eq!((sz, crop), ((240, 160), Some(Half::Bottom)));
        assert!((aspect - 1.5).abs() < 1e-6);
        let (sz, aspect, crop) = main_screen_geometry("gba_ds", (480, 640), 0.75, None);
        assert_eq!((sz, crop), ((480, 640), None));
        assert!((aspect - 0.75).abs() < 1e-6);
        let (sz, aspect, crop) = main_screen_geometry("gba_ds", (240, 160), 1.5, Some(Half::Top));
        assert_eq!((sz, crop), ((240, 160), None));
        assert!((aspect - 1.5).abs() < 1e-6);
    }

    /// Mirrors Azahar's `libretro_window.cpp` stacked `400x480 * scale` touch conversion:
    /// libretro pointer `-32767..32767` maps onto the whole `400x480` frame, where the bottom
    /// touch screen (`320x240`) sits horizontally centred at `x ∈ [40, 360), y ∈ [240, 480)`.
    fn azahar_touch(p: (i16, i16), scale: u32) -> Option<(i32, i32)> {
        let (fw, fh) = (400.0 * scale as f32, 480.0 * scale as f32);
        let x = (p.0 as f32 + 32767.0) / 65534.0 * fw;
        let y = (p.1 as f32 + 32767.0) / 65534.0 * fh;
        let bx = x / scale as f32 - 40.0;
        let by = y / scale as f32 - 240.0;
        ((0.0..320.0).contains(&bx) && (0.0..240.0).contains(&by)).then_some((bx.floor() as i32, by.floor() as i32))
    }

    #[test]
    fn n3ds_stacked_frame_splits_5_to_3_top_and_cropped_4_to_3_bottom_without_pillarboxes() {
        assert!(is_dual_system("nds") && is_dual_system("3ds"));
        assert!(!is_dual_system("gba") && !is_dual_system("gamecube") && !is_dual_system("wii"));

        // 5:6 stacked 3DS frames at 1x..4x render scale are recognised as N3ds; non-stacked shapes are not.
        for scale in [1u32, 2, 3, 4] {
            let frame = (400 * scale, 480 * scale);
            assert_eq!(profile(frame), Some(DualProfile::N3ds), "{scale}x");
            assert!(stacked(frame), "{scale}x");
            assert_eq!(screen_size(frame, Half::Top), (400 * scale, 240 * scale));
            assert_eq!(screen_size(frame, Half::Bottom), (320 * scale, 240 * scale));
        }
        assert_eq!(profile((720, 240)), None, "3DS side-by-side is not split");
        assert_eq!(profile((400, 240)), None, "3DS single top screen is not split");
        assert_eq!(profile((320, 240)), None, "3DS single bottom screen is not split");

        // Exact UV rects for Azahar's stacked 5:6 output.
        assert_eq!(DualProfile::N3ds.uv(Half::Top), UvRect { u0: 0.0, u1: 1.0, v0: 0.0, v1: 0.5 });
        assert_eq!(DualProfile::N3ds.uv(Half::Bottom), UvRect { u0: 0.1, u1: 0.9, v0: 0.5, v1: 1.0 });

        // Retroid Pocket Duo normal: top 1920x1080 shows 5:3 (1800x1080), bottom 1280x960 is 100% filled (4:3).
        let top_rect = fit(TOP_DISPLAY, screen_size((400, 480), Half::Top)).gl(TOP_DISPLAY.1);
        assert_eq!(top_rect, Rect::new(60, 0, 1800, 1080));
        let top_vp = stacked_viewport_for(DualProfile::N3ds, top_rect, Half::Top);
        assert_eq!(top_vp, Rect::new(60, -1080, 1800, 2160));
        assert_eq!((top_vp.y + top_vp.h / 2, top_vp.y + top_vp.h), (top_rect.y, top_rect.y + top_rect.h));

        let bot_rect = fit((1280, 960), screen_size((400, 480), Half::Bottom)).gl(960);
        assert_eq!(bot_rect, Rect::new(0, 0, 1280, 960), "3DS bottom fills Duo's 4:3 OLED edge to edge");
        let bot_vp = stacked_viewport_for(DualProfile::N3ds, bot_rect, Half::Bottom);
        assert_eq!(bot_vp, Rect::new(-160, 0, 1600, 1920), "left/right 10% pillarboxes clipped outside scissor");
        // Verify exact UV mapping at the scissor's left and right edges: u = 0.1 and u = 0.9.
        let u_left = (bot_rect.x - bot_vp.x) as f64 / bot_vp.w as f64;
        let u_right = (bot_rect.x + bot_rect.w - bot_vp.x) as f64 / bot_vp.w as f64;
        assert!((u_left - 0.1).abs() < 1e-6 && (u_right - 0.9).abs() < 1e-6, "u=[{u_left}, {u_right}]");

        // Swapped on Duo: main 1920x1080 shows 4:3 bottom screen (1440x1080), lower 1280x960 shows 5:3 top (1280x768).
        let swap_main = fit(TOP_DISPLAY, screen_size((400, 480), Half::Bottom)).gl(TOP_DISPLAY.1);
        assert_eq!(swap_main, Rect::new(240, 0, 1440, 1080));
        let swap_main_vp = stacked_viewport_for(DualProfile::N3ds, swap_main, Half::Bottom);
        assert_eq!(swap_main_vp, Rect::new(60, 0, 1800, 2160));
        let u_left = (swap_main.x - swap_main_vp.x) as f64 / swap_main_vp.w as f64;
        let u_right = (swap_main.x + swap_main.w - swap_main_vp.x) as f64 / swap_main_vp.w as f64;
        assert!((u_left - 0.1).abs() < 1e-6 && (u_right - 0.9).abs() < 1e-6, "swapped u=[{u_left}, {u_right}]");

        let swap_low = fit((1280, 960), screen_size((400, 480), Half::Top));
        assert_eq!(swap_low, Rect::new(0, 96, 1280, 768));

        // Paused-menu CPU crop strips the black pillarboxes from the 3DS bottom half.
        let mut px = vec![0x111111u32; 400 * 240];
        for _y in 0..240 {
            px.extend(std::iter::repeat_n(0x000000u32, 40));
            px.extend(std::iter::repeat_n(0x336699u32, 320));
            px.extend(std::iter::repeat_n(0x000000u32, 40));
        }
        let img = crate::image::Image { w: 400, h: 480, px };
        let top_img = half_image(&img, Half::Top).unwrap();
        let bot_img = half_image(&img, Half::Bottom).unwrap();
        assert_eq!((top_img.w, top_img.h), (400, 240));
        assert!(top_img.px.iter().all(|&p| p == 0x111111));
        assert_eq!((bot_img.w, bot_img.h), (320, 240));
        assert!(bot_img.px.iter().all(|&p| p == 0x336699), "no pillarbox pixels leak into cropped 3DS bottom image");
    }

    #[test]
    fn n3ds_touch_remaps_onto_x_01_to_09_and_y_05_to_10_normal_and_swapped() {
        // Normal on Duo lower display (1280x960), Thor lower display (1240x1080), and swapped on Duo main display (1920x1080).
        let surfaces = [
            ((1280, 960), fit((1280, 960), N3DS_BOTTOM_SCREEN)),
            ((1240, 1080), fit((1240, 1080), N3DS_BOTTOM_SCREEN)),
            (TOP_DISPLAY, fit(TOP_DISPLAY, N3DS_BOTTOM_SCREEN)),
        ];
        for (surface, rect) in surfaces {
            let at = |tx: f32, ty: f32| (rect.x as f32 + tx * rect.w as f32, rect.y as f32 + ty * rect.h as f32);
            let cases = [
                ((0.0, 0.0), (0, 0)),
                ((0.5, 0.5), (160, 120)),
                ((0.9999, 0.0), (319, 0)),
                ((0.0, 0.9999), (0, 239)),
                ((0.9999, 0.9999), (319, 239)),
                ((0.25, 0.75), (80, 180)),
            ];
            for ((tx, ty), want) in cases {
                let p = pointer_for(DualProfile::N3ds, Half::Bottom, rect, at(tx, ty), false)
                    .unwrap_or_else(|| panic!("{surface:?} {tx},{ty}: no stylus"));
                // Verify exact normalized core range: x_core ∈ [0.1, 0.9], y_core ∈ [0.5, 1.0].
                let x_core = (p.0 as f32 + 32767.0) / 65534.0;
                let y_core = (p.1 as f32 + 32767.0) / 65534.0;
                assert!((0.1..=0.9).contains(&x_core), "x_core={x_core} outside [0.1, 0.9] for {tx},{ty}");
                assert!((0.5..=1.0).contains(&y_core), "y_core={y_core} outside [0.5, 1.0] for {tx},{ty}");
                for scale in [1u32, 2, 3, 4] {
                    assert_eq!(azahar_touch(p, scale), Some(want), "Azahar {scale}x {surface:?} at {tx},{ty}: {p:?}");
                }
            }
            // Top screen never takes stylus, whether normal or swapped.
            assert_eq!(pointer_for(DualProfile::N3ds, Half::Top, rect, at(0.5, 0.5), false), None);
            assert_eq!(pointer_for(DualProfile::N3ds, Half::Top, rect, at(0.5, 0.5), true), None);
        }

        // Every single 320x240 bottom-screen pixel on Duo (4 physical pixels per 3DS pixel) reaches its exact pixel.
        let duo_bot = fit((1280, 960), N3DS_BOTTOM_SCREEN);
        for y in 0..240 {
            for x in 0..320 {
                let p = pointer_for(DualProfile::N3ds, Half::Bottom, duo_bot, (x as f32 * 4.0 + 2.0, y as f32 * 4.0 + 2.0), false).unwrap();
                assert_eq!(azahar_touch(p, 2), Some((x, y)), "pixel ({x}, {y})");
            }
        }

        // Swapped lower display shows Half::Top -> lower_touch_for rejects taps; normal lower shows Half::Bottom -> maps via 3DS profile.
        let (h, ev) = lower_touch_for(DualProfile::N3ds, None, 0, (640.0, 480.0), phase::DOWN, false, Some((Half::Bottom, duo_bot)));
        assert_eq!(h, Some(LOWER_FINGER));
        assert_eq!(azahar_touch(ev.unwrap().unwrap(), 1), Some((160, 120)));
        assert_eq!(
            lower_touch_for(DualProfile::N3ds, None, 0, (640.0, 480.0), phase::DOWN, false, Some((Half::Top, fit((1280, 960), N3DS_TOP_SCREEN)))),
            (None, None),
            "swapped lower display showing 3DS top screen takes no stylus"
        );
    }

    #[test]
    fn azahar_split_forces_default_stacked_layout_and_restores_saved_layout_when_display_goes() {
        let mut now: BTreeMap<String, String> = [
            ("citra_layout_option".to_string(), "side_by_side".to_string()),
            ("citra_swap_screen".to_string(), "Bottom".to_string()),
        ].into();
        let saved = now.clone();
        let mut o = Override::default();
        let set = o.step("azahar", true, |k| now.get(k).cloned(), |k| saved.get(k).cloned());
        for (k, v) in &set {
            now.insert(k.clone(), v.clone());
        }
        assert_eq!(now["citra_layout_option"], "default");
        assert_eq!(now["citra_swap_screen"], "Top");
        let restore = o.step("azahar", false, |k| now.get(k).cloned(), |k| saved.get(k).cloned());
        for (k, v) in &restore {
            now.insert(k.clone(), v.clone());
        }
        assert_eq!(now, saved);

        let mut opts = vec![("citra_layout_option", "side_by_side"), ("citra_resolution_factor", "2")];
        place("azahar", &mut opts);
        assert!(opts.contains(&("citra_layout_option", "default")));
        assert!(opts.contains(&("citra_swap_screen", "Top")));
        assert!(opts.contains(&("citra_resolution_factor", "2")));
    }

    #[test]
    fn azahar_split_intercepts_l3_and_swaps_displays_without_leaking_to_core() {
        let mut sb = SplitButtons::default();
        let a_and_l3 = (1 << 8) | BUTTON_L3;
        // Rising edge of L3 in active 3DS split: L3 is stripped from Azahar, A stays intact, frontend swaps once.
        assert_eq!(sb.apply(DualProfile::N3ds, true, a_and_l3), (1 << 8, true));
        // Held L3 on subsequent frames: still stripped, no repeated swap.
        assert_eq!(sb.apply(DualProfile::N3ds, true, a_and_l3), (1 << 8, false));
        // Release, then fresh press swaps back once while still never reaching Azahar.
        assert_eq!(sb.apply(DualProfile::N3ds, true, 0), (0, false));
        assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3), (0, true));

        // Suppressed L3 (e.g. HOME shortcut held) neither triggers a spurious swap nor leaks to Azahar.
        sb.suppress(BUTTON_L3);
        assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3), (0, false));
        assert_eq!(sb.apply(DualProfile::N3ds, true, 0), (0, false));
        assert_eq!(sb.apply(DualProfile::N3ds, true, BUTTON_L3), (0, true));

        // Single-screen 3DS (split off): L3 reaches Azahar normally and triggers no frontend split swap.
        assert_eq!(sb.apply(DualProfile::N3ds, false, a_and_l3), (a_and_l3, false));

        // Active NDS split: masks R3 (layout cycle) and leaves L3 alone.
        assert_eq!(sb.apply(DualProfile::Nds, true, BUTTON_R3 | BUTTON_L3 | (1 << 8)), (BUTTON_L3 | (1 << 8), false));
        assert_eq!(DualProfile::for_system("3ds"), Some(DualProfile::N3ds));
        assert_eq!(DualProfile::for_system("nds"), Some(DualProfile::Nds));
        assert_eq!(DualProfile::for_system("gba"), None);
    }

    #[test]
    fn split_swap_availability_distinguishes_nds_3ds_gba_ds_and_regular_gba() {
        // NDS: available while split on any supported core, off when single-screen.
        assert!(split_swap_available("nds", "melondsds", true, Some((256, 384))));
        assert!(split_swap_available("nds", "dsperate", true, Some((256, 384))));
        assert!(split_swap_available("nds", "dsperate", true, None));
        assert!(!split_swap_available("nds", "dsperate", false, Some((256, 384))));

        // 3DS: available while split on Azahar, off when single-screen.
        assert!(split_swap_available("3ds", "azahar", true, Some((400, 480))));
        assert!(split_swap_available("3ds", "azahar", true, None));
        assert!(!split_swap_available("3ds", "azahar", false, Some((400, 480))));

        // GBA DS: available only when split AND a stacked 3:4 frame is actually live (not before first frame or on 240x160 single-screen).
        assert!(split_swap_available("gba", "gba_ds", true, Some((480, 640))));
        assert!(split_swap_available("gba", "gba_ds", true, Some((240, 320))));
        assert!(!split_swap_available("gba", "gba_ds", true, None), "GBA DS waits for a stacked frame before claiming split swap");
        assert!(!split_swap_available("gba", "gba_ds", true, Some((240, 160))), "single-screen GBA DS game does not split");
        assert!(!split_swap_available("gba", "gba_ds", false, Some((480, 640))));

        // Regular GBA cores: NEVER offer split swap.
        for core in ["mgba", "armgba", ""] {
            assert!(!split_swap_available("gba", core, true, Some((240, 160))), "regular GBA {core}");
            assert!(!split_swap_available("gba", core, true, Some((480, 640))), "regular GBA {core}");
            assert!(!split_swap_available("gba", core, true, None), "regular GBA {core}");
        }
        assert!(!split_swap_available("snes", "bsnes", true, None));
    }

    #[test]
    fn split_swap_help_and_pause_notes_are_honest_for_nds_3ds_and_gba_ds() {
        let label = crate::controls::physical_label;

        // NDS with Screen layout mapped (R2): tap swaps, pause menu Swap screens named, zero hold/R3 promise.
        let nds_mapped = crate::controls::Mapping::defaults_on("nds", false);
        let help = split_swap_help("nds", &nds_mapped, label);
        assert!(help.contains("R2") && help.contains("Swap screens"), "{help}");
        assert!(!help.to_lowercase().contains("hold") && !help.contains("R3") && !help.contains("next layout"), "{help}");
        let note = split_swap_pause_note("nds", &nds_mapped, label);
        assert!(note.contains("R2") && !note.to_lowercase().contains("hold") && !note.contains("R3"), "{note}");

        // NDS without Screen layout mapped (stick pad): honest pause-menu instruction, zero R3/hold promise.
        let nds_unmapped = crate::controls::Mapping::defaults_on("nds", true);
        let help = split_swap_help("nds", &nds_unmapped, label);
        assert!(help.contains("Swap screens"), "{help}");
        assert!(!help.to_lowercase().contains("hold") && !help.contains("R3") && !help.contains("next layout"), "{help}");
        let note = split_swap_pause_note("nds", &nds_unmapped, label);
        assert_eq!(note, "Swap top and bottom displays.");

        // 3DS with L3 mapped (default) and with L3 unmapped.
        let n3ds = crate::controls::Mapping::defaults("3ds");
        let help = split_swap_help("3ds", &n3ds, label);
        assert!(help.contains("L3") && help.contains("Swap screens"), "{help}");
        assert!(!help.to_lowercase().contains("hold") && !help.contains("R3"), "{help}");
        let note = split_swap_pause_note("3ds", &n3ds, label);
        assert!(note.contains("L3") && !note.to_lowercase().contains("hold") && !note.contains("R3"), "{note}");

        let mut n3ds_unmapped = n3ds;
        n3ds_unmapped.assign(14, None);
        let help = split_swap_help("3ds", &n3ds_unmapped, label);
        assert!(help.contains("Swap screens") && !help.contains("L3") && !help.contains("R3"), "{help}");
        assert_eq!(split_swap_pause_note("3ds", &n3ds_unmapped, label), "Swap top and bottom displays.");

        // GBA DS vs non-dual systems.
        let gba = crate::controls::Mapping::defaults("gba");
        let help = split_swap_help("gba", &gba, label);
        assert!(help.contains("Swap screens") && !help.contains("R3") && !help.to_lowercase().contains("hold"), "{help}");
        assert_eq!(split_swap_pause_note("gba", &gba, label), "Swap top and bottom displays.");
        assert_eq!(split_swap_help("snes", &crate::controls::Mapping::defaults("snes"), label), "");
    }
}
