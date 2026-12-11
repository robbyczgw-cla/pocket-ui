//! The rows of the handhelds' pause menu in Android's player when the game came from the Handheld view: what each row
//! does (`Item`), its words and value (`Row`), and Earlier's words. The page itself is painted by Linux's painter
//! (`pause_page`), the same code as Linux's menu; until 17.11.2026 this file held a copy of it that drifted (the
//! Retroid Pocket Mini V2 hand test: "the menus are still a bit different from Linux").

/// What a row of the main page does. The player matches its actions on these, never on the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Continue,
    Save,
    Load,
    Earlier,
    /// Which disc is in the drive, for a game of several (Linux's `MainItem::Disc`, `disc::DiscRow`).
    Disc,
    Options,
    Achievements,
    Quit,
}

impl Item {
    /// Whether A opens a page (Options, Achievements): the row ends in the drawn angle on every row and A's hint says
    /// Open, as Linux's (`main.rs` `MainItem::opens_page`, 0.5.1).
    pub fn opens_page(self) -> bool {
        matches!(self, Item::Options | Item::Achievements)
    }

    /// The row's name, Linux's (`main.rs` `MainItem::label`).
    pub fn label(self) -> &'static str {
        match self {
            Item::Continue => "Continue",
            Item::Save => "Save",
            Item::Load => "Load",
            Item::Earlier => "Earlier",
            Item::Disc => "Disc",
            Item::Options => "Options",
            Item::Achievements => "Achievements",
            Item::Quit => "Quit",
        }
    }

    /// What the row says on screen: Quit reads "Save & quit" where it keeps the moment, as Linux's (`MainItem::shown`).
    pub fn shown(self, quit_saves: bool) -> &'static str {
        if self == Item::Quit && quit_saves { "Save & quit" } else { self.label() }
    }

    /// The row's picture in the Retro style, Linux's (`main.rs` `retro_icon`).
    pub fn icon(self) -> crate::retro::Icon {
        use crate::retro::Icon;
        match self {
            Item::Continue => Icon::Continue,
            Item::Save => Icon::Save,
            Item::Load | Item::Earlier => Icon::Load,
            Item::Disc => Icon::Games,
            Item::Options => Icon::Options,
            Item::Achievements => Icon::Playing,
            Item::Quit => Icon::Quit,
        }
    }
}

/// The main page's rows in Linux's order (`main.rs` `main_items`, `arrange_items`) for a game of Android's player:
/// Continue, Save, Load, Earlier while it has a row, Disc for a game of several, Options, Achievements while signed in,
/// Quit. The rows Linux has and the player hasn't (Zoom as a row of its own, Pixel Path, Players) are in the
/// comparison test's exceptions, each with why.
pub fn order(earlier: bool, disc: bool, achievements: bool) -> Vec<Item> {
    let mut v = vec![Item::Continue, Item::Save, Item::Load];
    if earlier {
        v.push(Item::Earlier);
    }
    if disc {
        v.push(Item::Disc);
    }
    v.push(Item::Options);
    if achievements {
        v.push(Item::Achievements);
    }
    v.push(Item::Quit);
    v
}

/// A row of the main page: its words, its value (the slot, Earlier's time) and whether Left/Right step that value.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Item,
    pub label: String,
    pub chip: Option<String>,
    pub steps: bool,
    /// Grey: Load on an empty slot, Earlier with nothing yet, Hardcore.
    pub enabled: bool,
}

/// Load's last stop, after the slots and the kept moments: the game from its start (Linux's `QuickMenu::at_restart`,
/// pocket-core's `start_over`). The same words as Linux's: the value beside Load and in the empty window, the line
/// under it, and what shows over the game after it.
pub const FROM_START: &str = "From the start";
pub const FROM_START_NOTE: &str = "Starts over · Quit replaces it";
pub const FROM_START_DONE: &str = "From the start. Save & quit replaces the waiting moment";

/// One step of Load's value, as Linux's Load steps (`load_stops`): through the `places` (the slots, then the kept
/// moments), then From the start, round. `at` is the place the slot cursor is on, `start` whether Load is on From the
/// start. While Load is on From the start the cursor keeps its place, so Save stays on its slot (Linux keeps Save's
/// slot and Load's stop apart).
pub fn step_load(at: usize, start: bool, places: usize, back: bool) -> (usize, bool) {
    let places = places.max(1);
    let stops = places + 1;
    let now = if start { places } else { at.min(places - 1) };
    let next = if back { (now + stops - 1) % stops } else { (now + 1) % stops };
    if next == places { (at, true) } else { (next, false) }
}

/// Save's and Load's places in the list menu, kept apart as Linux's `QuickMenu` keeps `slot` and `load_at`. Save opens
/// on the first slot; Load opens on the slot loaded last while it holds a state. So the remembered Load never moves
/// where Save writes: a game loaded from slot 3 once still saves to slot 1 the next time, and the moment kept in slot 3
/// is never replaced by a Save the player didn't aim there. Stepping joins them again, as on Linux: Save's slot takes
/// Load with it, and a slot Load reaches becomes Save's too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursors {
    /// The place Save writes to (a slot, or a kept moment, which Save refuses).
    pub save: usize,
    /// The place Load reads from.
    pub load: usize,
    /// Load is on its last stop, From the start.
    pub start: bool,
}

impl Cursors {
    /// `filled`: which slots hold a state. `last_loaded`: the slot (0-based) loaded last, if any (`slots::last_loaded_slot`).
    pub fn open(filled: &[bool], last_loaded: Option<usize>) -> Self {
        let load = last_loaded.filter(|&s| filled.get(s).copied().unwrap_or(false)).unwrap_or(0);
        Cursors { save: 0, load, start: false }
    }

    /// Save's value (or L/R elsewhere) one step: Load follows it and leaves From the start.
    pub fn step_save(&mut self, places: usize, back: bool) {
        let places = places.max(1);
        self.save = (self.save.min(places - 1) + if back { places - 1 } else { 1 }) % places;
        self.load = self.save;
        self.start = false;
    }

    /// Load's value one step (`step_load`): the slots, the kept moments, From the start. A slot reached on the way
    /// becomes Save's slot too (Linux's Load); a kept moment or From the start leaves Save where it is.
    pub fn step_load(&mut self, slots: usize, places: usize, back: bool) {
        (self.load, self.start) = step_load(self.load, self.start, places, back);
        if !self.start && self.load < slots {
            self.save = self.load;
        }
    }
}

/// Linux's slot blocks under the picture (`app_save_media`'s `ROW_BLOCK`, `ROW_GAP`).
pub const ROW_BLOCK: i32 = 30;
pub const ROW_GAP: i32 = 12;

/// Earlier's value beside the row: how long ago, said in full so the row explains itself ("12 min ago", "just now"),
/// never a bare "12 min" (the Odin hand test: "Earlier" wasn't understood, 15.11.).
pub fn earlier_chip(then: u64, now: u64) -> String {
    crate::play_time::ago_from(then, now)
}

/// The line under Earlier's picture: what A does, and how the moments come about.
pub fn earlier_note(then: Option<u64>, now: u64) -> String {
    match then {
        Some(t) => format!("Jump back to {} (auto-saved every 5 min of play)", crate::play_time::ago_from(t, now)),
        None => "No earlier backups yet (auto-saved every 5 min of play)".into(),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Load's value goes through the slots and the kept moments, then From the start, and round both ways (Linux's
    /// Load). Save's slot stays where it was while Load is on From the start.
    #[test]
    fn load_steps_to_from_the_start_after_the_slots_and_round() {
        // 4 slots and one kept moment: places 0..=4, then From the start.
        let mut at = (0, false);
        let mut seen = vec![];
        for _ in 0..7 {
            at = step_load(at.0, at.1, 5, false);
            seen.push(at);
        }
        assert_eq!(seen, [(1, false), (2, false), (3, false), (4, false), (4, true), (0, false), (1, false)]);
        // Back from the first slot: From the start, then the last place.
        assert_eq!(step_load(0, false, 5, true), (0, true));
        assert_eq!(step_load(2, true, 5, true), (4, false));
        // While on From the start the cursor keeps the slot Save is on.
        assert_eq!(step_load(2, false, 3, false), (2, true));
        // A single place still has its From the start.
        assert_eq!(step_load(0, false, 1, false), (0, true));
        assert_eq!(step_load(0, true, 1, false), (0, false));
    }

    /// The data-loss guard: Load remembering slot 3 must never move Save there. After the
    /// menu opens Save writes to slot 1 (`slots::state_path(base, 0)`) while Load sits on slot 3; only stepping joins them.
    #[test]
    fn remembered_load_slot_never_moves_where_save_writes() {
        let base = std::path::Path::new("/states/gba/Metroid");
        let mut filled = [false; 8];
        filled[0] = true;
        filled[2] = true;
        let c = Cursors::open(&filled, Some(2));
        assert_eq!(c, Cursors { save: 0, load: 2, start: false });
        assert_eq!(crate::slots::state_path(base, c.save), crate::slots::state_path(base, 0), "Save must write to slot 1");
        assert_eq!(crate::slots::state_path(base, c.load), crate::slots::state_path(base, 2), "Load reopens on slot 3");
        // A remembered slot that was emptied, or none at all: Load opens on slot 1 too.
        assert_eq!(Cursors::open(&filled, Some(5)), Cursors { save: 0, load: 0, start: false });
        assert_eq!(Cursors::open(&filled, None), Cursors::default());
        assert_eq!(Cursors::open(&filled, Some(99)), Cursors::default());
        // Stepping Save takes Load with it.
        let mut s = c;
        s.step_save(9, false);
        assert_eq!(s, Cursors { save: 1, load: 1, start: false });
        s.step_save(9, true);
        s.step_save(9, true);
        assert_eq!(s, Cursors { save: 8, load: 8, start: false });
        // Stepping Load to a slot makes it Save's; to a kept moment (place 8 of 8 slots) or From the start, Save stays.
        let mut l = c;
        l.step_load(8, 9, false);
        assert_eq!(l, Cursors { save: 3, load: 3, start: false });
        let mut k = Cursors { save: 2, load: 7, start: false };
        k.step_load(8, 9, false);
        assert_eq!(k, Cursors { save: 2, load: 8, start: false });
        k.step_load(8, 9, false);
        assert_eq!(k, Cursors { save: 2, load: 8, start: true });
        k.step_load(8, 9, false);
        assert_eq!(k, Cursors { save: 0, load: 0, start: false });
    }

    /// The "From the start" lines exist in the German translation table.
    #[test]
    fn from_the_start_lines_are_translated() {
        let de = include_str!("../assets/i18n/de.tsv");
        for line in [FROM_START, FROM_START_NOTE, FROM_START_DONE] {
            assert!(de.lines().any(|l| l.split('\t').next() == Some(line)), "no German line for {line:?}");
        }
    }
}
