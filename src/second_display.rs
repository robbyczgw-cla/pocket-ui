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
    let (make, model) = (device.manufacturer.to_lowercase(), device.model.to_lowercase());
    (make.contains("ayn") && model.contains("thor"))
        || ((make.contains("retroid") || make.contains("moorechip") || model.contains("retroid")) && model.contains("duo"))
        || (make.contains("ayaneo") && model.contains("ds"))
        || (make.contains("anbernic") && (model.contains("rg ds") || model.contains("rgds") || model.contains("dds")))
        || (make.contains("onexsugar") || model.contains("sugar 1"))
}

/// A panel of the device itself: Android says so (`TYPE_INTERNAL`), or doesn't say and names it "Built-in Screen" as it
/// names its own panels.
fn internal(p: &Panel) -> bool {
    p.kind == Kind::Internal || (p.kind == Kind::Unknown && p.name.to_lowercase().contains("built-in"))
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
        let built_in = internal(p) || dual;
        (!built_in, p.flags & FLAG_PRESENTATION == 0, p.id)
    };
    let other = panels.iter().filter(usable).min_by_key(|p| rank(p))?.clone();
    let built_in = force.is_some() || internal(&other) || dual;
    let place = match force {
        Some(place) => place,
        None if built_in => built_in_place(&main, &other),
        // Retroid's add-on: a USB-C panel on a Retroid handheld, 1080x1920 (portrait as it comes) or turned to 1920x1080.
        None if retroid(device) && other.kind == Kind::External && other.w.max(other.h) == 1920 && other.w.min(other.h) == 1080 => Place::Above,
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
/// display that is (`lower_deck`): only a built-in panel below the shelf, black while playing and the paused deck
/// under the pause menu (`on`: Settings › Screen & sound › Lower screen), or black the whole game when switched off.
/// A TV or an add-on (`Place::Beside`, `Place::Above`) stays as Android has it.
/// Games in other emulator apps get no say from here: they draw on both displays themselves.
pub fn player_lower(pair: Option<&Pair>, on: bool) -> Option<(i32, crate::lower_deck::Mode)> {
    let pair = pair.filter(|p| p.built_in && p.place == Place::Below)?;
    Some((pair.other.id, if on { crate::lower_deck::Mode::PauseDeck } else { crate::lower_deck::Mode::Dark }))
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
            assert_eq!(player_lower(Some(&pair), true), Some((1, Mode::PauseDeck)), "{model}");
            assert_eq!(player_lower(Some(&pair), false), Some((1, Mode::Dark)), "{model}: Lower screen Off keeps it black");
        }
        // A TV on USB-C, the add-on above, one display: untouched.
        let tv = pick(&[panel(0, 1920, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Google", "Pixel 8")).unwrap();
        assert_eq!(tv.place, Place::Beside);
        assert_eq!(player_lower(Some(&tv), true), None);
        let add_on = pick(&[panel(0, 1240, 1080, Kind::Internal), panel(1, 1920, 1080, Kind::External)], &device("Retroid", "Retroid Pocket Mini V2")).unwrap();
        assert_eq!(player_lower(Some(&add_on), true), None);
        assert_eq!(player_lower(None, true), None);
    }

    #[test]
    fn known_dual_screen_handhelds_count_as_built_in_even_when_android_says_external() {
        // Firmware that lists the lower panel as external: the device's name still makes it built in.
        let panels = [panel(0, 1920, 1080, Kind::Internal), panel(1, 1280, 960, Kind::External)];
        let pair = pick(&panels, &device("Retroid", "Retroid Pocket Duo")).unwrap();
        assert!(pair.built_in);
        assert_eq!(pair.place, Place::Below);
        for (make, model) in [("AYN", "AYN Thor"), ("AYANEO", "Pocket DS"), ("Anbernic", "RG DDS"), ("ANBERNIC", "RG DS")] {
            assert!(known_dual(&device(make, model)), "{make} {model}");
        }
        assert!(!known_dual(&device("Retroid", "Retroid Pocket Mini V2")));
        assert!(!known_dual(&device("Google", "Pixel 8")));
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
                assert_eq!(player_lower(Some(&pair), true), Some((2, crate::lower_deck::Mode::PauseDeck)));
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
}
