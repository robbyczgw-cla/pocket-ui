//! Android's second display (docs/ANDROID-DUAL-SCREEN.md): which of the displays Android lists is the second screen,
//! where it sits against the shelf's, and whether the console deck (`console_deck`) goes on it.
//!
//! Plain functions over the table `SecondDisplay.java` sends (one line per display), so the host tests check every
//! device shape without a device. The Activity's own display (`DEFAULT`, where Android puts pocket-ui and sends the
//! Home press) keeps the shelf. What differs between devices is where the other display is:
//!
//! - AYN Thor, Retroid Pocket Duo, Anbernic RG DDS: two built-in panels, Android's main display is the upper one, the
//!   other is below. The deck goes on the other one (a `Presentation`).
//! - Retroid's Dual Screen Add-on (USB-C, on a Mini V2, RP5 or RP6): the handheld's own panel is Android's main display
//!   and lies below; the add-on is an external display above it. Some firmware of the AYANEO Pocket DS does the same with
//!   two built-in panels. The deck then belongs on the main display and the shelf on the other (`Place::Above`): this
//!   build shows no deck there yet and opens one-screen games on the upper display.
//! - A TV or monitor on USB-C or HDMI: an external display at no known place (`Place::Beside`). Never automatic: a
//!   docked handheld keeps showing the shelf where it is. Settings → Screen & sound → Lower screen switches it on.
//!
//! Elsewhere (one display, a phone, a TV box) `pick` finds nothing and nothing is made.

/// Android's main display (`Display.DEFAULT_DISPLAY`): the Activity's, the shelf's.
pub const DEFAULT: i32 = 0;

/// `Display.FLAG_PRIVATE`: only the app that made it may show anything there (a recorder's, a cast's).
pub const FLAG_PRIVATE: u32 = 1 << 2;
/// `Display.FLAG_PRESENTATION`: Android offers it for a `Presentation`.
pub const FLAG_PRESENTATION: u32 = 1 << 3;

/// `Display.getType()` (read by `SecondDisplay.java`, -1 when Android doesn't say).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A panel built into the device (`TYPE_INTERNAL`).
    Internal,
    /// HDMI or USB-C DisplayPort (`TYPE_EXTERNAL`): a TV, a monitor, Retroid's add-on.
    External,
    /// Miracast (`TYPE_WIFI`).
    Wifi,
    /// Developer options' simulated display (`TYPE_OVERLAY`, `overlay_display_devices`).
    Overlay,
    /// An app's own display (`TYPE_VIRTUAL`): screen recorders, casting, the emulator's extra displays on some images.
    Virtual,
    Unknown,
}

impl Kind {
    pub fn of(code: i32) -> Kind {
        match code {
            1 => Kind::Internal,
            2 => Kind::External,
            3 => Kind::Wifi,
            4 => Kind::Overlay,
            5 => Kind::Virtual,
            _ => Kind::Unknown,
        }
    }
}

/// `Display.STATE_OFF`: the panel is switched off (a closed lid, the device's own "bottom screen off").
pub const STATE_OFF: i32 = 1;

/// One display as Android lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub id: i32,
    pub name: String,
    /// Its size in pixels, as it stands now (`Display.getRealSize`).
    pub w: u32,
    pub h: u32,
    pub flags: u32,
    pub kind: Kind,
    /// `Display.getState()`.
    pub state: i32,
    /// What Android says about its pixels: `DisplayMetrics.xdpi` and `ydpi` in tenths, and `densityDpi` (None from a table
    /// without them). The deck's type is sized in this panel's millimetres (`Panel::ppi`), not the shelf's.
    pub dpi: Option<(u32, u32, u32)>,
}

impl Panel {
    /// Its pixels an inch, read as the shelf's display is (`type_scale::android_ppi_from`): the measured density where it
    /// reads as a real panel, else the density class; None where neither does or the table didn't say.
    pub fn ppi(&self) -> Option<f32> {
        let (x, y, class) = self.dpi?;
        crate::type_scale::android_ppi_from(x as f32 / 10.0, y as f32 / 10.0, class as f32, (self.w, self.h))
    }
}

/// The device, as `android.os.Build` names it, and the QA override (`debug.pocketui.second`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub manufacturer: String,
    pub model: String,
    /// `builtin-below` or `builtin-above`: the second display counts as a built-in panel at that place (an emulator or an
    /// overlay display standing in for a dual-screen handheld). Anything else: no override.
    pub force: String,
}

/// Where the second display is against the shelf's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Below the shelf: the deck goes there (AYN Thor and most dual-screen handhelds).
    Below,
    /// Above the shelf: the deck belongs on the shelf's display and the shelf above (Retroid's add-on). One-screen
    /// games open above.
    Above,
    /// Somewhere else: a TV or monitor.
    Beside,
}

/// The second display that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub main: Panel,
    pub other: Panel,
    /// A panel of the device itself (or forced so for QA): the deck is on by default. External: only when switched on.
    pub built_in: bool,
    pub place: Place,
}

/// The table `SecondDisplay.java` sends: one line per display, `id name w h flags type state xdpi ydpi densityDpi`
/// separated by tabs (the name's own tabs and line breaks are replaced there; the last three may be missing). Lines it
/// can't read are left out.
pub fn parse(table: &str) -> Vec<Panel> {
    table
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 7 {
                return None;
            }
            Some(Panel {
                id: f[0].trim().parse().ok()?,
                name: f[1].trim().to_string(),
                w: f[2].trim().parse().ok()?,
                h: f[3].trim().parse().ok()?,
                flags: f[4].trim().parse().ok()?,
                kind: Kind::of(f[5].trim().parse().ok()?),
                state: f[6].trim().parse().ok()?,
                dpi: dpi_of(&f),
            })
        })
        .collect()
}

/// The density columns of a table line: xdpi and ydpi (in tenths) and densityDpi, all three or none.
fn dpi_of(f: &[&str]) -> Option<(u32, u32, u32)> {
    let num = |i: usize| f.get(i).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0 && *v < 10_000.0);
    Some(((num(7)? * 10.0).round() as u32, (num(8)? * 10.0).round() as u32, num(9)?.round() as u32))
}

/// A handheld whose two panels are both its own (Android may not say `TYPE_INTERNAL` for the second one).
pub fn known_dual(device: &Device) -> bool {
    crate::handheld_profile::HandheldCaps::from_android(&device.manufacturer, &device.model, "", (0, 0)).dual_screen
}

/// A panel of the device itself: Android says so (`TYPE_INTERNAL`), or doesn't say and names it "Built-in Screen" as it
/// names its own panels.
fn internal(p: &Panel) -> bool {
    p.kind == Kind::Internal || (p.kind == Kind::Unknown && p.name.to_lowercase().contains("built-in"))
}

/// Whether a panel's name explicitly identifies an external HDMI/TV/monitor panel (even when Android hides `getType()`).
fn external_name(p: &Panel) -> bool {
    let lower = p.name.to_lowercase();
    lower.contains("hdmi") || lower.contains("monitor") || lower.contains("displayport") || lower.contains(" tv") || lower == "tv"
}

/// Whether `p` is a built-in panel on `device`: explicitly external/wireless/overlay panels are never promoted to
/// built-in by the dual-screen model heuristic (so an HDMI TV plugged in while the built-in lower panel is off stays
/// external and `Place::Beside`).
fn is_built_in(p: &Panel, dual: bool) -> bool {
    internal(p) || (dual && p.kind == Kind::Unknown && !external_name(p))
}

/// Whether an external 1920x1080 panel can be Retroid's add-on (a 5.5" panel clamped above the handheld) rather than a
/// TV or monitor of the same resolution: not measured larger than a handheld's panel. Android names every external
/// display alike ("HDMI Screen", the add-on's USB-C panel too), so only its measured density tells them apart (from the
/// panel's EDID); a table without it, or with the framework's 160/160 placeholder, can't, and keeps the add-on's place.
fn add_on_panel(p: &Panel) -> bool {
    if p.kind != Kind::External || p.w.max(p.h) != 1920 || p.w.min(p.h) != 1080 {
        return false;
    }
    match p.dpi {
        Some((x, y, _)) if !(x == 1600 && y == 1600) && x > 0 && y > 0 => {
            let measured = (x + y) as f32 / 20.0;
            // 1920x1080 is 2203 pixels across: a handheld's panel stays well under 9".
            2203.0 / measured < 9.0
        }
        _ => true,
    }
}

/// A Retroid handheld (its add-on clamps above it).
fn retroid(device: &Device) -> bool {
    device.manufacturer.to_lowercase().contains("retroid")
}

/// The long side over the short one, in thousandths: 1777 for 16:9, 1333 for 4:3, 1148 for 1240x1080.
fn aspect(p: &Panel) -> u32 {
    let (long, short) = (p.w.max(p.h), p.w.min(p.h).max(1));
    (long as u64 * 1000 / short as u64) as u32
}

/// Two built-in panels: the wider one is the upper (16:9 or 5:3 above, 4:3 or squarer below, on every dual-screen
/// handheld so far). Equal shapes: Android's main display is the upper one.
fn built_in_place(main: &Panel, other: &Panel) -> Place {
    let (a, b) = (aspect(main), aspect(other));
    // Within 3 %: the same shape (two 640x480 panels).
    if a.abs_diff(b) * 100 <= a.max(b) * 3 || a > b {
        Place::Below
    } else {
        Place::Above
    }
}

/// The second display, if there is one that can take a `Presentation`: not the main one, not private, not switched
/// off, not an app's virtual display (unless forced). Several: a built-in one first, then one Android offers for
/// presentations, then the lowest id. Assumes the Activity runs on `DEFAULT`; use [`pick_for`] when the Activity's
/// own display id is known.
pub fn pick(panels: &[Panel], device: &Device) -> Option<Pair> {
    pick_for(panels, device, DEFAULT)
}

/// Like [`pick`], explicitly excluding the Activity's own display (`own_display_id`) so a `Presentation` is never
/// planned over the Activity that hosts it (e.g. if Android launched or kept the Activity on a secondary display).
/// Negative `own_display_id` falls back to `DEFAULT`.
pub fn pick_for(panels: &[Panel], device: &Device, own_display_id: i32) -> Option<Pair> {
    let own = if own_display_id >= 0 { own_display_id } else { DEFAULT };
    let main = panels.iter().find(|p| p.id == own)?.clone();
    let force = match device.force.trim() {
        "builtin-below" => Some(Place::Below),
        "builtin-above" => Some(Place::Above),
        _ => None,
    };
    let dual = known_dual(device);
    let usable = |p: &&Panel| {
        p.id != DEFAULT
            && p.id != own
            && p.flags & FLAG_PRIVATE == 0
            && p.state != STATE_OFF
            && p.w > 0
            && p.h > 0
            && (p.kind != Kind::Virtual || force.is_some())
    };
    let rank = |p: &Panel| {
        let built_in = is_built_in(p, dual);
        (!built_in, p.flags & FLAG_PRESENTATION == 0, p.id)
    };
    let other = panels.iter().filter(usable).min_by_key(|p| rank(p))?.clone();
    let built_in = force.is_some() || is_built_in(&other, dual);
    let place = match force {
        Some(place) => place,
        None if built_in => built_in_place(&main, &other),
        // Retroid's add-on: a USB-C panel on a single-screen Retroid handheld, 1080x1920 (portrait as it comes) or
        // turned to 1920x1080. Known built-in dual-screen models do not treat an external HDMI display as the add-on, and
        // a 1080p TV or monitor on a single-screen Retroid is no add-on either (`add_on_panel`).
        None if !dual && retroid(device) && add_on_panel(&other) => Place::Above,
        None => Place::Beside,
    };
    Some(Pair { main, other, built_in, place })
}

/// The choices of Settings → Screen & sound → Lower screen that count for this pair: built-in panels follow
/// `built_in_on` (on unless switched off), anything external `external_on` (off unless switched on).
pub fn wanted(pair: &Pair, built_in_on: bool, external_on: bool) -> bool {
    if pair.built_in {
        built_in_on
    } else {
        external_on
    }
}

/// What this build does with the pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The display the console deck is shown on (a `Presentation`), None for none.
    pub deck: Option<i32>,
    /// The display one-screen games open on (`ActivityOptions.setLaunchDisplayId`), None for Android's choice (the
    /// Activity's display). DS and 3DS emulators always get Android's choice: they place both screens themselves.
    pub game: Option<i32>,
}

/// The plan for `pair` (None: one display) with the deck `on` or not.
pub fn plan(pair: Option<&Pair>, on: bool) -> Plan {
    let Some(pair) = pair else { return Plan { deck: None, game: None } };
    match pair.place {
        Place::Below | Place::Beside => Plan { deck: on.then_some(pair.other.id), game: None },
        // The shelf would have to move above for the deck to go below it (the swap): not in this build. A one-screen
        // game opens on the larger screen above, as on a dual-screen handheld.
        Place::Above => Plan { deck: None, game: on.then_some(pair.other.id) },
    }
}

/// The log line for a new table: what was found and what is done with it, readable without the code.
pub fn log_line(panels: &[Panel], device: &Device, pair: Option<&Pair>, plan: Plan) -> String {
    let list: Vec<String> = panels
        .iter()
        .map(|p| {
            let ppi = p.ppi().map_or(String::new(), |v| format!(" {v:.0} ppi"));
            format!("{} {:?} {}x{}{ppi} {:?} flags {} state {}", p.id, p.name, p.w, p.h, p.kind, p.flags, p.state)
        })
        .collect();
    let found = match pair {
        None => "no second display".to_string(),
        Some(p) => format!(
            "second display {} ({}, {:?} the shelf's)",
            p.other.id,
            if p.built_in { "built in" } else { "external" },
            p.place
        ),
    };
    format!(
        "second display: {} {} [{}]{}; {found}; deck {}, games on {}",
        device.manufacturer,
        device.model,
        list.join("; "),
        if device.force.is_empty() { String::new() } else { format!(" forced {}", device.force) },
        plan.deck.map_or("none".to_string(), |d| format!("on {d}")),
        plan.game.map_or("Android's choice".to_string(), |d| d.to_string()),
    )
}

/// The systems whose emulator puts its second picture on the second screen itself (DraStic and melonDS for DS and
/// DSiWare, Azahar for 3DS, pocket-ui's own player for DS: `ds_dual`). pocket-ui leaves the screen lit for those and
/// takes its window off it.
pub fn emulator_owns_both(system: &str) -> bool {
    matches!(system, "nds" | "ndsiware" | "3ds")
}

/// A game whose emulator draws on both screens itself (DS, 3DS): it opens where Android puts it, with both screens free.
pub fn game_display(plan: Plan, system: &str) -> Option<i32> {
    if emulator_owns_both(system) {
        None
    } else {
        plan.game
    }
}

/// [`game_display`] when the chosen core is known: GBA DS (`gba_ds`) also splits across both displays in our player.
pub fn game_display_for(plan: Plan, system: &str, core: &str) -> Option<i32> {
    if emulator_owns_both(system) || crate::ds_dual::supports(system, core) {
        None
    } else {
        plan.game
    }
}

/// What our player (pocket-core's Android Activity) does with the second display during one of its games, and which
/// display that is (`lower_deck`): a built-in panel below or above the shelf, the paused deck under the pause menu and
/// while playing what Settings › Screen & sound › While playing says (`play`: black, the console desk, or the game's
/// manual and notes), with `on` (Lower screen); black the whole game when Lower screen is switched off, whatever While
/// playing says. A DS or 3DS game split over both panels draws its other screen there (`launch_targets` hands it
/// While playing Off: the split owns that panel while playing); without the split the panel is still ready.
/// A TV or an add-on (`Place::Beside`, an external panel above) stays as Android has it.
/// Games in other emulator apps get no say from here: they draw on both displays themselves.
pub fn player_lower(pair: Option<&Pair>, on: bool, play: crate::lower_deck::LowerPlayMode) -> Option<(i32, crate::lower_deck::Mode)> {
    let pair = pair.filter(|p| p.built_in && matches!(p.place, Place::Below | Place::Above))?;
    Some((pair.other.id, other_panel_mode(on, play)))
}

/// What our player shows on the built-in panel its one-screen game is not on, wherever that panel is: the paused deck
/// under the pause menu and While playing's choice while playing (Lower screen on), or black the whole game (Lower
/// screen Off overrides While playing). One rule for every layout, so the second panel never has a look of its own per
/// device (`launch_targets`).
pub fn other_panel_mode(on: bool, play: crate::lower_deck::LowerPlayMode) -> crate::lower_deck::Mode {
    if on {
        play.mode()
    } else {
        crate::lower_deck::Mode::Dark
    }
}

/// Settings › Screen & sound › While playing is offered: Android has a built-in second panel below or above the shelf
/// (our player's lower display) and Lower screen is on for it (`lower_play_for`). Set by the handheld view whenever the
/// displays or Lower screen change (`app_android_second`); read by the Settings list (`device::hides_in`).
static LOWER_PLAY_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static TEST_LOWER_PLAY_AVAILABLE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub fn lower_play_available() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_LOWER_PLAY_AVAILABLE.with(|c| c.get()) {
        return v;
    }
    LOWER_PLAY_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_lower_play_available(available: bool) {
    LOWER_PLAY_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

/// Runs `f` with a thread-local `lower_play_available()` override so parallel tests never race on the process atomic.
#[cfg(test)]
pub fn with_lower_play_available<T>(available: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_LOWER_PLAY_AVAILABLE.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_LOWER_PLAY_AVAILABLE.with(|c| c.replace(Some(available)));
    let _reset = Reset(prev);
    f()
}

/// Whether While playing applies to `pair` with Lower screen `on`: a built-in panel below or above, Lower screen on.
pub fn lower_play_for(pair: Option<&Pair>, on: bool) -> bool {
    on && pair.is_some_and(|p| p.built_in && matches!(p.place, Place::Below | Place::Above))
}

/// The deck Presentation's surface as the handheld view paints into it (`app_android_second`): the window, its size,
/// a turn that every new surface or loss moves on, and the Presentation it belongs to. Android may report an earlier
/// Presentation's `surfaceDestroyed` after the next one's `surfaceChanged`; only the Presentation that holds the slot
/// empties it, and a late report of an earlier one never replaces a newer surface.
pub struct SurfaceSlot<W> {
    pub window: Option<W>,
    pub size: (u32, u32),
    pub turn: u64,
    presentation: u64,
}

impl<W> SurfaceSlot<W> {
    pub const fn new() -> Self {
        Self { window: None, size: (0, 0), turn: 0, presentation: 0 }
    }

    /// Presentation `presentation` (counted up by `SecondDisplay.java` for each one it makes) has a surface of `size`:
    /// false, and nothing changes, for one older than the slot's.
    pub fn changed(&mut self, presentation: u64, window: Option<W>, size: (u32, u32)) -> bool {
        if presentation < self.presentation {
            return false;
        }
        self.presentation = presentation;
        self.window = window;
        self.size = size;
        self.turn += 1;
        true
    }

    /// Presentation `presentation`'s surface went: false, and the slot stays, when another one holds it.
    pub fn gone(&mut self, presentation: u64) -> bool {
        if presentation != self.presentation || self.window.is_none() {
            return false;
        }
        self.window = None;
        self.turn += 1;
        true
    }

    /// A surface of non-zero size is there to paint into.
    pub fn shows(&self) -> bool {
        self.window.is_some() && self.size.0 > 0 && self.size.1 > 0
    }
}

impl<W> Default for SurfaceSlot<W> {
    fn default() -> Self {
        Self::new()
    }
}

/// Single-pointer gate for touches delivered from Android's lower `Presentation` (`SecondDisplay.java`): tracks the
/// active primary pointer id across down/move/up/cancel so lifting the first finger while a second finger stays down
/// never lets the second finger take over a box drag or tap an unintended key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TouchGate {
    active: Option<i32>,
}

/// Touch phase emitted by [`TouchGate::step`] (independent of `crate::touch` so `android/player` builds with
/// `--no-default-features`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
}

/// Event emitted by [`TouchGate::step`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchOut {
    Touch { phase: TouchPhase, x: f32, y: f32 },
    Cancel,
}

impl TouchGate {
    pub const fn new() -> Self {
        Self { active: None }
    }

    pub fn reset(&mut self) {
        self.active = None;
    }

    /// Filters a raw Android `MotionEvent` action (`0` DOWN, `1` UP, `2` MOVE, `3` CANCEL, `5` POINTER_DOWN,
    /// `6` POINTER_UP) tagged with `pointer_id` and normalized `(x, y)` coordinates.
    pub fn step(&mut self, action: i32, pointer_id: i32, x: f32, y: f32) -> Option<TouchOut> {
        match action {
            0 => {
                self.active = Some(pointer_id);
                Some(TouchOut::Touch { phase: TouchPhase::Down, x, y })
            }
            5 => None,
            2 => (self.active == Some(pointer_id)).then_some(TouchOut::Touch { phase: TouchPhase::Move, x, y }),
            6 => {
                if self.active == Some(pointer_id) {
                    self.active = None;
                    Some(TouchOut::Touch { phase: TouchPhase::Up, x, y })
                } else {
                    None
                }
            }
            1 => {
                let expected = self.active.take();
                (expected == Some(pointer_id)).then_some(TouchOut::Touch { phase: TouchPhase::Up, x, y })
            }
            3 => self.active.take().map(|_| TouchOut::Cancel),
            _ => None,
        }
    }
}

/// Whether the upper shelf may leave a system case's console out because the deck below shows it larger: the deck takes
/// the console's part (`takes`) and really shows a picture there. `surface`: on Android whether the Presentation has a
/// surface to paint into; None where the deck has a window of its own (Linux).
pub fn deck_replaces_console(takes: bool, surface: Option<bool>) -> bool {
    takes && surface.unwrap_or(true)
}

/// Game setting key for choosing which screen a single-screen game plays on (dual-screen Android handhelds).
pub const PLAY_ON_KEY: &str = "play_on";

/// Which display a single-screen game plays on when a dual-screen Android handheld has top and lower panels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlayOn {
    /// Upper display (the default, matching existing behaviour).
    #[default]
    Top,
    /// Lower display (for example the 4:3 panel on a Retroid Pocket Duo).
    Lower,
}

impl PlayOn {
    pub fn parse(value: Option<&str>) -> PlayOn {
        match value.map(str::trim) {
            Some("lower") => PlayOn::Lower,
            _ => PlayOn::Top,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            PlayOn::Top => "top",
            PlayOn::Lower => "lower",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PlayOn::Top => "Top screen",
            PlayOn::Lower => "Lower screen",
        }
    }

    pub fn toggle(self) -> PlayOn {
        match self {
            PlayOn::Top => PlayOn::Lower,
            PlayOn::Lower => PlayOn::Top,
        }
    }
}

/// Whether this Android session currently has a top/lower dual-screen pair where `Play on` applies.
/// Updated by the handheld view when displays change and handed into the `:player` process on launch.
static PLAY_ON_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static TEST_PLAY_ON_AVAILABLE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub fn play_on_available() -> bool {
    #[cfg(test)]
    if let Some(override_val) = TEST_PLAY_ON_AVAILABLE.with(|c| c.get()) {
        return override_val;
    }
    PLAY_ON_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_play_on_available(available: bool) {
    PLAY_ON_AVAILABLE.store(available, std::sync::atomic::Ordering::Relaxed);
}

/// Runs `f` with a thread-local `play_on_available()` override so parallel tests never race on the process atomic.
#[cfg(test)]
pub fn with_play_on_available<T>(available: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_PLAY_ON_AVAILABLE.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_PLAY_ON_AVAILABLE.with(|c| c.replace(Some(available)));
    let _reset = Reset(prev);
    f()
}

/// Whether `pair` offers a top/lower screen choice for single-screen games (`Play on`):
/// built-in dual-screen handhelds (`Place::Below` or `Place::Above`), or an external add-on clamped above while enabled.
/// Never offered for a single display or a TV/monitor (`Place::Beside`).
pub fn offers_play_on_for(pair: Option<&Pair>, on: bool) -> bool {
    match pair {
        Some(p) if p.built_in && matches!(p.place, Place::Below | Place::Above) => true,
        Some(p) if !p.built_in && p.place == Place::Above && on => true,
        _ => false,
    }
}

/// Whether `system` (with optional `core`) is a dual-screen split system whose emulator owns both panels itself.
/// `Play on` is hidden for these systems so DS, DSiWare, 3DS and GBA DS always keep split-screen behaviour.
pub fn is_split_system(system: &str, core: Option<&str>) -> bool {
    emulator_owns_both(system)
        || system == "gba-ds"
        || core.is_some_and(|c| crate::ds_dual::supports(system, c))
}

/// Visibility rule for the `Play on` setting: only on dual-screen Android devices and never for split systems.
pub fn play_on_applies(system: &str, core: Option<&str>, android: bool, available: bool) -> bool {
    android && available && !is_split_system(system, core)
}

/// Resolved display routing for launching one game on Android.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchTargets {
    /// Display id to pass to `ActivityOptions.setLaunchDisplayId` (`None` = Android's default / shelf display).
    pub game: Option<i32>,
    /// Secondary Presentation for our own player (`PlayerSecond`) while the game runs on the upper display.
    /// Always `None` when the game itself launches on the lower display or runs in an external emulator app.
    pub player_lower: Option<(i32, crate::lower_deck::Mode)>,
    /// Fallback `PlayerSecond` configuration prepared upfront when a lower-screen launch is attempted, so if Android
    /// rejects the secondary display launch and falls back to the top display, `PlayerSecond` still opens cleanly.
    pub fallback_player_lower: Option<(i32, crate::lower_deck::Mode)>,
}

/// Resolves both the launch display and `PlayerSecond` mode for a game start.
/// Split systems (`nds`, `ndsiware`, `3ds`, `gba-ds`, `gba` on `gba_ds`) always ignore `play_on` and `play` (While playing)
/// and keep split mode.
/// If the secondary display is missing or off (`pair == None`), falls back cleanly to the default display.
pub fn launch_targets(
    pair: Option<&Pair>,
    on: bool,
    system: &str,
    core: &str,
    hosted: bool,
    play_on: PlayOn,
    play: crate::lower_deck::LowerPlayMode,
) -> LaunchTargets {
    let core_opt = (!core.is_empty()).then_some(core);
    if is_split_system(system, core_opt) {
        // The split's other screen owns the panel while playing: While playing never covers it (Off: the paused deck
        // under the pause only, as before).
        return LaunchTargets {
            game: None,
            player_lower: if hosted { player_lower(pair, on, crate::lower_deck::LowerPlayMode::Off) } else { None },
            fallback_player_lower: None,
        };
    }
    let Some(pair) = pair else {
        return LaunchTargets::default();
    };
    match pair.place {
        Place::Below => {
            if pair.built_in && play_on == PlayOn::Lower {
                LaunchTargets {
                    game: Some(pair.other.id),
                    player_lower: None,
                    fallback_player_lower: if hosted { player_lower(Some(pair), on, play) } else { None },
                }
            } else {
                LaunchTargets {
                    game: None,
                    player_lower: if hosted { player_lower(Some(pair), on, play) } else { None },
                    fallback_player_lower: None,
                }
            }
        }
        Place::Above => match play_on {
            // The game stays on the main display below: a built-in panel above is our player's, as a panel below is in
            // `Place::Below` (black while playing, the paused deck under its pause menu), never Android's launcher
            // lighting up over the game. An add-on (not built in) stays as Android has it.
            PlayOn::Lower => LaunchTargets {
                game: None,
                player_lower: if hosted && pair.built_in { Some((pair.other.id, other_panel_mode(on, play))) } else { None },
                fallback_player_lower: None,
            },
            // The game goes to the panel above; should Android refuse it there, it opens on the main display below and
            // the built-in panel above is our player's, as with `Lower screen`.
            PlayOn::Top => LaunchTargets {
                game: (pair.built_in || on).then_some(pair.other.id),
                player_lower: None,
                fallback_player_lower: if hosted && pair.built_in { Some((pair.other.id, other_panel_mode(on, play))) } else { None },
            },
        },
        Place::Beside => LaunchTargets::default(),
    }
}

/// Reads the console-level `play_on` value from `<data>/game-settings/<system>.json`, if saved.
pub fn read_play_on_console(data_dir: &std::path::Path, system: &str) -> Option<PlayOn> {
    let file = crate::game_settings::Files::new(data_dir, system, std::path::Path::new("game")).console_file();
    let map = crate::fsutil::read_json_or_backup::<std::collections::BTreeMap<String, String>>(&file)?;
    map.get(PLAY_ON_KEY).map(|v| PlayOn::parse(Some(v)))
}

/// Reads the effective `play_on` choice for a game (or console when `rom` is `None`):
/// explicit game override first, else console setting, else `PlayOn::Top`.
pub fn read_play_on(data_dir: &std::path::Path, system: &str, rom: Option<&std::path::Path>) -> PlayOn {
    if let Some(rom) = rom {
        let game_file = crate::game_settings::Files::new(data_dir, system, rom).game_file();
        if let Some(map) = crate::fsutil::read_json_or_backup::<std::collections::BTreeMap<String, String>>(&game_file) {
            if let Some(v) = map.get(PLAY_ON_KEY) {
                return PlayOn::parse(Some(v));
            }
        }
    }
    read_play_on_console(data_dir, system).unwrap_or(PlayOn::Top)
}

/// Saves `play_on` at console level in `<data>/game-settings/<system>.json`, preserving all other settings.
/// When called from a game page (`rom` is `Some`), removes any game-specific `play_on` override so the console choice applies.
/// False when the card refused, or gave no answer about what one of the files holds: then neither was changed.
pub fn save_play_on_console(data_dir: &std::path::Path, system: &str, rom: Option<&std::path::Path>, value: PlayOn) -> bool {
    let files = crate::game_settings::Files::new(data_dir, system, rom.unwrap_or_else(|| std::path::Path::new("game")));
    let game = match rom.map(|_| play_on_base(&files.game_file())) {
        None => None,
        Some(Ok(map)) => map,
        Some(Err(_)) => return false,
    };
    let Ok(console) = play_on_base(&files.console_file()) else { return false };
    let mut console_map = console.unwrap_or_default();
    if value == PlayOn::Top {
        console_map.remove(PLAY_ON_KEY);
    } else {
        console_map.insert(PLAY_ON_KEY.to_string(), value.value().to_string());
    }
    if !put_play_on(&files.console_file(), &console_map) {
        return false;
    }
    match game {
        Some(map) => without_play_on(&files.game_file(), map),
        None => true,
    }
}

type GameSettingsMap = std::collections::BTreeMap<String, String>;

/// What a change of `play_on` in one of the settings files starts from (`fsutil::read_to_change`).
fn play_on_base(file: &std::path::Path) -> std::io::Result<Option<GameSettingsMap>> {
    crate::fsutil::read_to_change(file)
}

/// Writes the changed file; one left with nothing goes.
fn put_play_on(file: &std::path::Path, map: &GameSettingsMap) -> bool {
    if map.is_empty() { crate::fsutil::remove_json(file) } else { crate::fsutil::write_json(file, map).is_ok() }
}

/// Takes `play_on` out of a settings file that holds `map`. One without it stays as it is.
fn without_play_on(file: &std::path::Path, mut map: GameSettingsMap) -> bool {
    map.remove(PLAY_ON_KEY).is_none() || put_play_on(file, &map)
}

/// Saves a per-game `play_on` override in `<data>/game-settings/<system>/<rom>.json`.
/// When creating a new game file, inherits existing console settings so `game_settings::Files::read` keeps them intact.
/// False as in [`save_play_on_console`].
pub fn save_play_on_game(data_dir: &std::path::Path, system: &str, rom: &std::path::Path, value: PlayOn) -> bool {
    let files = crate::game_settings::Files::new(data_dir, system, rom);
    let saved = play_on_base(&files.game_file()).and_then(|game| match game {
        Some(map) => Ok(Some(map)),
        None => play_on_base(&files.console_file()),
    });
    let Ok(saved) = saved else { return false };
    let mut map = saved.unwrap_or_default();
    map.insert(PLAY_ON_KEY.to_string(), value.value().to_string());
    crate::fsutil::write_json(&files.game_file(), &map).is_ok()
}

/// Clears `play_on` back to default (`PlayOn::Top`) on the game file (if given) and console file, preserving other keys.
/// False when one of them couldn't be changed, or the card gave no answer about what it holds.
pub fn clear_play_on(data_dir: &std::path::Path, system: &str, rom: Option<&std::path::Path>) -> bool {
    let files = crate::game_settings::Files::new(data_dir, system, rom.unwrap_or_else(|| std::path::Path::new("game")));
    let mut ok = true;
    for path in rom.map(|_| files.game_file()).into_iter().chain(std::iter::once(files.console_file())) {
        ok &= match play_on_base(&path) {
            Ok(Some(map)) => without_play_on(&path, map),
            Ok(None) => true,
            Err(_) => false,
        };
    }
    ok
}

/// How often the view takes the pad's focus back within `RECLAIM_WINDOW` before it leaves it where Android put it: a
/// device that moves it on purpose (a maker's own "focus" setting) never fights the view in a loop.
pub const RECLAIM_MAX: usize = 3;
pub const RECLAIM_WINDOW: std::time::Duration = std::time::Duration::from_secs(20);

/// What the view knows when Android has moved the pad's focus to another display's window while the view stayed in front
/// on its own (`SecondDisplay.focusLost`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FocusLoss {
    /// The view is still resumed: what took the focus is on another display. A game, a dialog or Android's Home over the
    /// shelf pauses the view first.
    pub resumed: bool,
    /// The deck covers the second display: nothing of another app there can have been tapped on purpose.
    pub deck_shown: bool,
    /// A game is starting or running (its Activity takes the focus as it should).
    pub game: bool,
    /// How often the focus was taken back within the last `RECLAIM_WINDOW`.
    pub recent: usize,
}

/// Whether the view takes the pad's focus back (`Ok`), or why not. A launcher Android starts on a display that was just
/// plugged in, or a maker's own lower-screen app, takes the focus without a press: the pad would no longer reach the shelf.
pub fn reclaim(loss: FocusLoss) -> Result<(), &'static str> {
    if !loss.resumed {
        return Err("the view is not in front");
    }
    if loss.game {
        return Err("a game has it");
    }
    if !loss.deck_shown {
        return Err("no deck on the second display: what is there may be used on purpose");
    }
    if loss.recent >= RECLAIM_MAX {
        return Err("taken back too often just now: left where Android put it");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(id: i32, w: u32, h: u32, kind: Kind) -> Panel {
        Panel { id, name: format!("d{id}"), w, h, flags: if id == DEFAULT { 0 } else { FLAG_PRESENTATION }, kind, state: 2, dpi: None }
    }

    fn device(make: &str, model: &str) -> Device {
        Device { manufacturer: make.into(), model: model.into(), force: String::new() }
    }

    #[test]
    fn the_table_is_read_and_bad_lines_are_left_out() {
        let t = "0\tBuilt-in Screen\t1920\t1080\t0\t1\t2\n1\tSecond Screen\t1240\t1080\t8\t1\t2\nbroken line\n2\tx\t10\n";
        let p = parse(t);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1], Panel { id: 1, name: "Second Screen".into(), w: 1240, h: 1080, flags: 8, kind: Kind::Internal, state: 2, dpi: None });
        assert!(parse("").is_empty());
    }

    #[test]
    fn one_display_finds_nothing_and_plans_nothing() {
        let panels = [panel(0, 1240, 1080, Kind::Internal)];
        assert_eq!(pick(&panels, &device("Retroid", "Retroid Pocket Mini V2")), None);
        assert_eq!(plan(None, true), Plan { deck: None, game: None });
        // Without the main display in the table (a broken table): nothing either.
        assert_eq!(pick(&[panel(1, 1240, 1080, Kind::Internal)], &Device::default()), None);
    }

    #[test]
    fn thor_main_display_is_the_upper_one_and_the_deck_goes_below() {
        // AYN Thor: 6" 1920x1080 above is Android's main display, 3.92" 1240x1080 below.
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(2, 1240, 1080, Kind::Internal)];
        let pair = pick(&panels, &device("AYN", "Thor")).unwrap();
        assert!(pair.built_in);
        assert_eq!(pair.place, Place::Below);
        assert_eq!(plan(Some(&pair), wanted(&pair, true, false)), Plan { deck: Some(2), game: None });
        // Switched off: no deck, games where Android puts them.
        assert_eq!(plan(Some(&pair), wanted(&pair, false, false)), Plan { deck: None, game: None });
    }

    #[test]
    fn our_player_darkens_only_a_built_in_lower_panel_and_shows_the_pause_there_when_it_is_on() {
        use crate::lower_deck::Mode;
        // Thor and Duo: the panel below is the player's while a game of ours runs.
        for (make, model, w, h) in [("AYN", "Thor", 1240, 1080), ("Retroid", "Retroid Pocket Duo", 1280, 960)] {
            let pair = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(1, w, h, Kind::Internal)], &device(make, model)).unwrap();
            assert_eq!(player_lower(Some(&pair), true, crate::lower_deck::LowerPlayMode::Off), Some((1, Mode::PauseDeck)), "{model}");
            assert_eq!(player_lower(Some(&pair), false, crate::lower_deck::LowerPlayMode::Off), Some((1, Mode::Dark)), "{model}: Lower screen Off keeps it black");
        }
        // A TV on USB-C, the add-on above, one display: untouched.
        let tv = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Google", "Pixel 8")).unwrap();
        assert_eq!(tv.place, Place::Beside);
        assert_eq!(player_lower(Some(&tv), true, crate::lower_deck::LowerPlayMode::Off), None);
        let add_on = pick(&[panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
        assert_eq!(player_lower(Some(&add_on), true, crate::lower_deck::LowerPlayMode::Off), None);
        assert_eq!(player_lower(None, true, crate::lower_deck::LowerPlayMode::Off), None);
    }

    #[test]
    fn known_dual_screen_handhelds_count_as_built_in_when_type_is_hidden_not_for_hdmi() {
        // Firmware that hides Display.getType() (`Kind::Unknown`): the device's name still makes the built-in panel built in.
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(1, 1280, 960, Kind::Unknown)];
        let pair = pick(&panels, &device("Retroid", "Retroid Pocket Duo")).unwrap();
        assert!(pair.built_in);
        assert_eq!(pair.place, Place::Below);
        // Explicitly external HDMI panels are NEVER promoted to built-in by the dual-screen model heuristic.
        let hdmi_panels = [panel(0, 1920, 1080, Kind::Internal), panel(3, 1920, 1080, Kind::External)];
        let hdmi_pair = pick(&hdmi_panels, &device("Retroid", "Retroid Pocket Duo")).unwrap();
        assert!(!hdmi_pair.built_in);
        assert_eq!(hdmi_pair.place, Place::Beside);
        assert!(!offers_play_on_for(Some(&hdmi_pair), true));
        for (make, model) in [("AYN", "AYN Thor"), ("AYANEO", "Pocket DS"), ("Anbernic", "RG DDS"), ("ANBERNIC", "RG DS")] {
            assert!(known_dual(&device(make, model)), "{make} {model}");
        }
        assert!(!known_dual(&device("Retroid", "Retroid Pocket Mini V2")));
        assert!(!known_dual(&device("Google", "Pixel 8")));
    }

    #[test]
    fn dual_screen_internal_to_off_to_hdmi_disables_play_on_while_retroid_addon_stays_above() {
        for dev in [device("Retroid", "Retroid Pocket Duo"), device("AYN", "Thor")] {
            // 1. Internal built-in lower panel ON -> built_in, Place::Below, Play on offered.
            let internal_on = [panel(0, 1920, 1080, Kind::Internal), panel(2, 1280, 960, Kind::Internal)];
            let p1 = pick(&internal_on, &dev).unwrap();
            assert!(p1.built_in);
            assert_eq!(p1.place, Place::Below);
            assert!(offers_play_on_for(Some(&p1), true));

            // 2. Internal lower panel turned OFF -> no second display, Play on hidden.
            let mut lower_off = panel(2, 1280, 960, Kind::Internal);
            lower_off.state = STATE_OFF;
            assert_eq!(pick(&[panel(0, 1920, 1080, Kind::Internal), lower_off.clone()], &dev), None);
            assert!(!offers_play_on_for(None, true));

            // 3. Internal lower panel still OFF + HDMI TV (1080p or 4K, Kind::External or HDMI-named Unknown) plugged in
            //    -> external Place::Beside, NEVER offers Play on!
            for (w, h, kind, name) in [
                (1920, 1080, Kind::External, "HDMI Screen"),
                (3840, 2160, Kind::External, "LG TV"),
                (1920, 1080, Kind::Unknown, "HDMI Screen"),
            ] {
                let mut hdmi = panel(4, w, h, kind);
                hdmi.name = name.into();
                let p3 = pick(&[panel(0, 1920, 1080, Kind::Internal), lower_off.clone(), hdmi], &dev).unwrap();
                assert!(!p3.built_in, "{dev:?} {name}: HDMI must stay external");
                assert_eq!(p3.place, Place::Beside, "{dev:?} {name}: HDMI must stay Beside");
                assert!(!offers_play_on_for(Some(&p3), true), "{dev:?} {name}: HDMI must not offer Play on");
                assert!(!offers_play_on_for(Some(&p3), false), "{dev:?} {name}: HDMI must not offer Play on");
            }
        }
        // Single-screen Retroid handheld with recognized 1920x1080 USB-C Add-on still gets Place::Above.
        let addon_pair = pick(
            &[panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)],
            &device("Retroid", "Retroid Pocket Mini V2"),
        )
        .unwrap();
        assert!(!addon_pair.built_in);
        assert_eq!(addon_pair.place, Place::Above);
        assert!(offers_play_on_for(Some(&addon_pair), true));
    }

    #[test]
    fn retroid_add_on_main_display_is_the_lower_one() {
        // Mini V2 (1240x1080, Android's main display, below) with the 5.5" add-on above, portrait as it comes or turned.
        for (w, h) in [(1080, 1920), (1920, 1080)] {
            let panels = [panel(0, 1240, 1080, Kind::Internal), panel(1, w, h, Kind::External)];
            let pair = pick(&panels, &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
            assert!(!pair.built_in, "an add-on is external: off until switched on");
            assert_eq!(pair.place, Place::Above);
            assert_eq!(plan(Some(&pair), wanted(&pair, true, false)), Plan { deck: None, game: None }, "not switched on");
            // Switched on: no deck on the main display in this build, one-screen games open above.
            let on = plan(Some(&pair), wanted(&pair, true, true));
            assert_eq!(on, Plan { deck: None, game: Some(1) });
            assert_eq!(game_display(on, "psx"), Some(1));
            assert_eq!(game_display(on, "nds"), None, "DS emulators place both screens themselves");
            assert_eq!(game_display_for(on, "gba", "gba_ds"), None, "GBA DS splits across both screens itself");
            assert_eq!(game_display_for(on, "gba", "mgba"), on.game, "one-screen GBA stays on the upper panel");
            assert_eq!(game_display(on, "3ds"), None);
        }
    }

    #[test]
    fn built_in_panels_with_the_main_display_below_are_found_above() {
        // A Pocket DS firmware with Android's main display on the 4:3 panel below.
        let panels = [panel(0, 1024, 768, Kind::Internal), panel(1, 1920, 1080, Kind::Internal)];
        let pair = pick(&panels, &device("AYANEO", "Pocket DS")).unwrap();
        assert_eq!(pair.place, Place::Above);
        assert_eq!(plan(Some(&pair), true), Plan { deck: None, game: Some(1) });
        // Same shape (two 640x480 panels): the main display is taken as the upper one.
        let same = [panel(0, 640, 480, Kind::Internal), panel(1, 640, 480, Kind::Internal)];
        assert_eq!(pick(&same, &device("Anbernic", "RG DS")).unwrap().place, Place::Below);
        // Portrait-reported panels compare by shape, not by orientation.
        let turned = [panel(0, 1080, 1920, Kind::Internal), panel(1, 1080, 1240, Kind::Internal)];
        assert_eq!(pick(&turned, &device("AYN", "Thor")).unwrap().place, Place::Below);
    }

    #[test]
    fn a_built_in_name_counts_when_android_hides_the_type() {
        let mut second = panel(1, 1240, 1080, Kind::Unknown);
        second.name = "Built-in Screen 2".into();
        let panels = [panel(0, 1920, 1080, Kind::Unknown), second];
        let pair = pick(&panels, &device("Some", "Handheld")).unwrap();
        assert!(pair.built_in);
        assert_eq!(plan(Some(&pair), true), Plan { deck: Some(1), game: None });
        // An unknown type under another name: not built in, so never automatic.
        let mut hdmi = panel(1, 1920, 1080, Kind::Unknown);
        hdmi.name = "HDMI Screen".into();
        assert!(!pick(&[panel(0, 1920, 1080, Kind::Unknown), hdmi], &device("Some", "Handheld")).unwrap().built_in);
    }

    #[test]
    fn a_tv_is_never_automatic() {
        // A Mini V2 or RG556 docked to a TV: the TV is external, at no known place.
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(3, 3840, 2160, Kind::External)];
        let pair = pick(&panels, &device("Anbernic", "RG556")).unwrap();
        assert!(!pair.built_in);
        assert_eq!(pair.place, Place::Beside);
        assert_eq!(plan(Some(&pair), wanted(&pair, true, false)), Plan { deck: None, game: None });
        // Switched on in Settings: the deck on the TV, games where Android puts them.
        assert_eq!(plan(Some(&pair), wanted(&pair, true, true)), Plan { deck: Some(3), game: None });
        // A 1920x1080 TV on a Retroid handheld looks like the add-on: it counts as above, still never automatic.
        let tv = [panel(0, 1920, 1080, Kind::Internal), panel(3, 1920, 1080, Kind::External)];
        let pair = pick(&tv, &device("Retroid", "Retroid Pocket 5")).unwrap();
        assert_eq!(plan(Some(&pair), wanted(&pair, true, false)), Plan { deck: None, game: None });
    }

    #[test]
    fn private_off_and_virtual_displays_are_skipped() {
        let mut private = panel(1, 1240, 1080, Kind::Internal);
        private.flags |= FLAG_PRIVATE;
        let mut off = panel(2, 1240, 1080, Kind::Internal);
        off.state = STATE_OFF;
        let recorder = panel(3, 1920, 1080, Kind::Virtual);
        let panels = [panel(0, 1920, 1080, Kind::Internal), private, off, recorder.clone()];
        assert_eq!(pick(&panels, &device("AYN", "Thor")), None);
        // Forced for QA (an emulator's extra display can be virtual): the virtual one counts.
        let forced = Device { force: "builtin-below".into(), ..device("Google", "sdk_gphone64_x86_64") };
        let pair = pick(&[panel(0, 1920, 1080, Kind::Internal), recorder], &forced).unwrap();
        assert!(pair.built_in);
        assert_eq!(pair.place, Place::Below);
    }

    #[test]
    fn the_qa_override_sets_the_place_whatever_the_shapes() {
        let panels = [panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::Overlay)];
        let below = Device { force: "builtin-below".into(), ..Device::default() };
        let above = Device { force: "builtin-above".into(), ..Device::default() };
        let other = Device { force: "sideways".into(), ..Device::default() };
        assert_eq!(pick(&panels, &below).unwrap().place, Place::Below);
        assert!(pick(&panels, &below).unwrap().built_in);
        assert_eq!(pick(&panels, &above).unwrap().place, Place::Above);
        // An unknown word is no override: an overlay display is external, at no known place.
        let pair = pick(&panels, &other).unwrap();
        assert_eq!((pair.built_in, pair.place), (false, Place::Beside));
    }

    #[test]
    fn a_built_in_panel_wins_over_a_tv_and_presentation_displays_over_others() {
        let mut plain = panel(4, 1240, 1080, Kind::External);
        plain.flags = 0;
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(5, 3840, 2160, Kind::External), panel(2, 1240, 1080, Kind::Internal), plain];
        assert_eq!(pick(&panels, &device("AYN", "Thor")).unwrap().other.id, 2);
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(4, 1240, 1080, Kind::External), panel(6, 1920, 1080, Kind::External)];
        let mut no_presentation = panels.clone();
        no_presentation[1].flags = 0;
        assert_eq!(pick(&no_presentation, &device("Google", "Pixel")).unwrap().other.id, 6);
        assert_eq!(pick(&panels, &device("Google", "Pixel")).unwrap().other.id, 4, "the lowest id among equals");
    }

    #[test]
    fn the_log_line_names_what_was_found_and_done() {
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(2, 1240, 1080, Kind::Internal)];
        let d = device("AYN", "Thor");
        let pair = pick(&panels, &d);
        let line = log_line(&panels, &d, pair.as_ref(), plan(pair.as_ref(), true));
        assert!(line.contains("second display 2 (built in, Below the shelf's)"), "{line}");
        assert!(line.contains("deck on 2"), "{line}");
        let line = log_line(&panels[..1], &d, None, plan(None, true));
        assert!(line.contains("no second display") && line.contains("deck none"), "{line}");
    }

    #[test]
    fn the_table_s_density_columns_give_the_lower_panel_its_own_ppi() {
        // Retroid Pocket Duo, measured densities: 5.5" 1920x1080 above (about 400 ppi), 4.5" 1280x960 below (about 356).
        let t = "0\tBuilt-in Screen\t1920\t1080\t0\t1\t2\t401.0\t400.6\t480\n1\tBuilt-in Screen 2\t1280\t960\t8\t1\t2\t355.6\t355.6\t360\n";
        let p = parse(t);
        assert_eq!(p.len(), 2);
        let (top, bottom) = (p[0].ppi().unwrap(), p[1].ppi().unwrap());
        assert!((top - 400.8).abs() < 0.5 && (bottom - 355.6).abs() < 0.5, "{top} {bottom}");
        // The framework's 160/160 placeholder: the density class stands in.
        let placeholder = parse("1\tx\t1280\t960\t8\t1\t2\t160\t160\t360\n");
        assert_eq!(placeholder[0].ppi(), Some(360.0));
        // An older table without the columns: no ppi, the line still reads.
        assert_eq!(parse("1\tx\t1280\t960\t8\t1\t2\n")[0].ppi(), None);
    }

    #[test]
    fn the_pad_s_focus_is_taken_back_only_from_another_display_s_window_over_a_deck() {
        let lost = FocusLoss { resumed: true, deck_shown: true, game: false, recent: 0 };
        // A launcher started on a display plugged in just now, under the deck: the shelf takes the pad back.
        assert_eq!(reclaim(lost), Ok(()));
        // A game, a dialog or Android's Home in front of the shelf pause the view: never taken back from them.
        assert!(reclaim(FocusLoss { resumed: false, ..lost }).is_err());
        assert!(reclaim(FocusLoss { game: true, ..lost }).is_err());
        // Lower screen switched off: another app's window there is the player's to use.
        assert!(reclaim(FocusLoss { deck_shown: false, ..lost }).is_err());
        // A device that keeps moving it (a maker's own focus setting): a few times, then left alone.
        assert_eq!(reclaim(FocusLoss { recent: RECLAIM_MAX - 1, ..lost }), Ok(()));
        assert!(reclaim(FocusLoss { recent: RECLAIM_MAX, ..lost }).is_err());
    }

    #[test]
    fn retroid_duo_real_displays_are_recognised_and_own_display_is_never_picked() {
        // Real Retroid Pocket Duo display metrics: display 0 portrait-reported 1080x1920 at 369 dpi,
        // display 2 lower panel 1280x960 at 320 dpi with FLAG_PRESENTATION.
        for kind_col in [1, -1] {
            let table = format!(
                "0\tBuilt-in Screen\t1080\t1920\t0\t{kind_col}\t2\t369\t369\t369\n\
                 2\tBuilt-in Screen\t1280\t960\t8\t{kind_col}\t2\t320\t320\t320\n"
            );
            let panels = parse(&table);
            assert_eq!(panels.len(), 2);
            assert_eq!(panels[0].ppi(), Some(369.0));
            assert_eq!(panels[1].ppi(), Some(320.0));
            for dev in [device("Retroid", "Retroid Pocket Duo"), device("Moorechip", "Retroid Pocket Duo")] {
                // Activity on display 0: lower panel (display 2) is built-in and below.
                let pair = pick_for(&panels, &dev, DEFAULT).unwrap();
                assert!(pair.built_in, "kind={kind_col} dev={dev:?}");
                assert_eq!(pair.place, Place::Below);
                assert_eq!(pair.other.id, 2);
                assert_eq!(pair.other.ppi(), Some(320.0));
                assert_eq!(plan(Some(&pair), wanted(&pair, true, false)), Plan { deck: Some(2), game: None });
                assert_eq!(player_lower(Some(&pair), true, crate::lower_deck::LowerPlayMode::Off), Some((2, crate::lower_deck::Mode::PauseDeck)));
                // Activity launched or kept on display 2: NEVER pick display 2 (nor primary display 0).
                assert_eq!(pick_for(&panels, &dev, 2), None, "must never pick the Activity's own display");
                // Unknown negative own_display_id falls back to DEFAULT (0).
                assert_eq!(pick_for(&panels, &dev, -1).unwrap().other.id, 2);
            }
        }
        // Desktop mode / multi-monitor: Activity on external display 2 with another presentation display 3.
        let multi = [
            panel(0, 1080, 1920, Kind::Internal),
            panel(2, 1920, 1080, Kind::External),
            panel(3, 1280, 960, Kind::External),
        ];
        let pair = pick_for(&multi, &device("Google", "Pixel 8"), 2).unwrap();
        assert_eq!(pair.main.id, 2);
        assert_eq!(pair.other.id, 3, "only a display distinct from both own and default may be picked");
    }

    #[test]
    fn play_on_visibility_requires_dual_screen_android_and_hides_split_systems() {
        let duo_panels = [panel(0, 1920, 1080, Kind::Internal), panel(2, 1280, 960, Kind::Internal)];
        let duo = pick(&duo_panels, &device("Retroid", "Retroid Pocket Duo")).unwrap();
        assert!(offers_play_on_for(Some(&duo), true));
        assert!(offers_play_on_for(Some(&duo), false), "built-in lower panel still offers Play on even if idle deck is off");

        let add_on_panels = [panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)];
        let add_on = pick(&add_on_panels, &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
        assert!(!offers_play_on_for(Some(&add_on), false), "external add-on off does not offer Play on");
        assert!(offers_play_on_for(Some(&add_on), true), "external add-on on offers Play on");

        let tv_panels = [panel(0, 1920, 1080, Kind::Internal), panel(3, 3840, 2160, Kind::External)];
        let tv = pick(&tv_panels, &device("Anbernic", "RG556")).unwrap();
        assert!(!offers_play_on_for(Some(&tv), true), "TV beside handheld never offers Top/Lower Play on");
        assert!(!offers_play_on_for(None, true), "single-screen device never offers Play on");

        // Visibility matrix across platform, dual-screen presence, and split systems/cores.
        for system in ["snes", "psx", "gb", "gbc", "nes", "n64", "saturn", "dreamcast", "megadrive", "neogeo", "gamecube", "ps2"] {
            assert!(play_on_applies(system, None, true, true), "{system}: shown on dual-screen Android");
            assert!(!play_on_applies(system, None, true, false), "{system}: hidden on single-screen Android");
            assert!(!play_on_applies(system, None, false, true), "{system}: hidden on Linux");
            assert!(!play_on_applies(system, None, false, false), "{system}: hidden on Linux");
        }
        // GBA: shown on single-screen cores, hidden on dual-screen GBA DS core.
        assert!(play_on_applies("gba", Some("armgba"), true, true));
        assert!(play_on_applies("gba", Some("mgba"), true, true));
        assert!(!play_on_applies("gba", Some("gba_ds"), true, true), "GBA DS keeps dual-screen split");
        // Dedicated dual-screen split systems: ALWAYS hidden.
        for split in ["nds", "ndsiware", "3ds", "gba-ds"] {
            assert!(is_split_system(split, None), "{split} is a split system");
            assert!(!play_on_applies(split, None, true, true), "{split}: hidden even on dual-screen Android");
        }
    }

    /// The built-in panel a one-screen game of our player is not on is never left to Android while it plays, in every
    /// layout: Thor and Duo (panel below, Android's main display above) and a firmware whose main display is the lower
    /// panel (`Place::Above`, built in), with Play on Top or Lower and Lower screen on or off. It is either covered by
    /// our player's Presentation in the one shared mode (`other_panel_mode`: black while playing, the paused deck under
    /// the pause) or it is the shelf's own display, which stays dark while the game plays on the other one
    /// (`SecondaryLaunchTracker`, the launch routed to `game`). Split DS games keep their split, an add-on stays Android's.
    #[test]
    fn the_panel_without_the_one_screen_game_is_ours_in_one_mode_in_every_layout() {
        use crate::lower_deck::Mode;
        let thor = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(2, 1240, 1080, Kind::Internal)], &device("AYN", "Thor")).unwrap();
        let duo = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(2, 1280, 960, Kind::Internal)], &device("Retroid", "Retroid Pocket Duo")).unwrap();
        // Main display below, the built-in panel above (a firmware that lists the lower panel first).
        let above = Pair { main: panel(0, 1240, 1080, Kind::Internal), other: panel(2, 1920, 1080, Kind::Internal), built_in: true, place: Place::Above };
        for pair in [&thor, &duo, &above] {
            for on in [true, false] {
                let want = if on { Mode::PauseDeck } else { Mode::Dark };
                assert_eq!(other_panel_mode(on, crate::lower_deck::LowerPlayMode::Off), want);
                for play_on in [PlayOn::Top, PlayOn::Lower] {
                    let t = launch_targets(Some(pair), on, "snes", "snes9x", true, play_on, crate::lower_deck::LowerPlayMode::Off);
                    let at = format!("{:?} on={on} {play_on:?}", pair.place);
                    match t.game {
                        // The game on the main display: the other panel is the player's, in the one mode.
                        None => assert_eq!(t.player_lower, Some((2, want)), "{at}: the other panel left to Android"),
                        // The game on the other panel: the shelf's display is the dark one, the player needs none.
                        Some(id) => {
                            assert_eq!(id, 2, "{at}");
                            assert_eq!(t.player_lower, None, "{at}: a Presentation over the game itself");
                        }
                    }
                    // Every mode our player gets is one of the two the lower deck knows: no third look per layout.
                    for (_, mode) in t.player_lower.into_iter().chain(t.fallback_player_lower) {
                        assert!(matches!(mode, Mode::Dark | Mode::PauseDeck), "{at}");
                    }
                }
            }
        }
        // An add-on above (not built in) and a TV stay as Android has them; another emulator app gets no Presentation.
        let add_on = Pair { built_in: false, ..above.clone() };
        assert_eq!(launch_targets(Some(&add_on), true, "snes", "snes9x", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off), LaunchTargets::default());
        assert_eq!(launch_targets(Some(&above), true, "gamecube", "", false, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off), LaunchTargets::default());
    }

    /// Settings › Screen & sound › While playing reaches our player's one-screen games on every built-in layout, Lower
    /// screen Off overrides it (black the whole game), a split DS / 3DS / GBA DS game keeps its split (its other screen
    /// owns the panel while playing), and an add-on or another emulator app gets nothing, whatever it says.
    #[test]
    fn while_playing_reaches_one_screen_games_and_lower_screen_off_always_wins() {
        use crate::lower_deck::{LowerPlayMode, Mode};
        let duo = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(2, 1280, 960, Kind::Internal)], &device("Retroid", "Retroid Pocket Duo")).unwrap();
        let above = Pair { main: panel(0, 1240, 1080, Kind::Internal), other: panel(2, 1920, 1080, Kind::Internal), built_in: true, place: Place::Above };
        for play in LowerPlayMode::ALL {
            assert_eq!(other_panel_mode(false, play), Mode::Dark, "{play:?}: Lower screen Off wins");
            assert_eq!(player_lower(Some(&duo), false, play), Some((2, Mode::Dark)), "{play:?}");
            assert_eq!(other_panel_mode(true, play), play.mode());
            for pair in [&duo, &above] {
                let t = launch_targets(Some(pair), true, "snes", "snes9x", true, PlayOn::Top, play);
                let lower = t.player_lower.or(t.fallback_player_lower);
                assert_eq!(lower, Some((2, play.mode())), "{:?} {play:?}", pair.place);
                let off = launch_targets(Some(pair), false, "snes", "snes9x", true, PlayOn::Top, play);
                assert_eq!(off.player_lower.or(off.fallback_player_lower), Some((2, Mode::Dark)), "{:?} {play:?}: Off", pair.place);
            }
            for (system, core) in [("nds", "melondsds"), ("3ds", "azahar"), ("gba", "gba_ds")] {
                let t = launch_targets(Some(&duo), true, system, core, true, PlayOn::Top, play);
                assert_eq!(t.player_lower, Some((2, Mode::PauseDeck)), "{system} {play:?}: the split stays as it was");
                let off = launch_targets(Some(&duo), false, system, core, true, PlayOn::Top, play);
                assert_eq!(off.player_lower, Some((2, Mode::Dark)), "{system} {play:?}");
            }
            let add_on = Pair { built_in: false, ..above.clone() };
            assert_eq!(launch_targets(Some(&add_on), true, "snes", "snes9x", true, PlayOn::Top, play).player_lower, None);
            assert_eq!(launch_targets(Some(&duo), true, "gamecube", "", false, PlayOn::Top, play).player_lower, None, "another app");
        }
        assert_eq!(LowerPlayMode::Off.mode(), Mode::PauseDeck, "Off: black while playing as before");
        assert_eq!(LowerPlayMode::ConsoleDesk.mode(), Mode::PlayDeck);
        assert_eq!(LowerPlayMode::ManualNotes.mode(), Mode::PlayManual);
        // The row: only a built-in panel with Lower screen on.
        assert!(lower_play_for(Some(&duo), true) && lower_play_for(Some(&above), true));
        assert!(!lower_play_for(Some(&duo), false), "Lower screen Off: no While playing row");
        assert!(!lower_play_for(Some(&Pair { built_in: false, ..above.clone() }), true), "an add-on");
        assert!(!lower_play_for(None, true));
        assert!(with_lower_play_available(true, lower_play_available) && !with_lower_play_available(false, lower_play_available));
    }

    #[test]
    fn play_on_launch_targets_and_missing_display_fallback() {
        use crate::lower_deck::Mode;
        let duo_panels = [panel(0, 1920, 1080, Kind::Internal), panel(2, 1280, 960, Kind::Internal)];
        let duo = pick(&duo_panels, &device("Retroid", "Retroid Pocket Duo")).unwrap();

        // Top screen (default): launches on display 0, PlayerSecond owns display 2 for hosted player.
        assert_eq!(
            launch_targets(Some(&duo), true, "snes", "snes9x", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: Some((2, Mode::PauseDeck)), fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(Some(&duo), false, "snes", "snes9x", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: Some((2, Mode::Dark)), fallback_player_lower: None }
        );
        // Lower screen: launches directly on display 2, PlayerSecond disabled for lower launch, while preparing
        // fallback_player_lower so a rejected secondary launch falls back to Top with full PlayerSecond support.
        assert_eq!(
            launch_targets(Some(&duo), true, "snes", "snes9x", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: Some(2), player_lower: None, fallback_player_lower: Some((2, Mode::PauseDeck)) }
        );
        // External emulator app (GameCube / Dolphin) also receives display 2 when Play on = Lower screen.
        assert_eq!(
            launch_targets(Some(&duo), true, "gamecube", "", false, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: Some(2), player_lower: None, fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(Some(&duo), true, "gamecube", "", false, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: None, fallback_player_lower: None }
        );
        // Split systems ALWAYS ignore a stale PlayOn::Lower and preserve dual-screen split.
        assert_eq!(
            launch_targets(Some(&duo), true, "nds", "melondsds", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: Some((2, Mode::PauseDeck)), fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(Some(&duo), true, "gba", "gba_ds", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: Some((2, Mode::PauseDeck)), fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(Some(&duo), true, "3ds", "", false, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: None, fallback_player_lower: None }
        );
        // Missing / disconnected / powered-off second display: safe fallback to display 0!
        assert_eq!(
            launch_targets(None, true, "snes", "snes9x", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: None, fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(None, true, "gamecube", "", false, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: None, fallback_player_lower: None }
        );
        // Retroid Add-on (Place::Above): Top launches on upper display 1; Lower stays on handheld display 0.
        let add_on = pick(&[panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
        assert_eq!(
            launch_targets(Some(&add_on), true, "snes", "snes9x", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: Some(1), player_lower: None, fallback_player_lower: None }
        );
        assert_eq!(
            launch_targets(Some(&add_on), true, "snes", "snes9x", true, PlayOn::Lower, crate::lower_deck::LowerPlayMode::Off),
            LaunchTargets { game: None, player_lower: None, fallback_player_lower: None }
        );
    }

    #[test]
    fn play_on_persistence_supports_console_default_and_per_game_overrides() {
        let dir = crate::testutil::TestDir::new("play-on-persist");
        let metroid = std::path::Path::new("/roms/snes/Super Metroid.sfc");
        let chrono = std::path::Path::new("/roms/snes/Chrono Trigger.sfc");

        // Default is Top screen when nothing is saved.
        assert_eq!(read_play_on(&dir, "snes", None), PlayOn::Top);
        assert_eq!(read_play_on(&dir, "snes", Some(metroid)), PlayOn::Top);

        // Save existing console picture settings first, then set console Play on = Lower screen.
        let files = crate::game_settings::Files::new(&dir, "snes", metroid);
        assert!(files.save_for_console(&std::collections::BTreeMap::from([("scaling".into(), "aspect".into()), ("effect".into(), "crt".into())])));
        assert!(save_play_on_console(&dir, "snes", None, PlayOn::Lower));
        assert_eq!(read_play_on(&dir, "snes", None), PlayOn::Lower);
        assert_eq!(read_play_on(&dir, "snes", Some(metroid)), PlayOn::Lower);
        assert_eq!(read_play_on(&dir, "snes", Some(chrono)), PlayOn::Lower);
        // Existing console settings must remain intact.
        let (console_vals, _) = files.read();
        assert_eq!(console_vals.get("scaling").map(String::as_str), Some("aspect"));
        assert_eq!(console_vals.get("effect").map(String::as_str), Some("crt"));

        // Per-game override: Super Metroid plays on Top screen while Chrono Trigger stays on Lower screen.
        assert!(save_play_on_game(&dir, "snes", metroid, PlayOn::Top));
        assert_eq!(read_play_on(&dir, "snes", Some(metroid)), PlayOn::Top);
        assert_eq!(read_play_on(&dir, "snes", Some(chrono)), PlayOn::Lower);
        // Game file must have inherited console scaling/effect when created.
        let (game_vals, level) = files.read();
        assert_eq!(level, crate::game_settings::Level::Game);
        assert_eq!(game_vals.get("scaling").map(String::as_str), Some("aspect"));
        assert_eq!(game_vals.get(PLAY_ON_KEY).map(String::as_str), Some("top"));

        // A game with its own file that has NO `play_on` key still inherits the console's `play_on` choice!
        let chrono_files = crate::game_settings::Files::new(&dir, "snes", chrono);
        assert!(chrono_files.save_for_game(&std::collections::BTreeMap::from([("scaling".into(), "native".into())])));
        assert_eq!(read_play_on(&dir, "snes", Some(chrono)), PlayOn::Lower);

        // Clearing play_on resets both game and console to Top while preserving other settings.
        assert!(clear_play_on(&dir, "snes", Some(metroid)));
        assert_eq!(read_play_on(&dir, "snes", None), PlayOn::Top);
        assert_eq!(read_play_on(&dir, "snes", Some(metroid)), PlayOn::Top);
        assert_eq!(files.read().0.get("scaling").map(String::as_str), Some("aspect"));

        // Propagating game-override cleanup failure: if removing the per-game override file fails,
        // `save_play_on_console` must return `false` instead of falsely reporting success.
        let blocked_rom = std::path::Path::new("/roms/snes/Blocked.sfc");
        let blocked_files = crate::game_settings::Files::new(&dir, "snes", blocked_rom);
        let blocked_game_file = blocked_files.game_file();
        std::fs::create_dir_all(blocked_game_file.parent().unwrap()).unwrap();
        std::fs::write(&blocked_game_file, br#"{"play_on":"lower"}"#).unwrap();
        std::fs::create_dir_all(crate::fsutil::backup_path(&blocked_game_file)).unwrap();
        assert!(!save_play_on_console(&dir, "snes", Some(blocked_rom), PlayOn::Lower), "cleanup failure must propagate false");
        let _ = std::fs::remove_dir(crate::fsutil::backup_path(&blocked_game_file));
    }

    fn measured(mut p: Panel, dpi: f32) -> Panel {
        let tenths = (dpi * 10.0).round() as u32;
        p.dpi = Some((tenths, tenths, 320));
        p
    }

    #[test]
    fn a_1080p_tv_on_a_single_screen_retroid_is_no_add_on_above() {
        let rp5 = device("Retroid", "Retroid Pocket 5");
        // A 55" TV on HDMI: Android measures about 40 pixels an inch from its EDID.
        let tv = measured(panel(3, 1920, 1080, Kind::External), 40.0);
        let pair = pick(&[panel(0, 1920, 1080, Kind::Internal), tv], &rp5).unwrap();
        assert_eq!((pair.built_in, pair.place), (false, Place::Beside), "a TV is at no known place");
        assert!(!offers_play_on_for(Some(&pair), true), "no Top/Lower choice for a TV");
        assert_eq!(launch_targets(Some(&pair), true, "snes", "", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off), LaunchTargets::default(), "games stay where Android puts them");
        // A 24" monitor, portrait as it may come.
        let monitor = measured(panel(3, 1080, 1920, Kind::External), 92.0);
        assert_eq!(pick(&[panel(0, 1920, 1080, Kind::Internal), monitor], &rp5).unwrap().place, Place::Beside);
        // The add-on's 5.5" panel (about 400 pixels an inch), turned or as it comes: above.
        for addon in [measured(panel(1, 1920, 1080, Kind::External), 401.0), measured(panel(1, 1080, 1920, Kind::External), 401.0)] {
            assert_eq!(pick(&[panel(0, 1240, 1080, Kind::Internal), addon], &device("Retroid", "Retroid Pocket Mini V2")).unwrap().place, Place::Above);
        }
        // Android's 160/160 placeholder says nothing about the size: the add-on keeps its place.
        let unknown = Panel { dpi: Some((1600, 1600, 320)), ..panel(1, 1920, 1080, Kind::External) };
        assert_eq!(pick(&[panel(0, 1240, 1080, Kind::Internal), unknown], &device("Retroid", "Retroid Pocket Mini V2")).unwrap().place, Place::Above);
    }

    #[test]
    fn a_built_in_panel_above_is_the_players_for_split_games_and_a_refused_top_start() {
        use crate::lower_deck::Mode;
        // Two built-in panels with the main one below (some Pocket DS firmware): the panel above is display 1.
        let pair = pick(&[panel(0, 1280, 960, Kind::Internal), panel(1, 1920, 1080, Kind::Internal)], &device("AYANEO", "Pocket DS")).unwrap();
        assert_eq!((pair.built_in, pair.place), (true, Place::Above));
        // A DS, 3DS or GBA DS game: our player gets the panel above, ready with its black or the paused deck whether
        // the split runs or not.
        for (system, core) in [("nds", "melonds"), ("3ds", "azahar"), ("gba", "gba_ds")] {
            let t = launch_targets(Some(&pair), true, system, core, true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off);
            assert_eq!((t.game, t.player_lower), (None, Some((1, Mode::PauseDeck))), "{system}");
            let off = launch_targets(Some(&pair), false, system, core, true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off);
            assert_eq!(off.player_lower, Some((1, Mode::Dark)), "{system}: Lower screen Off keeps it black");
            assert_eq!(launch_targets(Some(&pair), true, system, core, false, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off).player_lower, None, "{system}: another app's game");
        }
        // A one-screen game on Top opens above; Android refusing it there falls back below with the panel above ready.
        let top = launch_targets(Some(&pair), true, "snes", "", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off);
        assert_eq!((top.game, top.player_lower, top.fallback_player_lower), (Some(1), None, Some((1, Mode::PauseDeck))));
        // Another emulator app gets no player panel; the add-on (external) stays as Android has it.
        assert_eq!(launch_targets(Some(&pair), true, "snes", "", false, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off).fallback_player_lower, None);
        let add_on = pick(&[panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
        assert_eq!(launch_targets(Some(&add_on), true, "snes", "", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off).fallback_player_lower, None);
        assert_eq!(launch_targets(Some(&add_on), true, "nds", "melonds", true, PlayOn::Top, crate::lower_deck::LowerPlayMode::Off).player_lower, None);
    }

    #[test]
    fn only_the_presentation_that_holds_the_surface_slot_empties_it() {
        let mut slot: SurfaceSlot<&str> = SurfaceSlot::new();
        assert!(!slot.shows());
        assert!(slot.changed(1, Some("first"), (1280, 960)));
        assert!(slot.shows());
        // The next Presentation's surface comes before the first one's destroy is reported.
        assert!(slot.changed(2, Some("second"), (1280, 960)));
        let turn = slot.turn;
        assert!(!slot.gone(1), "the earlier Presentation's late destroy must not take the new surface");
        assert_eq!((slot.window, slot.turn), (Some("second"), turn), "the new surface stays and nothing repaints");
        assert!(!slot.changed(1, Some("first"), (640, 480)), "a late change of the earlier one is ignored too");
        assert_eq!(slot.window, Some("second"));
        // Its own destroy empties it; a second destroy changes nothing.
        assert!(slot.gone(2));
        assert!(!slot.shows() && slot.turn == turn + 1);
        assert!(!slot.gone(2));
        // A surface of size 0 is no picture yet.
        assert!(slot.changed(3, Some("third"), (0, 0)));
        assert!(!slot.shows());
    }

    #[test]
    fn the_upper_case_keeps_its_console_until_the_deck_below_shows_a_picture() {
        assert!(!deck_replaces_console(false, Some(true)), "no deck that takes the console's part");
        assert!(!deck_replaces_console(true, Some(false)), "the Presentation has no surface yet (or was refused)");
        assert!(deck_replaces_console(true, Some(true)));
        assert!(deck_replaces_console(true, None), "a deck with a window of its own (Linux)");
    }

    #[test]
    fn touch_gate_ignores_second_finger_after_primary_lifts() {
        let mut gate = TouchGate::new();
        assert_eq!(gate.step(0, 1, 0.2, 0.5), Some(TouchOut::Touch { phase: TouchPhase::Down, x: 0.2, y: 0.5 }));
        assert_eq!(gate.step(5, 2, 0.8, 0.5), None, "second finger down is ignored");
        assert_eq!(gate.step(2, 2, 0.85, 0.5), None, "second finger move is ignored");
        assert_eq!(gate.step(2, 1, 0.35, 0.5), Some(TouchOut::Touch { phase: TouchPhase::Move, x: 0.35, y: 0.5 }));
        assert_eq!(gate.step(6, 1, 0.35, 0.5), Some(TouchOut::Touch { phase: TouchPhase::Up, x: 0.35, y: 0.5 }), "primary pointer up finishes cleanly");
        assert_eq!(gate.step(2, 2, 0.9, 0.5), None, "remaining second finger cannot drag after primary lifts");
        assert_eq!(gate.step(1, 2, 0.9, 0.5), None, "remaining second finger lift cannot tap a key");

        // Second finger lifting first leaves the primary finger uninterrupted.
        assert_eq!(gate.step(0, 3, 0.4, 0.4), Some(TouchOut::Touch { phase: TouchPhase::Down, x: 0.4, y: 0.4 }));
        assert_eq!(gate.step(5, 4, 0.7, 0.4), None);
        assert_eq!(gate.step(6, 4, 0.7, 0.4), None);
        assert_eq!(gate.step(1, 3, 0.5, 0.4), Some(TouchOut::Touch { phase: TouchPhase::Up, x: 0.5, y: 0.4 }));

        // Cancel and surface reset drop stale pointers cleanly.
        assert!(gate.step(0, 5, 0.1, 0.1).is_some());
        assert_eq!(gate.step(3, 5, 0.0, 0.0), Some(TouchOut::Cancel));
        assert_eq!(gate.step(1, 5, 0.1, 0.1), None);
        assert!(gate.step(0, 6, 0.1, 0.1).is_some());
        gate.reset();
        assert_eq!(gate.step(2, 6, 0.2, 0.2), None);
        assert_eq!(gate.step(1, 6, 0.2, 0.2), None);
    }

    /// "Play on" chosen for the game, for the console, or taken back while the card gives no answer about either file: refused,
    /// and every other option of both stays. Afterwards the choice goes in beside them.
    #[test]
    fn a_display_choice_never_replaces_options_the_card_cannot_give_now() {
        use crate::fsutil::{backup_path, no_answer, take_write_trouble};
        let rom = std::path::Path::new("/roms/snes/Zelda.sfc");
        type Choose = fn(&std::path::Path, &std::path::Path) -> bool;
        let choices: [(&str, Choose, PlayOn); 4] = [
            ("game", |d, rom| save_play_on_game(d, "snes", rom, PlayOn::Lower), PlayOn::Lower),
            ("console", |d, _| save_play_on_console(d, "snes", None, PlayOn::Lower), PlayOn::Lower),
            ("console from the game's page", |d, rom| save_play_on_console(d, "snes", Some(rom), PlayOn::Lower), PlayOn::Lower),
            ("cleared", |d, rom| clear_play_on(d, "snes", Some(rom)), PlayOn::Top),
        ];
        for (what, choose, chosen) in choices {
            for looks in [false, true] {
                let dir = crate::testutil::TestDir::new("play-on-unread");
                let files = crate::game_settings::Files::new(&dir, "snes", rom);
                let map = |scaling: &str| std::collections::BTreeMap::from([("scaling".to_string(), scaling.to_string())]);
                assert!(files.save_for_console(&map("aspect")) && files.save_for_game(&map("native")));
                let paths = [files.game_file(), backup_path(&files.game_file()), files.console_file(), backup_path(&files.console_file())];
                let on_card = || paths.each_ref().map(|p| std::fs::read(p).unwrap());
                let was = on_card();
                {
                    let _fault = if looks { no_answer::reads_and_looks(&paths) } else { no_answer::reads(&paths) };
                    assert!(!choose(&dir, rom), "{what}, not found out: {looks}");
                }
                assert_eq!(on_card(), was, "{what}, not found out: {looks}");
                assert!(take_write_trouble(&dir).is_some(), "{what}: told");
                assert!(choose(&dir, rom), "{what}");
                assert_eq!(read_play_on(&dir, "snes", if what == "console" { None } else { Some(rom) }), chosen, "{what}");
                assert_eq!(files.read().0["scaling"], "native", "{what}: the game's picture");
                assert!(std::fs::read_to_string(files.console_file()).unwrap().contains("aspect"), "{what}: the console's picture");
            }
        }
    }
}
